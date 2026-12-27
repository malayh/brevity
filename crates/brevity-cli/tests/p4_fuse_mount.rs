#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs as unix_fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use uuid::Uuid;

use brevity_cli::mount::start_mount;
use brevity_core::manifest::Manifest;
use brevity_proto::fs::fs_service_server::FsServiceServer;
use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, AppState, Config, FsGrpcService};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "p4-fuse-root-key";

async fn spawn_server() -> (String, String, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_p4_fuse_{run_id}"));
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
    let svc = FsGrpcService::new(state);
    tokio::spawn(async move {
        let _ = tonic::transport::Server::builder()
            .add_service(FsServiceServer::new(svc))
            .serve_with_incoming(incoming)
            .await;
    });

    (
        format!("http://{http_addr}"),
        format!("http://{grpc_addr}"),
        base_dir,
    )
}

#[tokio::test]
async fn p4_fuse_mount_end_to_end() {
    if !std::path::Path::new("/dev/fuse").exists() {
        return;
    }

    let (base_url, grpc_url, base_dir) = spawn_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let slug = format!("p4-fuse-{suffix}");

    assert_eq!(
        http.post(format!("{base_url}/v1/tenants"))
            .bearer_auth(TEST_ROOT_KEY)
            .json(&json!({ "slug": slug }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );

    let crm_manifest = Manifest::parse_str(
        r#"
version = 1
[app]
name = "crm"
[[dirs]]
path = "imports"
"#,
    )
    .unwrap()
    .into_resolved()
    .unwrap();
    assert_eq!(
        http.post(format!("{base_url}/v1/apps/apply?tenant={slug}"))
            .bearer_auth(TEST_ROOT_KEY)
            .json(&crm_manifest)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let token = http
        .post(format!("{base_url}/v1/tenants/{slug}/tokens"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({
            "agent_id": "fuse-bot",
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

    let mnt_tenant = base_dir.join("mnt_tenant");
    let mnt_crm_a = base_dir.join("mnt_crm_a");
    let mnt_crm_b = base_dir.join("mnt_crm_b");
    fs::create_dir_all(&mnt_tenant).unwrap();
    fs::create_dir_all(&mnt_crm_a).unwrap();
    fs::create_dir_all(&mnt_crm_b).unwrap();

    let handle_tenant = start_mount(
        &mnt_tenant,
        &grpc_url,
        token.clone(),
        None,
        Duration::from_secs(1),
    )
    .await
    .unwrap();
    let handle_a = start_mount(
        &mnt_crm_a,
        &grpc_url,
        token.clone(),
        Some("crm".to_owned()),
        Duration::from_secs(1),
    )
    .await
    .unwrap();
    let handle_b = start_mount(
        &mnt_crm_b,
        &grpc_url,
        token.clone(),
        Some("crm".to_owned()),
        Duration::from_secs(1),
    )
    .await
    .unwrap();

    let mt = mnt_tenant.clone();
    let ma = mnt_crm_a.clone();
    let mb = mnt_crm_b.clone();

    let test_res = tokio::task::spawn_blocking(move || {
        let root_entries: Vec<String> = fs::read_dir(&mt)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(root_entries, vec!["crm"]);

        assert!(fs::create_dir(mt.join("cannot_create_at_root")).is_err());

        fs::create_dir(ma.join("work")).unwrap();
        fs::write(ma.join("work/hello.txt"), "v1-content").unwrap();
        fs::rename(ma.join("work/hello.txt"), ma.join("work/moved.txt")).unwrap();
        assert_eq!(
            fs::read_to_string(ma.join("work/moved.txt")).unwrap(),
            "v1-content"
        );

        unix_fs::symlink("moved.txt", ma.join("work/link.txt")).unwrap();
        assert_eq!(
            fs::read_link(ma.join("work/link.txt")).unwrap(),
            PathBuf::from("moved.txt")
        );
        assert_eq!(
            fs::read_to_string(ma.join("work/link.txt")).unwrap(),
            "v1-content"
        );

        assert_eq!(
            fs::read_to_string(mb.join("work/moved.txt")).unwrap(),
            "v1-content"
        );
        fs::write(ma.join("work/moved.txt"), "v2-updated-across-mounts").unwrap();
        assert_eq!(
            fs::read_to_string(mb.join("work/moved.txt")).unwrap(),
            "v2-updated-across-mounts"
        );

        let repo = ma.join("repo");
        fs::create_dir(&repo).unwrap();
        assert!(Command::new("git")
            .args(["init"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());
        assert!(Command::new("git")
            .args(["config", "user.email", "bot@brevity.local"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());
        assert!(Command::new("git")
            .args(["config", "user.name", "Brevity Bot"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());
        fs::write(repo.join("README.md"), "# Brevity FUSE repo\n").unwrap();
        assert!(Command::new("git")
            .args(["add", "README.md"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());
        let cfg_dump = fs::read_to_string(repo.join(".git/config")).unwrap_or_default();
        let commit_out = Command::new("git")
            .args(["commit", "-m", "initial commit"])
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(
            commit_out.status.success(),
            "git commit failed: {}\n.git/config was: {:?}",
            String::from_utf8_lossy(&commit_out.stderr),
            cfg_dump
        );
    })
    .await;

    let _ = handle_tenant.unmount().await;
    let _ = handle_a.unmount().await;
    let _ = handle_b.unmount().await;
    let _ = fs::remove_dir_all(&base_dir);
    test_res.unwrap();
}
