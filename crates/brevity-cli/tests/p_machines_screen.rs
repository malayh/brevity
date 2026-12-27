use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use des::cipher::generic_array::GenericArray;
use des::cipher::{BlockEncrypt, KeyInit};
use des::Des;
use image::GenericImageView;
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio_stream::wrappers::TcpListenerStream;
use uuid::Uuid;

use brevity_cli::machine::client_screen::start_vnc_proxy;
use brevity_cli::machine::daemon::run_daemon;
use brevity_proto::machine::machine_service_server::MachineServiceServer;
use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, AppState, Config, MachineGrpcService};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "p-machines-screen-root-key";

#[derive(Debug, Clone, PartialEq, Eq)]
enum RecordedRfbEvent {
    Pointer { mask: u8, x: u16, y: u16 },
    Key { down: bool, keysym: u32 },
    FbReq,
}

async fn spawn_mock_rfb(
    width: u16,
    height: u16,
    password: Option<String>,
) -> (String, Arc<Mutex<Vec<RecordedRfbEvent>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let events: Arc<Mutex<Vec<RecordedRfbEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let events_bg = events.clone();

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let ev_log = events_bg.clone();
            let pw = password.clone();
            tokio::spawn(async move {
                let _ =
                    serve_mock_rfb_conn(&mut stream, width, height, pw.as_deref(), &ev_log).await;
            });
        }
    });

    (addr, events)
}

async fn serve_mock_rfb_conn(
    stream: &mut TcpStream,
    width: u16,
    height: u16,
    password: Option<&str>,
    events: &Arc<Mutex<Vec<RecordedRfbEvent>>>,
) -> std::io::Result<()> {
    stream.write_all(b"RFB 003.008\n").await?;
    let mut cver = [0u8; 12];
    stream.read_exact(&mut cver).await?;

    if let Some(pw) = password {
        stream.write_all(&[1u8, 2u8]).await?;
        let mut chosen = [0u8; 1];
        stream.read_exact(&mut chosen).await?;
        if chosen[0] != 2 {
            stream.write_all(&1u32.to_be_bytes()).await?;
            return Ok(());
        }
        let challenge = *b"0123456789abcdef";
        stream.write_all(&challenge).await?;
        let mut response = [0u8; 16];
        stream.read_exact(&mut response).await?;
        let expected = mock_encrypt_challenge(&challenge, pw);
        if response != expected {
            stream.write_all(&1u32.to_be_bytes()).await?;
            return Ok(());
        }
        stream.write_all(&0u32.to_be_bytes()).await?;
    } else {
        stream.write_all(&[1u8, 1u8]).await?;
        let mut chosen = [0u8; 1];
        stream.read_exact(&mut chosen).await?;
        stream.write_all(&0u32.to_be_bytes()).await?;
    }

    let mut client_init = [0u8; 1];
    stream.read_exact(&mut client_init).await?;

    let desktop_name = b"mock-vnc";
    let mut server_init = vec![0u8; 24 + desktop_name.len()];
    server_init[0..2].copy_from_slice(&width.to_be_bytes());
    server_init[2..4].copy_from_slice(&height.to_be_bytes());
    server_init[4] = 32;
    server_init[5] = 24;
    server_init[6] = 0;
    server_init[7] = 1;
    server_init[8..10].copy_from_slice(&255u16.to_be_bytes());
    server_init[10..12].copy_from_slice(&255u16.to_be_bytes());
    server_init[12..14].copy_from_slice(&255u16.to_be_bytes());
    server_init[14] = 0;
    server_init[15] = 8;
    server_init[16] = 16;
    server_init[20..24].copy_from_slice(&(desktop_name.len() as u32).to_be_bytes());
    server_init[24..].copy_from_slice(desktop_name);
    stream.write_all(&server_init).await?;

    loop {
        let mut mtype = [0u8; 1];
        if stream.read_exact(&mut mtype).await.is_err() {
            break;
        }
        match mtype[0] {
            0 => {
                let mut rest = [0u8; 19];
                stream.read_exact(&mut rest).await?;
            }
            2 => {
                let mut hdr = [0u8; 3];
                stream.read_exact(&mut hdr).await?;
                let count = u16::from_be_bytes([hdr[1], hdr[2]]) as usize;
                let mut encs = vec![0u8; count * 4];
                stream.read_exact(&mut encs).await?;
            }
            3 => {
                let mut rest = [0u8; 9];
                stream.read_exact(&mut rest).await?;
                events.lock().unwrap().push(RecordedRfbEvent::FbReq);

                let mut update = Vec::with_capacity(16 + (width as usize) * (height as usize) * 4);
                update.extend_from_slice(&[0u8, 0, 0, 1]);
                update.extend_from_slice(&0u16.to_be_bytes());
                update.extend_from_slice(&0u16.to_be_bytes());
                update.extend_from_slice(&width.to_be_bytes());
                update.extend_from_slice(&height.to_be_bytes());
                update.extend_from_slice(&0i32.to_be_bytes());
                for y in 0..height {
                    for x in 0..width {
                        update.push((x % 256) as u8);
                        update.push((y % 256) as u8);
                        update.push(128);
                        update.push(0);
                    }
                }
                stream.write_all(&update).await?;
            }
            4 => {
                let mut rest = [0u8; 7];
                stream.read_exact(&mut rest).await?;
                let down = rest[0] != 0;
                let keysym = u32::from_be_bytes([rest[3], rest[4], rest[5], rest[6]]);
                events
                    .lock()
                    .unwrap()
                    .push(RecordedRfbEvent::Key { down, keysym });
            }
            5 => {
                let mut rest = [0u8; 5];
                stream.read_exact(&mut rest).await?;
                let mask = rest[0];
                let x = u16::from_be_bytes([rest[1], rest[2]]);
                let y = u16::from_be_bytes([rest[3], rest[4]]);
                events
                    .lock()
                    .unwrap()
                    .push(RecordedRfbEvent::Pointer { mask, x, y });
            }
            6 => {
                let mut hdr = [0u8; 7];
                stream.read_exact(&mut hdr).await?;
                let len = u32::from_be_bytes([hdr[3], hdr[4], hdr[5], hdr[6]]) as usize;
                let mut skip = vec![0u8; len];
                stream.read_exact(&mut skip).await?;
            }
            _ => break,
        }
    }
    Ok(())
}

fn mock_encrypt_challenge(challenge: &[u8; 16], password: &str) -> [u8; 16] {
    let mut key = [0u8; 8];
    for (i, b) in password.as_bytes().iter().take(8).enumerate() {
        key[i] = b.reverse_bits();
    }
    let cipher = Des::new(GenericArray::from_slice(&key));
    let mut out = *challenge;
    cipher.encrypt_block(GenericArray::from_mut_slice(&mut out[0..8]));
    cipher.encrypt_block(GenericArray::from_mut_slice(&mut out[8..16]));
    out
}

async fn spawn_server() -> (String, String, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_p_mscr_{run_id}"));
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
async fn p_machines_screen_vnc_and_clipboard_end_to_end() {
    let (http_url, grpc_url, state, base_dir) = spawn_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let tenant_slug = format!("mscr-{suffix}");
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
        .json(&json!({
            "name": "screen-join",
            "max_uses": 5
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

    let token_a = http
        .post(format!("{http_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(&jwt)
        .json(&json!({
            "agent_id": "agent-a",
            "app_scopes": { "mode": "all" },
            "machine_scopes": { "mode": "all" },
            "capabilities": [
                "machine:read",
                "machine:lease",
                "machine:screen:read",
                "machine:screen:control",
                "machine:clipboard"
            ]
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
            "agent_id": "agent-b",
            "app_scopes": { "mode": "all" },
            "machine_scopes": { "mode": "all" },
            "capabilities": [
                "machine:read",
                "machine:screen:read",
                "machine:screen:control",
                "machine:clipboard"
            ]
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

    let token_ro = http
        .post(format!("{http_url}/v1/tenants/{tenant_slug}/tokens"))
        .bearer_auth(&jwt)
        .json(&json!({
            "agent_id": "agent-ro",
            "app_scopes": { "mode": "all" },
            "machine_scopes": { "mode": "all" },
            "capabilities": [
                "machine:read",
                "machine:screen:read"
            ]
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

    let (vnc_rw_addr, vnc_rw_events) = spawn_mock_rfb(640, 480, None).await;
    let pw_env_name = format!("BREVITY_TEST_VNC_PW_{suffix}");
    std::env::set_var(&pw_env_name, "s3cr3t!");
    let (vnc_auth_addr, _) = spawn_mock_rfb(320, 240, Some("s3cr3t!".to_owned())).await;

    let cfg_rw_path = base_dir.join("rw").join("machine.toml");
    std::fs::create_dir_all(cfg_rw_path.parent().unwrap()).unwrap();
    std::fs::write(
        &cfg_rw_path,
        format!(
            r#"
version = 1

[machine]
name = "screen-rw"
api_url = "{http_url}"
grpc_url = "{grpc_url}"
ephemeral = true

[screen]
enabled = true
backend = "vnc"
vnc_addr = "{vnc_rw_addr}"
allow_control = true

[clipboard]
enabled = true
allow_write = true
"#
        ),
    )
    .unwrap();

    let cfg_ro_path = base_dir.join("ro").join("machine.toml");
    std::fs::create_dir_all(cfg_ro_path.parent().unwrap()).unwrap();
    std::fs::write(
        &cfg_ro_path,
        format!(
            r#"
version = 1

[machine]
name = "screen-ro"
api_url = "{http_url}"
grpc_url = "{grpc_url}"
ephemeral = true

[screen]
enabled = true
backend = "vnc"
vnc_addr = "{vnc_auth_addr}"
vnc_password_env = "{pw_env_name}"
allow_control = false

[clipboard]
enabled = true
allow_write = false
"#
        ),
    )
    .unwrap();

    let (ready_rw_tx, ready_rw_rx) = oneshot::channel();
    let d_rw = tokio::spawn(run_daemon(
        cfg_rw_path,
        Some(join_token.clone()),
        Some(ready_rw_tx),
    ));
    let (ready_ro_tx, ready_ro_rx) = oneshot::channel();
    let d_ro = tokio::spawn(run_daemon(cfg_ro_path, Some(join_token), Some(ready_ro_tx)));

    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), ready_rw_rx)
            .await
            .unwrap()
            .unwrap(),
        "screen-rw"
    );
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), ready_ro_rx)
            .await
            .unwrap()
            .unwrap(),
        "screen-ro"
    );

    let info_resp = http
        .get(format!("{http_url}/v1/machines/screen-rw/screen/info"))
        .bearer_auth(&token_a)
        .send()
        .await
        .unwrap();
    assert_eq!(info_resp.status(), StatusCode::OK);
    let info_json: Value = info_resp.json().await.unwrap();
    assert_eq!(info_json["width"], 640);
    assert_eq!(info_json["height"], 480);
    assert_eq!(info_json["backend"], "vnc");
    assert_eq!(info_json["control_enabled"], true);

    let shot_png = http
        .get(format!(
            "{http_url}/v1/machines/screen-rw/screen/screenshot?format=png&max_width=320"
        ))
        .bearer_auth(&token_a)
        .send()
        .await
        .unwrap();
    assert_eq!(shot_png.status(), StatusCode::OK);
    assert_eq!(shot_png.headers().get("content-type").unwrap(), "image/png");
    assert_eq!(shot_png.headers().get("x-screen-width").unwrap(), "640");
    assert_eq!(shot_png.headers().get("x-screen-height").unwrap(), "480");
    assert_eq!(shot_png.headers().get("x-image-width").unwrap(), "320");
    assert_eq!(shot_png.headers().get("x-image-height").unwrap(), "240");
    let png_bytes = shot_png.bytes().await.unwrap();
    let decoded_png = image::load_from_memory(&png_bytes).expect("valid png");
    assert_eq!(decoded_png.dimensions(), (320, 240));

    let shot_jpg = http
        .get(format!(
            "{http_url}/v1/machines/screen-rw/screen/screenshot?format=jpeg&quality=75"
        ))
        .bearer_auth(&token_a)
        .send()
        .await
        .unwrap();
    assert_eq!(shot_jpg.status(), StatusCode::OK);
    assert_eq!(
        shot_jpg.headers().get("content-type").unwrap(),
        "image/jpeg"
    );
    let jpg_bytes = shot_jpg.bytes().await.unwrap();
    let decoded_jpg = image::load_from_memory(&jpg_bytes).expect("valid jpeg");
    assert_eq!(decoded_jpg.dimensions(), (640, 480));

    vnc_rw_events.lock().unwrap().clear();
    let click_resp = http
        .post(format!("{http_url}/v1/machines/screen-rw/screen/input"))
        .bearer_auth(&token_a)
        .json(&json!({ "action": "click", "x": 120, "y": 240, "button": "left" }))
        .send()
        .await
        .unwrap();
    assert_eq!(click_resp.status(), StatusCode::OK);

    let key_resp = http
        .post(format!("{http_url}/v1/machines/screen-rw/screen/input"))
        .bearer_auth(&token_a)
        .json(&json!({ "action": "key", "keys": ["ctrl", "c"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(key_resp.status(), StatusCode::OK);

    tokio::time::sleep(Duration::from_millis(80)).await;
    {
        let recorded = vnc_rw_events.lock().unwrap();
        assert_eq!(
            *recorded,
            vec![
                RecordedRfbEvent::Pointer {
                    mask: 1,
                    x: 120,
                    y: 240,
                },
                RecordedRfbEvent::Pointer {
                    mask: 0,
                    x: 120,
                    y: 240,
                },
                RecordedRfbEvent::Key {
                    down: true,
                    keysym: 0xffe3,
                },
                RecordedRfbEvent::Key {
                    down: true,
                    keysym: 0x0063,
                },
                RecordedRfbEvent::Key {
                    down: false,
                    keysym: 0x0063,
                },
                RecordedRfbEvent::Key {
                    down: false,
                    keysym: 0xffe3,
                },
            ]
        );
    }

    let lease_resp = http
        .post(format!("{http_url}/v1/machines/screen-rw/leases"))
        .bearer_auth(&token_a)
        .json(&json!({ "surface": "screen", "ttl_secs": 120, "reason": "gui test" }))
        .send()
        .await
        .unwrap();
    assert_eq!(lease_resp.status(), StatusCode::CREATED);

    let leased_input = http
        .post(format!("{http_url}/v1/machines/screen-rw/screen/input"))
        .bearer_auth(&token_b)
        .json(&json!({ "action": "click", "x": 10, "y": 10 }))
        .send()
        .await
        .unwrap();
    assert_eq!(leased_input.status(), StatusCode::CONFLICT);
    let leased_body: Value = leased_input.json().await.unwrap();
    assert_eq!(leased_body["code"], "machine_leased");

    let leased_shot = http
        .get(format!(
            "{http_url}/v1/machines/screen-rw/screen/screenshot"
        ))
        .bearer_auth(&token_b)
        .send()
        .await
        .unwrap();
    assert_eq!(leased_shot.status(), StatusCode::OK);

    let rel_resp = http
        .delete(format!("{http_url}/v1/machines/screen-rw/leases/screen"))
        .bearer_auth(&token_a)
        .send()
        .await
        .unwrap();
    assert_eq!(rel_resp.status(), StatusCode::NO_CONTENT);

    vnc_rw_events.lock().unwrap().clear();
    let vnc_proxy = start_vnc_proxy(
        &http_url,
        &token_ro,
        "screen-rw",
        None,
        0,
        false,
        "127.0.0.1:0",
    )
    .await
    .unwrap();
    let mut vnc_sock = TcpStream::connect(&vnc_proxy.local_addr).await.unwrap();
    let mut banner = [0u8; 12];
    vnc_sock.read_exact(&mut banner).await.unwrap();
    assert_eq!(&banner, b"RFB 003.008\n");
    vnc_sock.write_all(b"RFB 003.008\n").await.unwrap();

    let mut sec = [0u8; 2];
    vnc_sock.read_exact(&mut sec).await.unwrap();
    assert_eq!(sec, [1, 1]);
    vnc_sock.write_all(&[1u8]).await.unwrap();
    let mut sec_res = [0u8; 4];
    vnc_sock.read_exact(&mut sec_res).await.unwrap();
    assert_eq!(sec_res, [0, 0, 0, 0]);
    vnc_sock.write_all(&[1u8]).await.unwrap();

    let mut s_init = [0u8; 24];
    vnc_sock.read_exact(&mut s_init).await.unwrap();
    let name_len = u32::from_be_bytes([s_init[20], s_init[21], s_init[22], s_init[23]]) as usize;
    let mut name_buf = vec![0u8; name_len];
    vnc_sock.read_exact(&mut name_buf).await.unwrap();
    assert_eq!(name_buf, b"mock-vnc");

    let mut fb_req = [0u8; 10];
    fb_req[0] = 3;
    fb_req[6..8].copy_from_slice(&640u16.to_be_bytes());
    fb_req[8..10].copy_from_slice(&480u16.to_be_bytes());
    let pointer_msg = [5u8, 1, 0, 50, 0, 60];
    let key_msg = [4u8, 1, 0, 0, 0, 0, 0, b'a'];

    vnc_sock.write_all(&pointer_msg).await.unwrap();
    vnc_sock.write_all(&key_msg).await.unwrap();
    vnc_sock.write_all(&fb_req).await.unwrap();

    let mut update_hdr = [0u8; 16];
    vnc_sock.read_exact(&mut update_hdr).await.unwrap();
    assert_eq!(update_hdr[0], 0);
    let mut pixel_sink = vec![0u8; 640 * 480 * 4];
    vnc_sock.read_exact(&mut pixel_sink).await.unwrap();
    drop(vnc_sock);
    vnc_proxy.task.abort();

    {
        let recorded = vnc_rw_events.lock().unwrap();
        assert_eq!(*recorded, vec![RecordedRfbEvent::FbReq]);
    }

    let ro_shot = http
        .get(format!(
            "{http_url}/v1/machines/screen-ro/screen/screenshot"
        ))
        .bearer_auth(&token_a)
        .send()
        .await
        .unwrap();
    assert_eq!(ro_shot.status(), StatusCode::OK);
    assert_eq!(ro_shot.headers().get("x-screen-width").unwrap(), "320");
    assert_eq!(ro_shot.headers().get("x-screen-height").unwrap(), "240");

    let ro_input = http
        .post(format!("{http_url}/v1/machines/screen-ro/screen/input"))
        .bearer_auth(&token_a)
        .json(&json!({ "action": "click", "x": 10, "y": 10 }))
        .send()
        .await
        .unwrap();
    assert_eq!(ro_input.status(), StatusCode::FORBIDDEN);

    let ro_clip = http
        .put(format!("{http_url}/v1/machines/screen-ro/clipboard"))
        .bearer_auth(&token_a)
        .json(&json!({ "text": "blocked write" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ro_clip.status(), StatusCode::FORBIDDEN);

    d_rw.abort();
    d_ro.abort();
    std::env::remove_var(&pw_env_name);
    let _ = sqlx::query("DELETE FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .execute(&state.control_pool)
        .await;
    let _ = std::fs::remove_dir_all(&base_dir);
}
