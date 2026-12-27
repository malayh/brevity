use std::path::PathBuf;
use std::time::Duration;

use axum::routing::get;
use axum::Router;
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio_stream::wrappers::TcpListenerStream;
use uuid::Uuid;

use brevity_cli::machine::attach::{AttachOpts, AttachSession};
use brevity_cli::machine::daemon::run_daemon;
use brevity_proto::machine::machine_service_server::MachineServiceServer;
use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, AppState, Config, MachineGrpcService};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "p-machines-attach-root-key";

async fn spawn_server() -> (String, String, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_p_matt_{run_id}"));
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
    let machine_svc = MachineGrpcService::new(state.clone());
    tokio::spawn(async move {
        tonic::transport::Server::builder()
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
async fn p_machines_attach_manifest_tunnel_and_clean_lease_release() {
    let (http_url, grpc_url, state, base_dir) = spawn_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let tenant_slug = format!("matt-{suffix}");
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
        .json(&json!({ "name": "attach-join", "max_uses": 5 }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let token_a = http
        .post(format!("{http_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(&jwt)
        .json(&json!({
            "agent_id": "attach-a",
            "app_scopes": { "mode": "all" },
            "machine_scopes": { "mode": "all" },
            "capabilities": ["machine:read", "machine:tunnel", "machine:lease", "machine:exec"],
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

    let token_b = http
        .post(format!("{http_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(&jwt)
        .json(&json!({
            "agent_id": "attach-b",
            "app_scopes": { "mode": "all" },
            "machine_scopes": { "mode": "all" },
            "capabilities": ["machine:read", "machine:exec"],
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

    let local_svc_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local_svc_addr = local_svc_listener.local_addr().unwrap();
    let svc_router = Router::new().route("/ping", get(|| async { "pong-from-machine" }));
    tokio::spawn(async move {
        axum::serve(local_svc_listener, svc_router).await.unwrap();
    });

    let cfg_path = base_dir.join("machine.toml");
    std::fs::create_dir_all(&base_dir).unwrap();
    std::fs::write(
        &cfg_path,
        format!(
            r#"
version = 1

[machine]
name = "attach-box"
api_url = "{http_url}"
grpc_url = "{grpc_url}"
ephemeral = true

[exec]
enabled = true

[net]
enabled = true

[[net.services]]
name = "demo-http"
target = "{local_svc_addr}"
protocol = "tcp"
"#
        ),
    )
    .unwrap();

    let (ready_tx, ready_rx) = oneshot::channel();
    let daemon_task = tokio::spawn(run_daemon(cfg_path, Some(join_token), Some(ready_tx)));
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), ready_rx)
            .await
            .unwrap()
            .unwrap(),
        "attach-box"
    );

    let manifest_path = base_dir.join("attach_manifest.json");
    let session = AttachSession::attach(AttachOpts {
        base_url: http_url.clone(),
        grpc_url: grpc_url.clone(),
        token: token_a.clone(),
        machine: "attach-box".to_owned(),
        tenant: None,
        wait: 5,
        mount: None,
        services: vec!["all".to_owned()],
        lease_secs: Some(60),
        lease_surface: "all".to_owned(),
        manifest_out: Some(manifest_path.clone()),
    })
    .await
    .expect("attach session");

    let written_raw = std::fs::read_to_string(&manifest_path).unwrap();
    let written_manifest: Value = serde_json::from_str(&written_raw).unwrap();
    assert_eq!(written_manifest, session.manifest);
    assert_eq!(written_manifest["machine"], "attach-box");
    assert_eq!(written_manifest["lease"]["surface"], "all");

    let tunnel_addr = written_manifest["services"]["demo-http"]["local_addr"]
        .as_str()
        .expect("demo-http tunnel addr")
        .to_owned();
    let body = http
        .get(format!("http://{tunnel_addr}/ping"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(body, "pong-from-machine");

    let blocked_exec = http
        .post(format!("{http_url}/v1/machines/attach-box/exec"))
        .bearer_auth(&token_b)
        .json(&json!({ "cmd": ["echo", "hi"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_exec.status(), StatusCode::CONFLICT);

    let leases_before: Value = http
        .get(format!("{http_url}/v1/machines/attach-box/leases"))
        .bearer_auth(&token_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(leases_before.as_array().unwrap().len(), 1);

    session.shutdown().await;

    let leases_after: Value = http
        .get(format!("{http_url}/v1/machines/attach-box/leases"))
        .bearer_auth(&token_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(leases_after.as_array().unwrap().len(), 0);

    let unblocked_exec = http
        .post(format!("{http_url}/v1/machines/attach-box/exec"))
        .bearer_auth(&token_b)
        .json(&json!({ "cmd": ["echo", "after-release"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(unblocked_exec.status(), StatusCode::OK);

    daemon_task.abort();
    let _ = sqlx::query("DELETE FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .execute(&state.control_pool)
        .await;
    let _ = std::fs::remove_dir_all(&base_dir);
}
