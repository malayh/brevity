use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio_stream::wrappers::TcpListenerStream;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use brevity_cli::machine::daemon::run_daemon;
use brevity_core::manifest::Manifest;
use brevity_proto::machine::machine_service_server::MachineServiceServer;
use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, AppState, Config, MachineGrpcService};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "p-machines-ui-contracts-root";

async fn spawn_mock_rfb() -> (String, Arc<Mutex<Vec<u8>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let seen: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_bg = seen.clone();

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let log = seen_bg.clone();
            tokio::spawn(async move {
                let _ = serve_rfb(&mut stream, &log).await;
            });
        }
    });

    (addr, seen)
}

async fn serve_rfb(stream: &mut TcpStream, seen: &Arc<Mutex<Vec<u8>>>) -> std::io::Result<()> {
    stream.write_all(b"RFB 003.008\n").await?;
    let mut ver = [0u8; 12];
    stream.read_exact(&mut ver).await?;
    stream.write_all(&[1u8, 1u8]).await?;
    let mut sec = [0u8; 1];
    stream.read_exact(&mut sec).await?;
    stream.write_all(&0u32.to_be_bytes()).await?;
    let mut cinit = [0u8; 1];
    stream.read_exact(&mut cinit).await?;

    let mut sinit = vec![0u8; 28];
    sinit[0..2].copy_from_slice(&32u16.to_be_bytes());
    sinit[2..4].copy_from_slice(&32u16.to_be_bytes());
    sinit[4] = 32;
    sinit[5] = 24;
    sinit[7] = 1;
    sinit[20..24].copy_from_slice(&4u32.to_be_bytes());
    sinit[24..28].copy_from_slice(b"test");
    stream.write_all(&sinit).await?;

    loop {
        let mut msg = [0u8; 1];
        if stream.read_exact(&mut msg).await.is_err() {
            break;
        }
        seen.lock().unwrap().push(msg[0]);
        match msg[0] {
            3 => {
                let mut rest = [0u8; 9];
                stream.read_exact(&mut rest).await?;
                stream.write_all(&[0u8, 0u8, 0u8, 0u8]).await?;
            }
            4 => {
                let mut rest = [0u8; 7];
                stream.read_exact(&mut rest).await?;
            }
            5 => {
                let mut rest = [0u8; 5];
                stream.read_exact(&mut rest).await?;
            }
            _ => break,
        }
    }
    Ok(())
}

async fn spawn_server() -> (String, String, AppState, PathBuf) {
    let base_dir = std::env::temp_dir().join(format!("brevity-ui-contracts-{}", Uuid::new_v4()));
    let fs_root = base_dir.join("fs");
    let recovery_dir = base_dir.join("recovery");
    std::fs::create_dir_all(&fs_root).unwrap();
    std::fs::create_dir_all(&recovery_dir).unwrap();

    let cfg = Config {
        bind_addr: "127.0.0.1:0".to_owned(),
        pgproxy_bind_addr: "127.0.0.1:0".to_owned(),
        s3_gateway_bind_addr: "127.0.0.1:0".to_owned(),
        fs_grpc_bind_addr: "127.0.0.1:0".to_owned(),
        tls_cert_path: None,
        tls_key_path: None,
        database_url: std::env::var("BREVITY_DATABASE_URL")
            .unwrap_or_else(|_| "postgres://brevity:brevity@127.0.0.1:5432/brevity_control".into()),
        pg_admin_url: std::env::var("BREVITY_PG_ADMIN_URL")
            .unwrap_or_else(|_| "postgres://brevity:brevity@127.0.0.1:5432/postgres".into()),
        s3_endpoint: std::env::var("BREVITY_S3_ENDPOINT")
            .unwrap_or_else(|_| "http://127.0.0.1:9000".into()),
        s3_bucket: std::env::var("BREVITY_S3_BUCKET").unwrap_or_else(|_| "brevity-local".into()),
        s3_access_key: std::env::var("BREVITY_S3_ACCESS_KEY").unwrap_or_else(|_| "brevity".into()),
        s3_secret_key: std::env::var("BREVITY_S3_SECRET_KEY")
            .unwrap_or_else(|_| "brevitysecret".into()),
        s3_region: "us-east-1".into(),
        fs_root: fs_root.clone(),
        git_root: fs_root.parent().unwrap().join("git"),
        git_bin: "git".into(),
        git_max_push_bytes: 134_217_728,
        recovery_dir,
        pgbackrest_stanza: "brevity".into(),
        pgbackrest_bin: "pgbackrest".into(),
        pg_bin_dir: None,
        root_key: TEST_ROOT_KEY.into(),
        master_key: MasterKey::from_hex(TEST_MASTER_HEX).unwrap(),
        cors_origins: vec!["http://localhost:6623".into()],
    };

    let state = AppState::init(cfg).await.unwrap();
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
async fn p_machines_ui_contracts_end_to_end() {
    let (http_url, grpc_url, state, base_dir) = spawn_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let tenant_slug = format!("uic-{suffix}");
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

    let empty_cat: Value = http
        .get(format!("{http_url}/v1/tenants/{tenant_slug}/catalog"))
        .bearer_auth(&jwt)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(empty_cat["tenant"]["slug"], tenant_slug);
    assert_eq!(empty_cat["apps"].as_array().unwrap().len(), 0);

    for (app_name, tbl_name, bucket_name, dir_name) in [
        ("crm", "deals", "attachments", "imports"),
        ("ops", "incidents", "logs", "runbooks"),
    ] {
        let toml_str = format!(
            "version = 1\n\
             [app]\n\
             name = \"{app_name}\"\n\
             description = \"{app_name} scope\"\n\
             [[buckets]]\n\
             name = \"{bucket_name}\"\n\
             public_read = false\n\
             [[dirs]]\n\
             path = \"{dir_name}\"\n\
             [[migrations]]\n\
             id = \"0001_init\"\n\
             up = \"CREATE TABLE {tbl_name} (id SERIAL PRIMARY KEY, title TEXT NOT NULL);\"\n"
        );
        let resolved = Manifest::parse_str(&toml_str)
            .unwrap()
            .into_resolved()
            .unwrap();
        let apply_resp = http
            .post(format!("{http_url}/v1/apps/apply?tenant={tenant_slug}"))
            .bearer_auth(&jwt)
            .json(&resolved)
            .send()
            .await
            .unwrap();
        assert_eq!(apply_resp.status(), StatusCode::OK);
    }

    let catalog: Value = http
        .get(format!("{http_url}/v1/tenants/{tenant_slug}/catalog"))
        .bearer_auth(&jwt)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let apps = catalog["apps"].as_array().unwrap();
    assert_eq!(apps.len(), 2);
    assert_eq!(apps[0]["app"]["slug"], "crm");
    assert_eq!(apps[0]["buckets"][0]["name"], "attachments");
    assert_eq!(apps[0]["dirs"][0]["rel_path"], "imports");
    assert_eq!(apps[0]["tables"][0]["name"], "deals");
    assert_eq!(apps[1]["app"]["slug"], "ops");
    assert_eq!(apps[1]["tables"][0]["name"], "incidents");

    let join_token = http
        .post(format!(
            "{http_url}/v1/tenants/{tenant_slug}/machine-tokens"
        ))
        .bearer_auth(&jwt)
        .json(&json!({ "name": "ui-test-join", "max_uses": 5 }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let (vnc_addr, rfb_seen) = spawn_mock_rfb().await;
    let work_root = base_dir.join("work");
    std::fs::create_dir_all(&work_root).unwrap();
    std::fs::write(work_root.join("hello.txt"), b"0123456789abcdef").unwrap();

    let cfg_path = base_dir.join("machine.toml");
    std::fs::write(
        &cfg_path,
        format!(
            "version = 1\n\n\
             [machine]\n\
             name = \"ui-box\"\n\
             api_url = \"{http_url}\"\n\
             grpc_url = \"{grpc_url}\"\n\
             preset = \"full\"\n\
             ephemeral = true\n\n\
             [[fs.roots]]\n\
             name = \"workspace\"\n\
             path = \"{}\"\n\
             read_only = false\n\n\
             [screen]\n\
             enabled = true\n\
             allow_control = true\n\
             backend = \"vnc\"\n\
             vnc_addr = \"{vnc_addr}\"\n",
            work_root.display()
        ),
    )
    .unwrap();

    let (ready_tx, ready_rx) = oneshot::channel();
    let daemon_task = tokio::spawn(run_daemon(cfg_path, Some(join_token), Some(ready_tx)));
    let slug_ready = tokio::time::timeout(Duration::from_secs(10), ready_rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(slug_ready, "ui-box");

    let pty_ticket_resp = http
        .post(format!(
            "{http_url}/v1/machines/ui-box/ws-ticket?tenant={tenant_slug}"
        ))
        .bearer_auth(&jwt)
        .json(&json!({ "kind": "pty" }))
        .send()
        .await
        .unwrap();
    assert_eq!(pty_ticket_resp.status(), StatusCode::CREATED);
    let pty_ticket = pty_ticket_resp.json::<Value>().await.unwrap()["ticket"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(pty_ticket.starts_with("brv_wst_"));

    let ws_base = http_url.replacen("http://", "ws://", 1);
    let wrong_machine = connect_async(format!(
        "{ws_base}/v1/machines/other-box/pty?ticket={pty_ticket}"
    ))
    .await;
    assert!(wrong_machine.is_err());

    let pty_ticket2 = http
        .post(format!(
            "{http_url}/v1/machines/ui-box/ws-ticket?tenant={tenant_slug}"
        ))
        .bearer_auth(&jwt)
        .json(&json!({ "kind": "pty" }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["ticket"]
        .as_str()
        .unwrap()
        .to_owned();

    let (mut pty_ws, _) = connect_async(format!(
        "{ws_base}/v1/machines/ui-box/pty?ticket={pty_ticket2}&cols=80&rows=24"
    ))
    .await
    .unwrap();
    pty_ws
        .send(Message::Binary(
            b"echo ticket-pty-ok\nexit\n".to_vec().into(),
        ))
        .await
        .unwrap();
    let mut output = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(500), pty_ws.next()).await {
            Ok(Some(Ok(Message::Binary(b)))) => {
                output.push_str(&String::from_utf8_lossy(&b));
                if output.contains("ticket-pty-ok") {
                    break;
                }
            }
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) => break,
            _ => {}
        }
    }
    assert!(output.contains("ticket-pty-ok"), "pty output was: {output}");
    let _ = pty_ws.close(None).await;

    let reuse = connect_async(format!(
        "{ws_base}/v1/machines/ui-box/pty?ticket={pty_ticket2}"
    ))
    .await;
    assert!(reuse.is_err());

    let no_auth = connect_async(format!("{ws_base}/v1/machines/ui-box/pty")).await;
    assert!(no_auth.is_err());

    let vnc_ticket = http
        .post(format!(
            "{http_url}/v1/machines/ui-box/ws-ticket?tenant={tenant_slug}"
        ))
        .bearer_auth(&jwt)
        .json(&json!({ "kind": "vnc", "view_only": true }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["ticket"]
        .as_str()
        .unwrap()
        .to_owned();

    let wrong_kind = connect_async(format!(
        "{ws_base}/v1/machines/ui-box/pty?ticket={vnc_ticket}"
    ))
    .await;
    assert!(wrong_kind.is_err());

    let vnc_ticket2 = http
        .post(format!(
            "{http_url}/v1/machines/ui-box/ws-ticket?tenant={tenant_slug}"
        ))
        .bearer_auth(&jwt)
        .json(&json!({ "kind": "vnc", "view_only": true }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["ticket"]
        .as_str()
        .unwrap()
        .to_owned();

    let (mut vnc_ws, _) = connect_async(format!(
        "{ws_base}/v1/machines/ui-box/screen/vnc?ticket={vnc_ticket2}&view_only=false"
    ))
    .await
    .unwrap();

    let mut rfb_buf = Vec::new();
    while rfb_buf.len() < 12 {
        if let Some(Ok(Message::Binary(b))) = vnc_ws.next().await {
            rfb_buf.extend_from_slice(&b);
        }
    }
    assert_eq!(&rfb_buf[..12], b"RFB 003.008\n");
    vnc_ws
        .send(Message::Binary(b"RFB 003.008\n".to_vec().into()))
        .await
        .unwrap();
    let mut sec_buf = rfb_buf[12..].to_vec();
    while sec_buf.len() < 2 {
        if let Some(Ok(Message::Binary(b))) = vnc_ws.next().await {
            sec_buf.extend_from_slice(&b);
        }
    }
    vnc_ws
        .send(Message::Binary(vec![1u8].into()))
        .await
        .unwrap();
    let mut res_buf = sec_buf[2..].to_vec();
    while res_buf.len() < 4 {
        if let Some(Ok(Message::Binary(b))) = vnc_ws.next().await {
            res_buf.extend_from_slice(&b);
        }
    }
    vnc_ws
        .send(Message::Binary(vec![1u8].into()))
        .await
        .unwrap();
    let mut init_buf = res_buf[4..].to_vec();
    while init_buf.len() < 28 {
        if let Some(Ok(Message::Binary(b))) = vnc_ws.next().await {
            init_buf.extend_from_slice(&b);
        }
    }
    let pointer_event = vec![5u8, 1, 0, 10, 0, 10];
    let fb_req = vec![3u8, 0, 0, 0, 0, 0, 0, 32, 0, 32];
    vnc_ws
        .send(Message::Binary(pointer_event.into()))
        .await
        .unwrap();
    vnc_ws.send(Message::Binary(fb_req.into())).await.unwrap();
    let mut reply_buf = init_buf[28..].to_vec();
    while reply_buf.len() < 4 {
        if let Some(Ok(Message::Binary(b))) = vnc_ws.next().await {
            reply_buf.extend_from_slice(&b);
        }
    }
    let _ = vnc_ws.close(None).await;
    let seen_msgs = rfb_seen.lock().unwrap().clone();
    assert!(seen_msgs.contains(&3), "fb req should reach mock rfb");
    assert!(
        !seen_msgs.contains(&5),
        "view_only ticket must drop pointer input"
    );

    let presign_resp = http
        .post(format!(
            "{http_url}/v1/machines/ui-box/fs/presign/workspace/hello.txt?tenant={tenant_slug}"
        ))
        .bearer_auth(&jwt)
        .json(&json!({ "method": "GET", "ttl_secs": 300 }))
        .send()
        .await
        .unwrap();
    assert_eq!(presign_resp.status(), StatusCode::OK);
    let presign_body: Value = presign_resp.json().await.unwrap();
    let signed_url = presign_body["url"].as_str().unwrap();

    let full_resp = http.get(signed_url).send().await.unwrap();
    assert_eq!(full_resp.status(), StatusCode::OK);
    assert_eq!(
        full_resp.bytes().await.unwrap().as_ref(),
        b"0123456789abcdef"
    );

    let range_resp = http
        .get(signed_url)
        .header("Range", "bytes=2-6")
        .send()
        .await
        .unwrap();
    assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        range_resp
            .headers()
            .get("content-range")
            .unwrap()
            .to_str()
            .unwrap(),
        "bytes 2-6/16"
    );
    assert_eq!(range_resp.bytes().await.unwrap().as_ref(), b"23456");

    let dl_resp = http
        .get(format!("{signed_url}&download=1"))
        .send()
        .await
        .unwrap();
    assert_eq!(dl_resp.status(), StatusCode::OK);
    assert!(dl_resp
        .headers()
        .get("content-disposition")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("hello.txt"));

    let bad_url = format!("{signed_url}deadbeef");
    let bad_resp = http.get(&bad_url).send().await.unwrap();
    assert_eq!(bad_resp.status(), StatusCode::UNAUTHORIZED);

    daemon_task.abort();

    let _ = sqlx::query("DELETE FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .execute(&state.control_pool)
        .await;
    let _ = std::fs::remove_dir_all(&base_dir);
}
