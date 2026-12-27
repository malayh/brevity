use std::path::PathBuf;

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::metadata::MetadataValue;
use tonic::{Code, Request};
use uuid::Uuid;

use brevity_core::manifest::Manifest;
use brevity_proto::fs::fs_service_client::FsServiceClient;
use brevity_proto::fs::fs_service_server::FsServiceServer;
use brevity_proto::fs::{
    FlockRequest, HandleRequest, LockOp, MkdirRequest, OpenRequest, PathRequest, ReadDirRequest,
    ReadRequest, RenameRequest, SymlinkRequest, WriteRequest,
};
use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, AppState, Config, FsGrpcService};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "p4-test-root-key";

async fn spawn_test_server() -> (String, String, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_p4_grpc_{run_id}"));
    let config = Config {
        bind_addr: "127.0.0.1:0".to_owned(),
        pgproxy_bind_addr: "127.0.0.1:0".to_owned(),
        s3_gateway_bind_addr: "127.0.0.1:0".to_owned(),
        fs_grpc_bind_addr: "127.0.0.1:0".to_owned(),
        tls_cert_path: None,
        tls_key_path: None,
        database_url: std::env::var("BREVITY_DATABASE_URL").unwrap_or_else(|_| {
            "postgres://brevity:brevity@127.0.0.1:5432/brevity_control".to_owned()
        }),
        pg_admin_url: std::env::var("BREVITY_PG_ADMIN_URL")
            .unwrap_or_else(|_| "postgres://brevity:brevity@127.0.0.1:5432/postgres".to_owned()),
        s3_endpoint: std::env::var("BREVITY_S3_ENDPOINT")
            .unwrap_or_else(|_| "http://127.0.0.1:9000".to_owned()),
        s3_bucket: std::env::var("BREVITY_S3_BUCKET")
            .unwrap_or_else(|_| "brevity-local".to_owned()),
        s3_access_key: std::env::var("BREVITY_S3_ACCESS_KEY")
            .unwrap_or_else(|_| "brevity".to_owned()),
        s3_secret_key: std::env::var("BREVITY_S3_SECRET_KEY")
            .unwrap_or_else(|_| "brevitysecret".to_owned()),
        s3_region: "us-east-1".to_owned(),
        fs_root: base_dir.join("fs"),
        git_root: base_dir.join("git"),
        git_bin: "git".to_owned(),
        git_max_push_bytes: 134_217_728,
        recovery_dir: base_dir.join("recovery"),
        pgbackrest_stanza: "brevity".to_owned(),
        pgbackrest_bin: "pgbackrest".to_owned(),
        pg_bin_dir: None,
        root_key: TEST_ROOT_KEY.to_owned(),
        master_key: MasterKey::from_hex(TEST_MASTER_HEX).unwrap(),
        cors_origins: vec![],
    };

    let state = AppState::init(config).await.expect("state init");
    let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_addr = http_listener.local_addr().unwrap();
    let app = build_router(state.clone());
    tokio::spawn(async move {
        axum::serve(http_listener, app).await.unwrap();
    });

    let grpc_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let grpc_addr = grpc_listener.local_addr().unwrap();
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(grpc_listener);
    let svc = FsGrpcService::new(state.clone());
    tokio::spawn(async move {
        let _ = tonic::transport::Server::builder()
            .add_service(FsServiceServer::new(svc))
            .serve_with_incoming(incoming)
            .await;
    });

    (
        format!("http://{http_addr}"),
        format!("http://{grpc_addr}"),
        state,
        base_dir,
    )
}

fn authed<T>(token: &str, msg: T) -> Request<T> {
    let mut req = Request::new(msg);
    let val = MetadataValue::try_from(format!("Bearer {token}")).unwrap();
    req.metadata_mut().insert("authorization", val);
    req
}

#[tokio::test]
async fn p4_fs_jail_and_grpc_end_to_end() {
    let (base_url, grpc_url, state, base_dir) = spawn_test_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let t1_slug = format!("p4-acme-{suffix}");
    let t2_slug = format!("p4-globex-{suffix}");

    let t1: Value = http
        .post(format!("{base_url}/v1/tenants"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({ "slug": t1_slug }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let t1_uid = t1["uid"].as_str().unwrap().to_owned();

    let t2: Value = http
        .post(format!("{base_url}/v1/tenants"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({ "slug": t2_slug }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let t2_uid = t2["uid"].as_str().unwrap().to_owned();

    let crm_manifest = Manifest::parse_str(
        r#"
version = 1
[app]
name = "crm"
[[dirs]]
path = "imports"
[[dirs]]
path = "reports/monthly"
"#,
    )
    .unwrap()
    .into_resolved()
    .unwrap();

    let billing_manifest = Manifest::parse_str(
        r#"
version = 1
[app]
name = "billing"
[[dirs]]
path = "invoices"
"#,
    )
    .unwrap()
    .into_resolved()
    .unwrap();

    assert_eq!(
        http.post(format!("{base_url}/v1/apps/apply?tenant={t1_slug}"))
            .bearer_auth(TEST_ROOT_KEY)
            .json(&crm_manifest)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.post(format!("{base_url}/v1/apps/apply?tenant={t1_slug}"))
            .bearer_auth(TEST_ROOT_KEY)
            .json(&billing_manifest)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.post(format!("{base_url}/v1/apps/apply?tenant={t2_slug}"))
            .bearer_auth(TEST_ROOT_KEY)
            .json(&crm_manifest)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    assert!(state
        .config
        .fs_root
        .join(&t1_uid)
        .join("crm/imports")
        .is_dir());
    assert!(state
        .config
        .fs_root
        .join(&t1_uid)
        .join("crm/reports/monthly")
        .is_dir());

    std::fs::write(
        state.config.fs_root.join(&t2_uid).join("crm/secret.txt"),
        "tenant2-secret",
    )
    .unwrap();

    let crm_rw_tok = http
        .post(format!("{base_url}/v1/tenants/{t1_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "fs-rw",
            "app_scopes": { "mode": "list", "apps": ["crm"] },
            "capabilities": ["fs:read", "fs:write"]
        }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let crm_ro_tok = http
        .post(format!("{base_url}/v1/tenants/{t1_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "fs-ro",
            "app_scopes": { "mode": "list", "apps": ["crm"] },
            "capabilities": ["fs:read"]
        }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let all_rw_tok = http
        .post(format!("{base_url}/v1/tenants/{t1_slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "fs-all",
            "app_scopes": { "mode": "all" },
            "capabilities": ["fs:read", "fs:write"]
        }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let mut client = FsServiceClient::connect(grpc_url).await.unwrap();

    let root_entries = client
        .read_dir_plus(authed(
            &crm_rw_tok,
            ReadDirRequest {
                path: "/".to_owned(),
            },
        ))
        .await
        .unwrap()
        .into_inner()
        .entries;
    let names: Vec<String> = root_entries.into_iter().map(|e| e.name).collect();
    assert_eq!(names, vec!["crm"]);

    let billing_err = client
        .read_dir_plus(authed(
            &crm_rw_tok,
            ReadDirRequest {
                path: "billing".to_owned(),
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(billing_err.code(), Code::PermissionDenied);

    let ro_mkdir_err = client
        .mkdir(authed(
            &crm_ro_tok,
            MkdirRequest {
                path: "crm/denied".to_owned(),
                mode: 0o755,
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(ro_mkdir_err.code(), Code::PermissionDenied);

    let root_mkdir_err = client
        .mkdir(authed(
            &all_rw_tok,
            MkdirRequest {
                path: "newapp".to_owned(),
                mode: 0o755,
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(
        root_mkdir_err
            .metadata()
            .get("x-brevity-errno")
            .unwrap()
            .to_str()
            .unwrap(),
        libc::EROFS.to_string()
    );

    client
        .symlink(authed(
            &crm_rw_tok,
            SymlinkRequest {
                link_path: "crm/etc_escape".to_owned(),
                target: "../../../../etc/passwd".to_owned(),
            },
        ))
        .await
        .unwrap();
    let link_target = client
        .readlink(authed(
            &crm_rw_tok,
            PathRequest {
                path: "crm/etc_escape".to_owned(),
            },
        ))
        .await
        .unwrap()
        .into_inner()
        .target;
    assert_eq!(link_target, "../../../../etc/passwd");

    let open_escape_err = client
        .open(authed(
            &crm_rw_tok,
            OpenRequest {
                path: "crm/etc_escape".to_owned(),
                read: true,
                write: false,
                create: false,
                exclusive: false,
                truncate: false,
                append: false,
                mode: 0,
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(
        open_escape_err
            .metadata()
            .get("x-brevity-errno")
            .unwrap()
            .to_str()
            .unwrap(),
        libc::ELOOP.to_string()
    );

    let t2_target = format!("../../{t2_uid}/crm/secret.txt");
    client
        .symlink(authed(
            &crm_rw_tok,
            SymlinkRequest {
                link_path: "crm/t2_escape".to_owned(),
                target: t2_target,
            },
        ))
        .await
        .unwrap();

    let http_escape = http
        .get(format!("{base_url}/v1/apps/crm/fs/file/t2_escape"))
        .bearer_auth(&crm_rw_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(http_escape.status(), StatusCode::BAD_REQUEST);

    let open_resp = client
        .open(authed(
            &crm_rw_tok,
            OpenRequest {
                path: "crm/imports/data.txt".to_owned(),
                read: true,
                write: true,
                create: true,
                exclusive: false,
                truncate: true,
                append: false,
                mode: 0o644,
            },
        ))
        .await
        .unwrap()
        .into_inner();
    let h1 = open_resp.handle_id;

    client
        .write(authed(
            &crm_rw_tok,
            WriteRequest {
                handle_id: h1,
                offset: 0,
                data: b"hello fs jail".to_vec(),
            },
        ))
        .await
        .unwrap();
    client
        .flock(authed(
            &crm_rw_tok,
            FlockRequest {
                handle_id: h1,
                op: LockOp::Exclusive as i32,
                non_blocking: true,
            },
        ))
        .await
        .unwrap();

    let h2 = client
        .open(authed(
            &crm_rw_tok,
            OpenRequest {
                path: "crm/imports/data.txt".to_owned(),
                read: true,
                write: false,
                create: false,
                exclusive: false,
                truncate: false,
                append: false,
                mode: 0,
            },
        ))
        .await
        .unwrap()
        .into_inner()
        .handle_id;

    let flock_conflict = client
        .flock(authed(
            &crm_rw_tok,
            FlockRequest {
                handle_id: h2,
                op: LockOp::Exclusive as i32,
                non_blocking: true,
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(
        flock_conflict
            .metadata()
            .get("x-brevity-errno")
            .unwrap()
            .to_str()
            .unwrap(),
        libc::EWOULDBLOCK.to_string()
    );

    let read_data = client
        .read(authed(
            &crm_rw_tok,
            ReadRequest {
                handle_id: h2,
                offset: 0,
                size: 64,
            },
        ))
        .await
        .unwrap()
        .into_inner()
        .data;
    assert_eq!(read_data, b"hello fs jail");

    client
        .release(authed(&crm_rw_tok, HandleRequest { handle_id: h1 }))
        .await
        .unwrap();
    client
        .release(authed(&crm_rw_tok, HandleRequest { handle_id: h2 }))
        .await
        .unwrap();

    let exdev = client
        .rename(authed(
            &all_rw_tok,
            RenameRequest {
                old_path: "crm/imports/data.txt".to_owned(),
                new_path: "billing/invoices/data.txt".to_owned(),
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(
        exdev
            .metadata()
            .get("x-brevity-errno")
            .unwrap()
            .to_str()
            .unwrap(),
        libc::EXDEV.to_string()
    );

    assert_eq!(
        http.put(format!("{base_url}/v1/apps/crm/fs/file/imports/http.txt"))
            .bearer_auth(&crm_rw_tok)
            .body("via-http-fs")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let http_read = http
        .get(format!("{base_url}/v1/apps/crm/fs/file/imports/http.txt"))
        .bearer_auth(&crm_ro_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(http_read.status(), StatusCode::OK);
    assert_eq!(http_read.text().await.unwrap(), "via-http-fs");

    let _ = std::fs::remove_dir_all(&base_dir);
}
