use std::path::PathBuf;
use std::time::Duration;

use reqwest::header::{ETAG, IF_MATCH, RANGE};
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio_stream::wrappers::TcpListenerStream;
use uuid::Uuid;

use brevity_cli::machine::daemon::run_daemon;
use brevity_proto::fs::fs_service_server::FsServiceServer;
use brevity_proto::machine::machine_service_server::MachineServiceServer;
use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, AppState, Config, FsGrpcService, MachineGrpcService};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "p-machines-fs-root-key";

async fn spawn_server() -> (String, String, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_p_mfs_{run_id}"));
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
    let app = build_router(state.clone());
    let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_addr = http_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(http_listener, app).await.unwrap();
    });

    let grpc_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let grpc_addr = grpc_listener.local_addr().unwrap();
    let fs_svc = FsGrpcService::new(state.clone());
    let machine_svc = MachineGrpcService::new(state.clone());
    tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(FsServiceServer::new(fs_svc))
            .add_service(
                MachineServiceServer::new(machine_svc).max_decoding_message_size(16 * 1024 * 1024),
            )
            .serve_with_incoming(TcpListenerStream::new(grpc_listener))
            .await
            .unwrap();
    });

    (
        format!("http://{http_addr}"),
        format!("http://{grpc_addr}"),
        state,
        base_dir,
    )
}

#[tokio::test]
async fn p_machines_fs_http_and_fuse_end_to_end() {
    let (http_url, grpc_url, state, base_dir) = spawn_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let tenant_slug = format!("mfs-{suffix}");
    let email = format!("owner-{suffix}@example.com");

    let jwt = http
        .post(format!("{http_url}/v1/bootstrap/admin"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({ "email": email, "password": "strongpassword123" }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let tenant_id = Uuid::parse_str(
        http.post(format!("{http_url}/v1/tenants"))
            .bearer_auth(&jwt)
            .json(&json!({ "slug": tenant_slug }))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()["id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();

    let join_token = http
        .post(format!(
            "{http_url}/v1/tenants/{tenant_slug}/machine-tokens"
        ))
        .bearer_auth(&jwt)
        .json(&json!({ "name": "fs-pool", "max_uses": 5 }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let agent_tok = http
        .post(format!("{http_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(&jwt)
        .json(&json!({
            "agent_id": "fs-agent",
            "app_scopes": { "mode": "all" },
            "machine_scopes": { "mode": "all" },
            "capabilities": ["machine:fs:write"]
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

    let rw_dir = base_dir.join("rw_root");
    let ro_dir = base_dir.join("ro_root");
    std::fs::create_dir_all(&rw_dir).unwrap();
    std::fs::create_dir_all(&ro_dir).unwrap();
    std::fs::write(ro_dir.join("readme.txt"), "immutable content").unwrap();
    std::os::unix::fs::symlink("/etc/passwd", rw_dir.join("escape_link")).unwrap();

    let cfg_path = base_dir.join("machine.toml");
    std::fs::write(
        &cfg_path,
        format!(
            "version = 1\n[machine]\nname = \"fs-box\"\napi_url = \"{http_url}\"\ngrpc_url = \"{grpc_url}\"\nephemeral = true\n[fs]\nenabled = true\n[[fs.roots]]\nname = \"work\"\npath = \"{}\"\nread_only = false\n[[fs.roots]]\nname = \"docs\"\npath = \"{}\"\nread_only = true\n",
            rw_dir.display(),
            ro_dir.display()
        ),
    )
    .unwrap();

    let (ready_tx, ready_rx) = oneshot::channel();
    let cfg_clone = cfg_path.clone();
    let jt_clone = join_token.clone();
    let daemon_task =
        tokio::spawn(async move { run_daemon(cfg_clone, Some(jt_clone), Some(ready_tx)).await });
    let slug = tokio::time::timeout(Duration::from_secs(5), ready_rx)
        .await
        .unwrap()
        .unwrap();

    let root_list: Value = http
        .get(format!("{http_url}/v1/machines/{slug}/fs/list"))
        .bearer_auth(&agent_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let names: Vec<&str> = root_list
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"work"));
    assert!(names.contains(&"docs"));

    let mk = http
        .post(format!("{http_url}/v1/machines/{slug}/fs/mkdir/work/sub"))
        .bearer_auth(&agent_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(mk.status(), StatusCode::OK);

    let put1 = http
        .put(format!(
            "{http_url}/v1/machines/{slug}/fs/file/work/sub/hello.txt"
        ))
        .bearer_auth(&agent_tok)
        .body("0123456789abcdef")
        .send()
        .await
        .unwrap();
    assert_eq!(put1.status(), StatusCode::OK);
    let etag1 = put1
        .headers()
        .get(ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();

    let range_resp = http
        .get(format!(
            "{http_url}/v1/machines/{slug}/fs/file/work/sub/hello.txt"
        ))
        .bearer_auth(&agent_tok)
        .header(RANGE, "bytes=4-9")
        .send()
        .await
        .unwrap();
    assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(range_resp.text().await.unwrap(), "456789");

    let conflict_put = http
        .put(format!(
            "{http_url}/v1/machines/{slug}/fs/file/work/sub/hello.txt"
        ))
        .bearer_auth(&agent_tok)
        .header(IF_MATCH, "\"stale-etag\"")
        .body("should fail")
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_put.status(), StatusCode::PRECONDITION_FAILED);

    let ok_put2 = http
        .put(format!(
            "{http_url}/v1/machines/{slug}/fs/file/work/sub/hello.txt"
        ))
        .bearer_auth(&agent_tok)
        .header(IF_MATCH, &etag1)
        .body("updated-body")
        .send()
        .await
        .unwrap();
    assert_eq!(ok_put2.status(), StatusCode::OK);

    let rename_resp = http
        .post(format!("{http_url}/v1/machines/{slug}/fs/rename"))
        .bearer_auth(&agent_tok)
        .json(&json!({ "from": "work/sub/hello.txt", "to": "work/sub/moved.txt" }))
        .send()
        .await
        .unwrap();
    assert_eq!(rename_resp.status(), StatusCode::OK);

    let escape_resp = http
        .get(format!(
            "{http_url}/v1/machines/{slug}/fs/file/work/escape_link"
        ))
        .bearer_auth(&agent_tok)
        .send()
        .await
        .unwrap();
    assert!(
        escape_resp.status() == StatusCode::FORBIDDEN
            || escape_resp.status() == StatusCode::NOT_FOUND
            || escape_resp.status() == StatusCode::BAD_REQUEST
    );

    let ro_write = http
        .put(format!(
            "{http_url}/v1/machines/{slug}/fs/file/docs/hack.txt"
        ))
        .bearer_auth(&agent_tok)
        .body("nope")
        .send()
        .await
        .unwrap();
    assert_eq!(ro_write.status(), StatusCode::FORBIDDEN);

    let ro_read = http
        .get(format!(
            "{http_url}/v1/machines/{slug}/fs/file/docs/readme.txt"
        ))
        .bearer_auth(&agent_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(ro_read.status(), StatusCode::OK);
    assert_eq!(ro_read.text().await.unwrap(), "immutable content");

    let del_rec = http
        .delete(format!(
            "{http_url}/v1/machines/{slug}/fs/file/work/sub?recursive=true"
        ))
        .bearer_auth(&agent_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(del_rec.status(), StatusCode::NO_CONTENT);
    assert!(!rw_dir.join("sub").exists());

    #[cfg(target_os = "linux")]
    if std::path::Path::new("/dev/fuse").exists() {
        let mnt = base_dir.join("mnt_machine");
        std::fs::create_dir_all(&mnt).unwrap();
        let handle = brevity_cli::mount::start_mount_with_machine(
            &mnt,
            &grpc_url,
            agent_tok.clone(),
            None,
            Some(slug.clone()),
            Duration::from_secs(1),
        )
        .await
        .unwrap();

        let mnt_for_io = mnt.clone();
        tokio::task::spawn_blocking(move || {
            let entries: Vec<String> = std::fs::read_dir(&mnt_for_io)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert!(entries.contains(&"work".to_owned()));
            assert!(entries.contains(&"docs".to_owned()));

            let ro_content = std::fs::read_to_string(mnt_for_io.join("docs/readme.txt")).unwrap();
            assert_eq!(ro_content, "immutable content");
            assert!(std::fs::write(mnt_for_io.join("docs/bad.txt"), "x").is_err());

            std::fs::create_dir(mnt_for_io.join("work/fuse_dir")).unwrap();
            std::fs::write(mnt_for_io.join("work/fuse_dir/a.txt"), "hello-fuse").unwrap();
            assert_eq!(
                std::fs::read_to_string(mnt_for_io.join("work/fuse_dir/a.txt")).unwrap(),
                "hello-fuse"
            );
            std::fs::remove_file(mnt_for_io.join("work/fuse_dir/a.txt")).unwrap();
            std::fs::remove_dir(mnt_for_io.join("work/fuse_dir")).unwrap();
        })
        .await
        .unwrap();

        handle.unmount().await.unwrap();
    }

    daemon_task.abort();
    let _ = sqlx::query("DELETE FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .execute(&state.control_pool)
        .await;
    let _ = std::fs::remove_dir_all(&base_dir);
}
