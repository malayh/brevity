use std::path::PathBuf;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio_stream::wrappers::TcpListenerStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use brevity_cli::machine::daemon::run_daemon;
use brevity_proto::machine::machine_service_server::MachineServiceServer;
use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, AppState, Config, MachineGrpcService};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "p-machines-exec-root-key";

async fn spawn_server() -> (String, String, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_p_exec_{run_id}"));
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
async fn p_machines_exec_and_pty_end_to_end() {
    let (http_url, grpc_url, state, base_dir) = spawn_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let tenant_slug = format!("mexec-{suffix}");
    let email = format!("owner-{suffix}@example.com");

    let boot = http
        .post(format!("{http_url}/v1/bootstrap/admin"))
        .bearer_auth(TEST_ROOT_KEY)
        .json(&json!({ "email": email, "password": "strongpassword123" }))
        .send()
        .await
        .unwrap();
    let jwt = boot.json::<Value>().await.unwrap()["token"]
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
        .json(&json!({ "name": "exec-pool", "max_uses": 5 }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let tok_a = mint_token(&http, &http_url, &jwt, &tenant_slug, "agent-a").await;
    let tok_b = mint_token(&http, &http_url, &jwt, &tenant_slug, "agent-b").await;

    let work_dir = base_dir.join("work");
    std::fs::create_dir_all(&work_dir).unwrap();

    let disabled_cfg = base_dir.join("disabled.toml");
    std::fs::write(
        &disabled_cfg,
        format!(
            "version = 1\n[machine]\nname = \"exec-off\"\napi_url = \"{http_url}\"\ngrpc_url = \"{grpc_url}\"\nephemeral = true\n"
        ),
    )
    .unwrap();
    let (r_tx, r_rx) = oneshot::channel();
    let d_cfg = disabled_cfg.clone();
    let d_jt = join_token.clone();
    let disabled_task =
        tokio::spawn(async move { run_daemon(d_cfg, Some(d_jt), Some(r_tx)).await });
    let disabled_slug = tokio::time::timeout(Duration::from_secs(5), r_rx)
        .await
        .unwrap()
        .unwrap();

    let denied_exec = http
        .post(format!("{http_url}/v1/machines/{disabled_slug}/exec"))
        .bearer_auth(&tok_a)
        .json(&json!({ "cmd": ["echo", "nope"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(denied_exec.status(), StatusCode::FORBIDDEN);
    disabled_task.abort();

    let main_cfg = base_dir.join("main.toml");
    std::fs::write(
        &main_cfg,
        format!(
            "version = 1\n[machine]\nname = \"exec-box\"\napi_url = \"{http_url}\"\ngrpc_url = \"{grpc_url}\"\nephemeral = true\n[exec]\nenabled = true\nshell = \"/bin/sh\"\ndefault_cwd = \"{}\"\ntimeout_secs = 30\nallow_pty = true\nallowed_prefixes = [\"/bin/sh\", \"sh\", \"echo\"]\ndenied_env = [\"SECRET_TOKEN\"]\n",
            work_dir.display()
        ),
    )
    .unwrap();
    let (m_tx, m_rx) = oneshot::channel();
    let m_cfg = main_cfg.clone();
    let m_jt = join_token.clone();
    let main_task = tokio::spawn(async move { run_daemon(m_cfg, Some(m_jt), Some(m_tx)).await });
    let slug = tokio::time::timeout(Duration::from_secs(5), m_rx)
        .await
        .unwrap()
        .unwrap();

    let unary_ok: Value = http
        .post(format!("{http_url}/v1/machines/{slug}/exec"))
        .bearer_auth(&tok_a)
        .json(&json!({
            "cmd": ["sh", "-c", "echo hello-out; echo hello-err >&2; echo SECRET=$SECRET_TOKEN; exit 7"],
            "env": { "SECRET_TOKEN": "should-be-stripped" }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(unary_ok["exit_code"], 7);
    assert!(unary_ok["stdout"].as_str().unwrap().contains("hello-out"));
    assert!(unary_ok["stdout"].as_str().unwrap().contains("SECRET=\n"));
    assert!(unary_ok["stderr"].as_str().unwrap().contains("hello-err"));
    assert_eq!(unary_ok["timed_out"], false);

    let blocked_prefix = http
        .post(format!("{http_url}/v1/machines/{slug}/exec"))
        .bearer_auth(&tok_a)
        .json(&json!({ "cmd": ["uname", "-a"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_prefix.status(), StatusCode::FORBIDDEN);

    let pid_file = work_dir.join("bg_sleep.pid");
    let timeout_resp: Value = http
        .post(format!("{http_url}/v1/machines/{slug}/exec"))
        .bearer_auth(&tok_a)
        .json(&json!({
            "cmd": ["sh", "-c", format!("sleep 30 & echo $! > {}; wait", pid_file.display())],
            "timeout_secs": 1
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(timeout_resp["timed_out"], true);
    tokio::time::sleep(Duration::from_millis(300)).await;
    if let Ok(pid_str) = std::fs::read_to_string(&pid_file) {
        if let Ok(bg_pid) = pid_str.trim().parse::<i32>() {
            let alive = unsafe { libc::kill(bg_pid, 0) } == 0;
            assert!(!alive, "background child process survived timeout kill");
        }
    }

    let stream_text = http
        .post(format!("{http_url}/v1/machines/{slug}/exec?stream=true"))
        .bearer_auth(&tok_a)
        .json(&json!({ "cmd": ["sh", "-c", "echo s-out; echo s-err >&2; exit 3"] }))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(stream_text.contains("s-out"));
    assert!(stream_text.contains("s-err"));
    assert!(stream_text.contains("\"exit_code\":3"));

    let lease_resp = http
        .post(format!("{http_url}/v1/machines/{slug}/leases"))
        .bearer_auth(&tok_a)
        .json(&json!({ "surface": "exec", "ttl_secs": 120 }))
        .send()
        .await
        .unwrap();
    assert_eq!(lease_resp.status(), StatusCode::CREATED);

    let blocked_b = http
        .post(format!("{http_url}/v1/machines/{slug}/exec"))
        .bearer_auth(&tok_b)
        .json(&json!({ "cmd": ["echo", "blocked"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_b.status(), StatusCode::CONFLICT);
    let blocked_body: Value = blocked_b.json().await.unwrap();
    assert_eq!(blocked_body["code"], "machine_leased");

    let ws_base = http_url.replacen("http://", "ws://", 1);
    let mut blocked_pty_req = format!("{ws_base}/v1/machines/{slug}/pty")
        .into_client_request()
        .unwrap();
    blocked_pty_req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {tok_b}")).unwrap(),
    );
    assert!(tokio_tungstenite::connect_async(blocked_pty_req)
        .await
        .is_err());

    let mut pty_req = format!("{ws_base}/v1/machines/{slug}/pty?cols=100&rows=30")
        .into_client_request()
        .unwrap();
    pty_req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {tok_a}")).unwrap(),
    );
    let (ws_stream, _) = tokio_tungstenite::connect_async(pty_req).await.unwrap();
    let (mut ws_tx, mut ws_rx) = ws_stream.split();

    ws_tx
        .send(Message::Text(
            json!({ "type": "resize", "cols": 120, "rows": 40 })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    ws_tx
        .send(Message::Binary(b"echo PTY_HELLO_42\n".to_vec().into()))
        .await
        .unwrap();
    ws_tx
        .send(Message::Binary(b"sleep 10\n".to_vec().into()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;
    ws_tx
        .send(Message::Text(
            json!({ "type": "signal", "signal": "SIGINT" })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    ws_tx
        .send(Message::Binary(b"exit 0\n".to_vec().into()))
        .await
        .unwrap();

    let mut captured = String::new();
    let mut saw_exit = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_secs(2), ws_rx.next()).await {
            Ok(Some(Ok(Message::Binary(b)))) => {
                captured.push_str(&String::from_utf8_lossy(&b));
            }
            Ok(Some(Ok(Message::Text(t)))) => {
                if let Ok(v) = serde_json::from_str::<Value>(&t) {
                    if v["type"].as_str() == Some("exit") {
                        saw_exit = true;
                        break;
                    }
                }
            }
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) => break,
            _ => break,
        }
    }
    assert!(captured.contains("PTY_HELLO_42"), "pty output: {captured}");
    assert!(saw_exit, "expected pty exit frame");

    main_task.abort();
    let _ = sqlx::query("DELETE FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .execute(&state.control_pool)
        .await;
    let _ = std::fs::remove_dir_all(&base_dir);
}

async fn mint_token(
    http: &Client,
    http_url: &str,
    jwt: &str,
    tenant_slug: &str,
    agent: &str,
) -> String {
    http.post(format!("{http_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(jwt)
        .json(&json!({
            "agent_id": agent,
            "app_scopes": { "mode": "all" },
            "machine_scopes": { "mode": "all" },
            "capabilities": ["machine:exec", "machine:lease"],
        }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned()
}
