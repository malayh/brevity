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
use brevity_proto::fs::ReadDirRequest;
use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, AppState, Config, FsGrpcService};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "pat-test-root-key";

async fn spawn_test_server() -> (String, String, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_pat_{run_id}"));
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
    let grpc_svc = FsGrpcService::new(state);
    tokio::spawn(async move {
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(grpc_listener);
        tonic::transport::Server::builder()
            .add_service(FsServiceServer::new(grpc_svc))
            .serve_with_incoming(incoming)
            .await
            .unwrap();
    });

    (
        format!("http://{http_addr}"),
        format!("http://{grpc_addr}"),
        base_dir,
    )
}

#[tokio::test]
async fn user_pat_lifecycle_and_grpc_mount_auth() {
    let (base, grpc_url, base_dir) = spawn_test_server().await;
    let client = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let tenant_a = format!("pat-a-{suffix}");
    let tenant_b = format!("pat-b-{suffix}");
    let email = format!("pat-{suffix}@example.com");

    for slug in [&tenant_a, &tenant_b] {
        let resp = client
            .post(format!("{base}/v1/tenants"))
            .bearer_auth(TEST_ROOT_KEY)
            .json(&json!({ "slug": slug }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
    }

    let add_user = client
        .post(format!("{base}/v1/tenants/{tenant_a}/users"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({ "email": email, "password": "password1234", "role": "owner" }))
        .send()
        .await
        .unwrap();
    assert_eq!(add_user.status(), StatusCode::CREATED);

    let login_resp: Value = client
        .post(format!("{base}/v1/auth/login"))
        .json(&json!({ "email": email, "password": "password1234" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let jwt = login_resp["token"].as_str().unwrap();

    let pat_resp = client
        .post(format!("{base}/v1/auth/tokens"))
        .bearer_auth(jwt)
        .json(&json!({ "name": "laptop-cli" }))
        .send()
        .await
        .unwrap();
    assert_eq!(pat_resp.status(), StatusCode::CREATED);
    let pat_json: Value = pat_resp.json().await.unwrap();
    let pat = pat_json["token"].as_str().unwrap().to_owned();
    let pat_id = pat_json["metadata"]["id"].as_str().unwrap().to_owned();
    assert!(pat.starts_with("brv_pat_"));
    assert!(pat_json["metadata"]["expires_at"].is_null());

    let me_resp = client
        .get(format!("{base}/v1/auth/me"))
        .bearer_auth(&pat)
        .send()
        .await
        .unwrap();
    assert_eq!(me_resp.status(), StatusCode::OK);

    let list_resp: Value = client
        .get(format!("{base}/v1/auth/tokens"))
        .bearer_auth(&pat)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list_resp.as_array().unwrap().len(), 1);

    let manifest = Manifest::parse_str(
        r#"
version = 1
[app]
name = "notes"
[[dirs]]
path = "docs"
"#,
    )
    .unwrap()
    .into_resolved()
    .unwrap();
    let apply_resp = client
        .post(format!("{base}/v1/apps/apply?tenant={tenant_a}"))
        .bearer_auth(&pat)
        .json(&manifest)
        .send()
        .await
        .unwrap();
    assert_eq!(apply_resp.status(), StatusCode::OK);

    let mut grpc = FsServiceClient::connect(grpc_url).await.unwrap();

    let mut missing_tenant_req = Request::new(ReadDirRequest {
        path: String::new(),
    });
    missing_tenant_req.metadata_mut().insert(
        "authorization",
        MetadataValue::try_from(format!("Bearer {pat}")).unwrap(),
    );
    let err = grpc.read_dir_plus(missing_tenant_req).await.unwrap_err();
    assert_eq!(err.code(), Code::InvalidArgument);

    let mut wrong_tenant_req = Request::new(ReadDirRequest {
        path: String::new(),
    });
    wrong_tenant_req.metadata_mut().insert(
        "authorization",
        MetadataValue::try_from(format!("Bearer {pat}")).unwrap(),
    );
    wrong_tenant_req.metadata_mut().insert(
        "x-brevity-tenant",
        MetadataValue::try_from(tenant_b.as_str()).unwrap(),
    );
    let err = grpc.read_dir_plus(wrong_tenant_req).await.unwrap_err();
    assert_eq!(err.code(), Code::PermissionDenied);

    let mut ok_req = Request::new(ReadDirRequest {
        path: String::new(),
    });
    ok_req.metadata_mut().insert(
        "authorization",
        MetadataValue::try_from(format!("Bearer {pat}")).unwrap(),
    );
    ok_req.metadata_mut().insert(
        "x-brevity-tenant",
        MetadataValue::try_from(tenant_a.as_str()).unwrap(),
    );
    let dir_resp = grpc.read_dir_plus(ok_req).await.unwrap().into_inner();
    assert!(dir_resp.entries.iter().any(|e| e.name == "notes"));

    let revoke_resp = client
        .delete(format!("{base}/v1/auth/tokens/{pat_id}"))
        .bearer_auth(&pat)
        .send()
        .await
        .unwrap();
    assert_eq!(revoke_resp.status(), StatusCode::OK);

    let after_http = client
        .get(format!("{base}/v1/auth/me"))
        .bearer_auth(&pat)
        .send()
        .await
        .unwrap();
    assert_eq!(after_http.status(), StatusCode::UNAUTHORIZED);

    let mut after_grpc_req = Request::new(ReadDirRequest {
        path: String::new(),
    });
    after_grpc_req.metadata_mut().insert(
        "authorization",
        MetadataValue::try_from(format!("Bearer {pat}")).unwrap(),
    );
    after_grpc_req.metadata_mut().insert(
        "x-brevity-tenant",
        MetadataValue::try_from(tenant_a.as_str()).unwrap(),
    );
    let err = grpc.read_dir_plus(after_grpc_req).await.unwrap_err();
    assert_eq!(err.code(), Code::Unauthenticated);

    let _ = std::fs::remove_dir_all(&base_dir);
}
