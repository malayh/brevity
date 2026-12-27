use std::path::PathBuf;
use std::time::Duration;

use axum::extract::ws::{Message as AxumWsMsg, WebSocketUpgrade};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::sync::oneshot;
use tokio_stream::wrappers::TcpListenerStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message as ClientWsMsg;
use uuid::Uuid;

use brevity_cli::machine::client_tunnel::{start_browser_proxy, start_local_tunnel, TunnelTarget};
use brevity_cli::machine::daemon::run_daemon;
use brevity_proto::machine::machine_service_server::MachineServiceServer;
use brevityd::control::crypto::MasterKey;
use brevityd::{build_router, AppState, Config, MachineGrpcService};

const TEST_MASTER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const TEST_ROOT_KEY: &str = "p-machines-net-root-key";

async fn spawn_server() -> (String, String, AppState, PathBuf) {
    let run_id = Uuid::new_v4().simple().to_string();
    let base_dir = std::env::temp_dir().join(format!("brevity_p_mnet_{run_id}"));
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
async fn p_machines_net_tunnel_and_cdp_proxy_end_to_end() {
    let (http_url, grpc_url, state, base_dir) = spawn_server().await;
    let http = Client::new();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let tenant_slug = format!("mnet-{suffix}");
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
        .json(&json!({ "name": "net-pool", "max_uses": 5 }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let tok_a = mint_token(&http, &http_url, &jwt, &tenant_slug, "net-a").await;
    let tok_b = mint_token(&http, &http_url, &jwt, &tenant_slug, "net-b").await;

    let echo_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let echo_port = echo_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = echo_listener.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });

    let unix_srv_path = base_dir.join("remote_svc.sock");
    let unix_listener = UnixListener::bind(&unix_srv_path).unwrap();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = unix_listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 64];
                if let Ok(n) = s.read(&mut buf).await {
                    let _ = s.write_all(&buf[..n]).await;
                }
            });
        }
    });

    let cdp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cdp_port = cdp_listener.local_addr().unwrap().port();
    let cdp_app = Router::new()
        .route(
            "/json/version",
            get(move |headers: axum::http::HeaderMap| async move {
                let host = headers
                    .get("host")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                assert_eq!(host, format!("127.0.0.1:{cdp_port}"));
                Json(json!({
                    "Browser": "MockChrome/130.0",
                    "webSocketDebuggerUrl": format!("ws://127.0.0.1:{cdp_port}/devtools/browser/test-id")
                }))
            }),
        )
        .route(
            "/devtools/browser/test-id",
            get(|ws: WebSocketUpgrade| async move {
                ws.on_upgrade(|mut socket| async move {
                    if let Some(Ok(AxumWsMsg::Text(req))) = socket.recv().await {
                        let parsed: Value = serde_json::from_str(&req).unwrap_or(json!({}));
                        let reply = json!({
                            "id": parsed["id"],
                            "result": { "product": "MockChrome/130.0" }
                        });
                        let _ = socket.send(AxumWsMsg::Text(reply.to_string().into())).await;
                    }
                })
            }),
        );
    tokio::spawn(async move {
        axum::serve(cdp_listener, cdp_app).await.unwrap();
    });

    let cfg_path = base_dir.join("machine.toml");
    std::fs::write(
        &cfg_path,
        format!(
            "version = 1\n[machine]\nname = \"net-box\"\napi_url = \"{http_url}\"\ngrpc_url = \"{grpc_url}\"\nephemeral = true\n[net]\nenabled = true\nallow_arbitrary_loopback = false\nallowed_ports = [{echo_port}]\n[[net.services]]\nname = \"echo\"\ntarget = \"127.0.0.1:{echo_port}\"\nprotocol = \"tcp\"\n[[net.services]]\nname = \"socksvc\"\ntarget = \"unix://{}\"\nprotocol = \"unix\"\n[browser]\nenabled = true\nmode = \"attach\"\ncdp_port = {cdp_port}\n",
            unix_srv_path.display()
        ),
    )
    .unwrap();

    let (ready_tx, ready_rx) = oneshot::channel();
    let c_clone = cfg_path.clone();
    let j_clone = join_token.clone();
    let daemon_task =
        tokio::spawn(async move { run_daemon(c_clone, Some(j_clone), Some(ready_tx)).await });
    let slug = tokio::time::timeout(Duration::from_secs(5), ready_rx)
        .await
        .unwrap()
        .unwrap();

    let ws_base = http_url.replacen("http://", "ws://", 1);
    let mut bad_ip_req = format!("{ws_base}/v1/machines/{slug}/tunnel?target=8.8.8.8:80")
        .into_client_request()
        .unwrap();
    bad_ip_req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {tok_a}")).unwrap(),
    );
    let bad_ip_err = tokio_tungstenite::connect_async(bad_ip_req)
        .await
        .unwrap_err();
    assert!(bad_ip_err.to_string().contains("403"), "{bad_ip_err}");

    let mut bad_port_req = format!("{ws_base}/v1/machines/{slug}/tunnel?target=127.0.0.1:65432")
        .into_client_request()
        .unwrap();
    bad_port_req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {tok_a}")).unwrap(),
    );
    let bad_port_err = tokio_tungstenite::connect_async(bad_port_req)
        .await
        .unwrap_err();
    assert!(bad_port_err.to_string().contains("403"), "{bad_port_err}");

    let tcp_tun = start_local_tunnel(
        &http_url,
        &tok_a,
        &slug,
        None,
        0,
        TunnelTarget::Service("echo".to_owned()),
        "127.0.0.1:0",
    )
    .await
    .unwrap();

    let payload = vec![0x5Au8; 4 * 1024 * 1024 + 12345];
    let addr_1 = tcp_tun.local_addr.clone();
    let addr_2 = tcp_tun.local_addr.clone();
    let p1 = payload.clone();
    let t1 = tokio::spawn(async move {
        let mut s = TcpStream::connect(&addr_1).await.unwrap();
        let (mut r, mut w) = s.split();
        let write_fut = async {
            w.write_all(&p1).await.unwrap();
        };
        let mut received = vec![0u8; p1.len()];
        let read_fut = async {
            r.read_exact(&mut received).await.unwrap();
        };
        tokio::join!(write_fut, read_fut);
        assert_eq!(received, p1);
    });
    let t2 = tokio::spawn(async move {
        let mut s = TcpStream::connect(&addr_2).await.unwrap();
        s.write_all(b"concurrent-ping").await.unwrap();
        let mut out = vec![0u8; b"concurrent-ping".len()];
        s.read_exact(&mut out).await.unwrap();
        assert_eq!(out, b"concurrent-ping");
    });
    t1.await.unwrap();
    t2.await.unwrap();
    tcp_tun.abort();

    let local_unix = base_dir.join("local_proxy.sock");
    let unix_tun = start_local_tunnel(
        &http_url,
        &tok_a,
        &slug,
        None,
        0,
        TunnelTarget::Service("socksvc".to_owned()),
        &format!("unix://{}", local_unix.display()),
    )
    .await
    .unwrap();
    let mut us = UnixStream::connect(&local_unix).await.unwrap();
    us.write_all(b"hello-unix-tunnel").await.unwrap();
    let mut ubuf = [0u8; 32];
    let un = us.read(&mut ubuf).await.unwrap();
    assert_eq!(&ubuf[..un], b"hello-unix-tunnel");
    unix_tun.abort();

    let browser_proxy = start_browser_proxy(&http_url, &tok_a, &slug, None, 0, 0, None, None)
        .await
        .unwrap();
    assert_ne!(browser_proxy.local_port, browser_proxy.remote_port);
    assert_eq!(browser_proxy.browser, "MockChrome/130.0");
    let rewritten_ws = browser_proxy.ws_url.clone().unwrap();
    assert!(
        rewritten_ws.starts_with(&format!("ws://127.0.0.1:{}/", browser_proxy.local_port)),
        "expected rewritten ws url, got {rewritten_ws}"
    );

    let (mut cdp_ws, _) = tokio_tungstenite::connect_async(&rewritten_ws)
        .await
        .unwrap();
    cdp_ws
        .send(ClientWsMsg::Text(
            json!({ "id": 1, "method": "Browser.getVersion" })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let cdp_reply_msg = cdp_ws.next().await.unwrap().unwrap();
    let cdp_reply: Value = serde_json::from_str(cdp_reply_msg.to_text().unwrap()).unwrap();
    assert_eq!(cdp_reply["id"], 1);
    assert_eq!(cdp_reply["result"]["product"], "MockChrome/130.0");
    browser_proxy.task.abort();

    let lease_resp = http
        .post(format!("{http_url}/v1/machines/{slug}/leases"))
        .bearer_auth(&tok_a)
        .json(&json!({ "surface": "browser", "ttl_secs": 120 }))
        .send()
        .await
        .unwrap();
    assert_eq!(lease_resp.status(), StatusCode::CREATED);

    let b_ensure = http
        .post(format!("{http_url}/v1/machines/{slug}/browser/ensure"))
        .bearer_auth(&tok_b)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(b_ensure.status(), StatusCode::CONFLICT);
    assert_eq!(
        b_ensure.json::<Value>().await.unwrap()["code"],
        "machine_leased"
    );

    let mut b_cdp_req = format!("{ws_base}/v1/machines/{slug}/tunnel?service=cdp")
        .into_client_request()
        .unwrap();
    b_cdp_req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {tok_b}")).unwrap(),
    );
    let b_cdp_err = tokio_tungstenite::connect_async(b_cdp_req)
        .await
        .unwrap_err();
    assert!(b_cdp_err.to_string().contains("409"), "{b_cdp_err}");

    let b_echo_tun = start_local_tunnel(
        &http_url,
        &tok_b,
        &slug,
        None,
        0,
        TunnelTarget::Service("echo".to_owned()),
        "127.0.0.1:0",
    )
    .await
    .unwrap();
    let mut b_s = TcpStream::connect(&b_echo_tun.local_addr).await.unwrap();
    b_s.write_all(b"non-browser-ok").await.unwrap();
    let mut b_out = vec![0u8; b"non-browser-ok".len()];
    b_s.read_exact(&mut b_out).await.unwrap();
    assert_eq!(b_out, b"non-browser-ok");
    b_echo_tun.abort();

    daemon_task.abort();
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
            "capabilities": ["machine:tunnel", "machine:lease"],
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
