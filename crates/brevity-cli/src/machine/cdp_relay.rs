use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::Result;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{OriginalUri, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use percent_encoding::percent_decode_str;
use serde_json::{json, Value};
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio::sync::mpsc;

use crate::machine::browser_bridge::BrowserBridge;

const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const ACTION_RPC_TIMEOUT: Duration = Duration::from_secs(90);
static CLIENT_SEQ: AtomicU64 = AtomicU64::new(1);

fn rpc_timeout_for(method: &str) -> Duration {
    if method.starts_with("Brevity.") {
        ACTION_RPC_TIMEOUT
    } else {
        RPC_TIMEOUT
    }
}

#[derive(Clone)]
struct RelayState {
    bridge: BrowserBridge,
    browser_id: String,
}

#[cfg(unix)]
pub fn start_cdp_relay(
    bridge: BrowserBridge,
    browser_id: String,
    sock_path: PathBuf,
) -> Result<tokio::task::AbortHandle> {
    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent)?;
    }
    if sock_path.exists() {
        let _ = fs::remove_file(&sock_path);
    }
    let listener = UnixListener::bind(&sock_path)?;
    let router = build_cdp_router(bridge, browser_id);
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Ok(task.abort_handle())
}

pub fn build_cdp_router(bridge: BrowserBridge, browser_id: String) -> Router {
    let state = RelayState { bridge, browser_id };
    Router::new()
        .route("/json/version", get(json_version))
        .route("/json", get(json_list))
        .route("/json/list", get(json_list))
        .route("/json/protocol", get(json_protocol))
        .route("/json/new", get(json_new).put(json_new))
        .route("/json/close/{target_id}", get(json_close))
        .route("/json/activate/{target_id}", get(json_activate))
        .route("/devtools/browser/{id}", get(ws_browser))
        .route("/devtools/page/{target_id}", get(ws_page))
        .with_state(state)
}

fn extract_host(headers: &HeaderMap) -> String {
    headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("127.0.0.1:9222")
        .to_owned()
}

fn next_client_id() -> String {
    format!("c{}", CLIENT_SEQ.fetch_add(1, Ordering::Relaxed))
}

async fn json_version(State(state): State<RelayState>, headers: HeaderMap) -> Response {
    let Some(snap) = state.bridge.get(&state.browser_id) else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "browser extension disconnected" })),
        )
            .into_response();
    };
    let host = extract_host(&headers);
    Json(json!({
        "Browser": snap.chromium_product,
        "Protocol-Version": "1.3",
        "User-Agent": snap.user_agent,
        "V8-Version": "0",
        "WebKit-Version": "537.36",
        "webSocketDebuggerUrl": format!("ws://{host}/devtools/browser/{}", state.browser_id),
    }))
    .into_response()
}

async fn json_list(State(state): State<RelayState>, headers: HeaderMap) -> Response {
    let host = extract_host(&headers);
    let cid = next_client_id();
    match state
        .bridge
        .call_rpc(
            &state.browser_id,
            &cid,
            "Target.getTargets",
            json!({}),
            None,
            RPC_TIMEOUT,
        )
        .await
    {
        Ok(res) => {
            let items: Vec<Value> = res
                .get("targetInfos")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|t| {
                            let id = t.get("targetId").and_then(|v| v.as_str()).unwrap_or("");
                            let title = t.get("title").and_then(|v| v.as_str()).unwrap_or("");
                            let url = t.get("url").and_then(|v| v.as_str()).unwrap_or("");
                            json!({
                                "description": "",
                                "devtoolsFrontendUrl": "",
                                "id": id,
                                "title": title,
                                "type": "page",
                                "url": url,
                                "webSocketDebuggerUrl": format!("ws://{host}/devtools/page/{id}"),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Json(Value::Array(items)).into_response()
        }
        Err(err) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": err.message })),
        )
            .into_response(),
    }
}

async fn json_protocol() -> Json<Value> {
    Json(json!({
        "version": { "major": "1", "minor": "3" },
        "domains": [],
    }))
}

async fn json_new(
    State(state): State<RelayState>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> Response {
    let host = extract_host(&headers);
    let raw_url = uri
        .query()
        .map(|q| percent_decode_str(q).decode_utf8_lossy().into_owned())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "about:blank".to_owned());
    let cid = next_client_id();
    match state
        .bridge
        .call_rpc(
            &state.browser_id,
            &cid,
            "Target.createTarget",
            json!({ "url": raw_url }),
            None,
            RPC_TIMEOUT,
        )
        .await
    {
        Ok(res) => {
            let id = res
                .get("targetId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            Json(json!({
                "description": "",
                "id": id,
                "title": "",
                "type": "page",
                "url": raw_url,
                "webSocketDebuggerUrl": format!("ws://{host}/devtools/page/{id}"),
            }))
            .into_response()
        }
        Err(err) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": err.message })),
        )
            .into_response(),
    }
}

async fn json_close(State(state): State<RelayState>, Path(target_id): Path<String>) -> Response {
    let cid = next_client_id();
    match state
        .bridge
        .call_rpc(
            &state.browser_id,
            &cid,
            "Target.closeTarget",
            json!({ "targetId": target_id }),
            None,
            RPC_TIMEOUT,
        )
        .await
    {
        Ok(_) => (StatusCode::OK, "Target is closing").into_response(),
        Err(err) => (StatusCode::SERVICE_UNAVAILABLE, err.message).into_response(),
    }
}

async fn json_activate(State(state): State<RelayState>, Path(target_id): Path<String>) -> Response {
    let cid = next_client_id();
    match state
        .bridge
        .call_rpc(
            &state.browser_id,
            &cid,
            "Target.activateTarget",
            json!({ "targetId": target_id }),
            None,
            RPC_TIMEOUT,
        )
        .await
    {
        Ok(_) => (StatusCode::OK, "Target activated").into_response(),
        Err(err) => (StatusCode::SERVICE_UNAVAILABLE, err.message).into_response(),
    }
}

async fn ws_browser(State(state): State<RelayState>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| handle_browser_ws(socket, state.bridge, state.browser_id))
}

async fn ws_page(
    State(state): State<RelayState>,
    Path(target_id): Path<String>,
    ws: WebSocketUpgrade,
) -> Response {
    ws.on_upgrade(move |socket| handle_page_ws(socket, state.bridge, state.browser_id, target_id))
}

async fn handle_browser_ws(socket: WebSocket, bridge: BrowserBridge, browser_id: String) {
    let client_id = next_client_id();
    let Some(mut events_rx) = bridge.subscribe_events(&browser_id) else {
        return;
    };
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (out_tx, mut out_rx) = mpsc::channel::<String>(512);

    let writer = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            if ws_tx.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
        let _ = ws_tx.send(Message::Close(None)).await;
    });

    let ev_out = out_tx.clone();
    let ev_cid = client_id.clone();
    let events_task = tokio::spawn(async move {
        loop {
            match events_rx.recv().await {
                Ok(ev) => {
                    if let Some(ref target_cid) = ev.client_id {
                        if target_cid != &ev_cid {
                            continue;
                        }
                    }
                    let mut msg = json!({
                        "method": ev.method,
                        "params": ev.params,
                    });
                    if let Some(sid) = ev.session_id {
                        msg["sessionId"] = Value::String(sid);
                    }
                    if ev_out.send(msg.to_string()).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    });

    while let Some(Ok(frame)) = ws_rx.next().await {
        match frame {
            Message::Text(txt) => {
                let Ok(req) = serde_json::from_str::<Value>(&txt) else {
                    continue;
                };
                let id = req.get("id").cloned();
                let Some(method) = req
                    .get("method")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned)
                else {
                    continue;
                };
                let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
                let session_id = req
                    .get("sessionId")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned);

                let b = bridge.clone();
                let bid = browser_id.clone();
                let cid = client_id.clone();
                let resp_tx = out_tx.clone();
                tokio::spawn(async move {
                    let timeout = rpc_timeout_for(&method);
                    let res = b
                        .call_rpc(&bid, &cid, &method, params, session_id.clone(), timeout)
                        .await;
                    if let Some(id_val) = id {
                        let mut reply = match res {
                            Ok(result) => json!({ "id": id_val, "result": result }),
                            Err(err) => json!({
                                "id": id_val,
                                "error": { "code": err.code, "message": err.message },
                            }),
                        };
                        if let Some(sid) = session_id {
                            reply["sessionId"] = Value::String(sid);
                        }
                        let _ = resp_tx.send(reply.to_string()).await;
                    }
                });
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    events_task.abort();
    drop(out_tx);
    let _ = writer.await;
    bridge.send_client_closed(&browser_id, &client_id).await;
}

async fn handle_page_ws(
    socket: WebSocket,
    bridge: BrowserBridge,
    browser_id: String,
    target_id: String,
) {
    let client_id = next_client_id();
    let Some(mut events_rx) = bridge.subscribe_events(&browser_id) else {
        return;
    };

    let attached = bridge
        .call_rpc(
            &browser_id,
            &client_id,
            "Target.attachToTarget",
            json!({ "targetId": target_id, "flatten": true }),
            None,
            Duration::from_secs(10),
        )
        .await;
    let Ok(attach_res) = attached else {
        bridge.send_client_closed(&browser_id, &client_id).await;
        return;
    };
    let Some(tab_session_id) = attach_res
        .get("sessionId")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
    else {
        bridge.send_client_closed(&browser_id, &client_id).await;
        return;
    };

    let (mut ws_tx, mut ws_rx) = socket.split();
    let (out_tx, mut out_rx) = mpsc::channel::<String>(512);

    let writer = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            if ws_tx.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
        let _ = ws_tx.send(Message::Close(None)).await;
    });

    let ev_out = out_tx.clone();
    let ev_cid = client_id.clone();
    let ev_sid = tab_session_id.clone();
    let events_task = tokio::spawn(async move {
        loop {
            match events_rx.recv().await {
                Ok(ev) => {
                    if let Some(ref target_cid) = ev.client_id {
                        if target_cid != &ev_cid {
                            continue;
                        }
                    }
                    if ev.session_id.as_deref() != Some(ev_sid.as_str()) {
                        continue;
                    }
                    let msg = json!({
                        "method": ev.method,
                        "params": ev.params,
                    });
                    if ev_out.send(msg.to_string()).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    });

    while let Some(Ok(frame)) = ws_rx.next().await {
        match frame {
            Message::Text(txt) => {
                let Ok(req) = serde_json::from_str::<Value>(&txt) else {
                    continue;
                };
                let id = req.get("id").cloned();
                let Some(method) = req
                    .get("method")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned)
                else {
                    continue;
                };
                let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
                let session_id = req
                    .get("sessionId")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| tab_session_id.clone());

                let b = bridge.clone();
                let bid = browser_id.clone();
                let cid = client_id.clone();
                let resp_tx = out_tx.clone();
                tokio::spawn(async move {
                    let timeout = rpc_timeout_for(&method);
                    let res = b
                        .call_rpc(&bid, &cid, &method, params, Some(session_id), timeout)
                        .await;
                    if let Some(id_val) = id {
                        let reply = match res {
                            Ok(result) => json!({ "id": id_val, "result": result }),
                            Err(err) => json!({
                                "id": id_val,
                                "error": { "code": err.code, "message": err.message },
                            }),
                        };
                        let _ = resp_tx.send(reply.to_string()).await;
                    }
                });
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    events_task.abort();
    drop(out_tx);
    let _ = writer.await;
    bridge.send_client_closed(&browser_id, &client_id).await;
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::machine::browser_bridge::{read_framed_json, write_framed_json, ChunkAssembler};
    use tokio::net::{TcpListener, UnixStream};
    use tokio_tungstenite::tungstenite::Message as TMsg;

    #[tokio::test]
    async fn cdp_relay_serves_json_and_ws_and_notifies_client_closed() {
        let dir = std::env::temp_dir().join(format!("brv-cdp-test-{}", rand::random::<u32>()));
        fs::create_dir_all(&dir).unwrap();
        let bridge_sock = dir.join("bridge.sock");

        let bridge = BrowserBridge::new();
        let listener_task = bridge.clone().start_listener_at(bridge_sock.clone()).unwrap();

        let ext_stream = UnixStream::connect(&bridge_sock).await.unwrap();
        let (mut ext_r, mut ext_w) = ext_stream.into_split();
        write_framed_json(
            &mut ext_w,
            &json!({
                "t": "hello",
                "instance_id": "e1e2e3e4",
                "label": "brave",
                "browser_name": "Brave 136",
                "chromium_product": "Chrome/136.0.7103.49",
                "user_agent": "Mozilla/5.0 Chrome/136.0.7103.49",
                "is_default": true,
                "paused": false,
            }),
        )
        .await
        .unwrap();

        let (closed_tx, closed_rx) = tokio::sync::oneshot::channel::<String>();
        let ext_task = tokio::spawn(async move {
            let mut asm = ChunkAssembler::default();
            let mut closed_tx = Some(closed_tx);
            while let Ok(Some(msg)) = read_framed_json(&mut ext_r, &mut asm).await {
                match msg["t"].as_str().unwrap_or("") {
                    "rpc_req" => {
                        let req_id = msg["req_id"].as_str().unwrap().to_owned();
                        let method = msg["method"].as_str().unwrap().to_owned();
                        let client_id = msg["client_id"].as_str().unwrap().to_owned();
                        let result = match method.as_str() {
                            "Target.getTargets" => json!({
                                "targetInfos": [{
                                    "targetId": "tab-42",
                                    "type": "page",
                                    "title": "Example",
                                    "url": "https://example.com",
                                    "attached": false
                                }]
                            }),
                            "Browser.getVersion" => json!({
                                "protocolVersion": "1.3",
                                "product": "Chrome/136.0.7103.49"
                            }),
                            "Brevity.readPage" => json!({
                                "url": "https://example.com",
                                "elements": [{ "ref": "e1", "role": "link" }]
                            }),
                            "Target.attachToTarget" => json!({ "sessionId": "brv-tab-42" }),
                            "Runtime.evaluate" => {
                                write_framed_json(
                                    &mut ext_w,
                                    &json!({
                                        "t": "cdp_event",
                                        "client_id": client_id,
                                        "session_id": "brv-tab-42",
                                        "method": "Page.loadEventFired",
                                        "params": { "timestamp": 1.0 }
                                    }),
                                )
                                .await
                                .unwrap();
                                json!({ "result": { "value": 42 } })
                            }
                            _ => json!({}),
                        };
                        write_framed_json(
                            &mut ext_w,
                            &json!({ "t": "rpc_res", "req_id": req_id, "result": result }),
                        )
                        .await
                        .unwrap();
                    }
                    "client_closed" => {
                        if let Some(tx) = closed_tx.take() {
                            let _ = tx.send(msg["client_id"].as_str().unwrap().to_owned());
                        }
                    }
                    _ => {}
                }
            }
        });

        for _ in 0..30 {
            if bridge.get("e1e2e3e4").is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(bridge.get("e1e2e3e4").is_some());

        let router = build_cdp_router(bridge.clone(), "e1e2e3e4".to_owned());
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = tcp.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(tcp, router).await;
        });

        let http = reqwest::Client::new();
        let ver: Value = http
            .get(format!("http://127.0.0.1:{port}/json/version"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(ver["Browser"], "Chrome/136.0.7103.49");
        assert_eq!(
            ver["webSocketDebuggerUrl"],
            format!("ws://127.0.0.1:{port}/devtools/browser/e1e2e3e4")
        );

        let list: Value = http
            .get(format!("http://127.0.0.1:{port}/json/list"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(list[0]["id"], "tab-42");
        assert_eq!(
            list[0]["webSocketDebuggerUrl"],
            format!("ws://127.0.0.1:{port}/devtools/page/tab-42")
        );

        let (mut ws, _) = tokio_tungstenite::connect_async(format!(
            "ws://127.0.0.1:{port}/devtools/browser/e1e2e3e4"
        ))
        .await
        .unwrap();
        ws.send(TMsg::Text(
            json!({ "id": 1, "method": "Browser.getVersion" })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let first = ws.next().await.unwrap().unwrap().into_text().unwrap();
        let parsed: Value = serde_json::from_str(&first).unwrap();
        assert_eq!(parsed["id"], 1);
        assert_eq!(parsed["result"]["product"], "Chrome/136.0.7103.49");
        ws.send(TMsg::Text(
            json!({ "id": 2, "method": "Brevity.readPage", "params": { "mode": "interactive" } })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let second = ws.next().await.unwrap().unwrap().into_text().unwrap();
        let parsed2: Value = serde_json::from_str(&second).unwrap();
        assert_eq!(parsed2["id"], 2);
        assert_eq!(parsed2["result"]["elements"][0]["ref"], "e1");
        let _ = ws.close(None).await;

        let closed_cid = tokio::time::timeout(Duration::from_secs(3), closed_rx)
            .await
            .unwrap()
            .unwrap();
        assert!(closed_cid.starts_with('c'));

        let (mut pws, _) = tokio_tungstenite::connect_async(format!(
            "ws://127.0.0.1:{port}/devtools/page/tab-42"
        ))
        .await
        .unwrap();
        pws.send(TMsg::Text(
            json!({ "id": 7, "method": "Runtime.evaluate", "params": { "expression": "42" } })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let mut saw_eval = false;
        let mut saw_event = false;
        for _ in 0..4 {
            let txt = pws.next().await.unwrap().unwrap().into_text().unwrap();
            let v: Value = serde_json::from_str(&txt).unwrap();
            if v.get("id").and_then(|x| x.as_u64()) == Some(7) {
                assert_eq!(v["result"]["result"]["value"], 42);
                saw_eval = true;
            }
            if v.get("method").and_then(|x| x.as_str()) == Some("Page.loadEventFired") {
                assert!(v.get("sessionId").is_none());
                saw_event = true;
            }
            if saw_eval && saw_event {
                break;
            }
        }
        assert!(saw_eval && saw_event);

        srv.abort();
        ext_task.abort();
        listener_task.abort();
        bridge.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}
