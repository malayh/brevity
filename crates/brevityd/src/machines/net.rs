use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::response::Response;
use axum::Json;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use brevity_core::auth::Capability;
use brevity_core::error::BrevityError;
use brevity_proto::machine::{
    server_frame, stream_open, unary_request, unary_response, BrowserActionRequest,
    BrowserEnsureRequest, ServerFrame, StreamData, StreamOpen, TunnelOpen,
};

use crate::control::audit::OwnedAuditEntry;
use crate::control::auth::Principal;
use crate::control::AppState;
use crate::machines::exec::{build_actor_meta, rpc_error_to_api};
use crate::machines::http::resolve_machine_access;
use crate::machines::leases::check_lease_conflict;
use crate::machines::registry::{LiveMachineSession, MachineRegistry, MachineStreamEvent};
use crate::machines::MachineApiError;

const INITIAL_WINDOW_BYTES: u32 = 2 * 1024 * 1024;
const CREDIT_REFILL_THRESHOLD: u32 = 256 * 1024;
const WS_CHUNK_SIZE: usize = 64 * 1024;

#[derive(Debug, Default, Deserialize)]
pub struct TunnelQuery {
    pub tenant: Option<String>,
    #[serde(default)]
    pub wait: u64,
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub target: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct BrowserEnsureQuery {
    pub tenant: Option<String>,
    #[serde(default)]
    pub wait: u64,
}

#[derive(Debug, Default, Deserialize)]
pub struct BrowserEnsureBody {
    pub headless_override: Option<bool>,
    pub browser: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BrowserActionBody {
    pub browser: Option<String>,
    pub action: String,
    #[serde(default)]
    pub params: Value,
    pub timeout_secs: Option<u32>,
}

pub fn clamp_browser_action_timeout(raw: Option<u32>) -> u32 {
    raw.unwrap_or(90).clamp(5, 120)
}

pub async fn tunnel_ws(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<TunnelQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, MachineApiError> {
    if query.service.trim().is_empty() && query.target.trim().is_empty() {
        return Err(BrevityError::Validation(
            "provide service or target query parameter".to_owned(),
        )
        .into());
    }
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineTunnel,
    )
    .await?;

    let lease_surface = if query.service.trim() == "cdp" {
        "browser"
    } else {
        "all"
    };
    check_lease_conflict(&state.control_pool, machine.id, &principal, lease_surface).await?;

    let Some(session) = state.machines.wait_online(machine.id, query.wait).await else {
        return Err(MachineApiError::Offline {
            machine: machine.slug,
            last_seen_at: machine.last_seen_at,
        });
    };

    let actor = build_actor_meta(tenant.id, &principal);
    let stream_id = state.machines.next_stream_id();
    let (_, mut rx) = state
        .machines
        .open_stream(
            &session,
            StreamOpen {
                stream_id,
                actor: Some(actor),
                initial_window_bytes: INITIAL_WINDOW_BYTES,
                target: Some(stream_open::Target::Tunnel(TunnelOpen {
                    service: query.service.clone(),
                    target: query.target.clone(),
                })),
            },
        )
        .await?;

    match tokio::time::timeout(Duration::from_secs(10), rx.recv()).await {
        Ok(Some(MachineStreamEvent::Opened(_))) => {}
        Ok(Some(MachineStreamEvent::Closed(cl))) => {
            if let Some(err) = cl.error {
                return Err(rpc_error_to_api(err));
            }
            return Err(
                BrevityError::ServiceUnavailable("tunnel closed on open".to_owned()).into(),
            );
        }
        Ok(_) => {
            state.machines.close_stream(&session, stream_id, None);
            return Err(BrevityError::Internal("unexpected tunnel open event".to_owned()).into());
        }
        Err(_) => {
            state
                .machines
                .close_stream(&session, stream_id, Some("open timeout"));
            return Err(BrevityError::GatewayTimeout("tunnel open timed out".to_owned()).into());
        }
    }

    let start = Instant::now();
    let registry = state.machines.clone();
    let audit = state.audit_batcher.clone();
    let machine_slug_owned = machine.slug.clone();
    let target_label = if !query.service.trim().is_empty() {
        format!("service:{}", query.service.trim())
    } else {
        query.target.trim().to_owned()
    };
    let user_id = principal.user_id();
    let agent_id = principal.agent_id().map(ToOwned::to_owned);
    let token_id = principal.token_id();
    let tenant_id = tenant.id;

    Ok(ws.on_upgrade(move |socket| async move {
        bridge_binary_ws(socket, session, registry, stream_id, rx).await;
        audit.enqueue(OwnedAuditEntry {
            tenant_id: Some(tenant_id),
            user_id,
            agent_id,
            token_id,
            app_slug: None,
            surface: "machine_tunnel",
            action: "tunnel".to_owned(),
            resource: format!("{machine_slug_owned}:{target_label}"),
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({}),
        });
    }))
}

pub async fn browser_ensure(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<BrowserEnsureQuery>,
    body: Option<Json<BrowserEnsureBody>>,
) -> Result<Json<Value>, MachineApiError> {
    let start = Instant::now();
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineTunnel,
    )
    .await?;
    check_lease_conflict(&state.control_pool, machine.id, &principal, "browser").await?;

    let Some(session) = state.machines.wait_online(machine.id, query.wait).await else {
        return Err(MachineApiError::Offline {
            machine: machine.slug,
            last_seen_at: machine.last_seen_at,
        });
    };

    let actor = build_actor_meta(tenant.id, &principal);
    let (headless_override, browser) = match body {
        Some(Json(b)) => (b.headless_override, b.browser.unwrap_or_default()),
        None => (None, String::new()),
    };
    let resp = state
        .machines
        .call_unary(
            &session,
            actor,
            unary_request::Payload::BrowserEnsure(BrowserEnsureRequest {
                headless_override,
                browser,
            }),
            Duration::from_secs(15),
        )
        .await?;

    match resp.result {
        Some(unary_response::Result::BrowserReply(reply)) => {
            state.audit_batcher.enqueue(OwnedAuditEntry {
                tenant_id: Some(tenant.id),
                user_id: principal.user_id(),
                agent_id: principal.agent_id().map(ToOwned::to_owned),
                token_id: principal.token_id(),
                app_slug: None,
                surface: "machine_tunnel",
                action: "browser_ensure".to_owned(),
                resource: machine.slug,
                status_code: 200,
                latency_ms: start.elapsed().as_millis() as i32,
                meta: json!({
                    "remote_port": reply.remote_port,
                    "browser": reply.browser,
                }),
            });
            Ok(Json(json!({
                "service": reply.service,
                "remote_port": reply.remote_port,
                "browser": reply.browser,
                "cdp_ready": reply.cdp_ready,
                "ws_path": (!reply.ws_path.is_empty()).then_some(reply.ws_path),
                "browser_id": (!reply.browser_id.is_empty()).then_some(reply.browser_id),
                "mode": (!reply.mode.is_empty()).then_some(reply.mode),
            })))
        }
        Some(unary_response::Result::Error(err)) => Err(rpc_error_to_api(err)),
        _ => Err(BrevityError::Internal("unexpected browser_ensure reply".to_owned()).into()),
    }
}

pub async fn browser_action(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<BrowserEnsureQuery>,
    Json(body): Json<BrowserActionBody>,
) -> Result<Json<Value>, MachineApiError> {
    let action = body.action.trim().to_owned();
    if action.is_empty() {
        return Err(BrevityError::Validation("action must not be empty".to_owned()).into());
    }
    let start = Instant::now();
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineTunnel,
    )
    .await?;
    check_lease_conflict(&state.control_pool, machine.id, &principal, "browser").await?;

    let Some(session) = state.machines.wait_online(machine.id, query.wait).await else {
        return Err(MachineApiError::Offline {
            machine: machine.slug,
            last_seen_at: machine.last_seen_at,
        });
    };

    let timeout_secs = clamp_browser_action_timeout(body.timeout_secs);
    let params_val = if body.params.is_null() {
        json!({})
    } else {
        body.params
    };
    let actor = build_actor_meta(tenant.id, &principal);
    let resp = state
        .machines
        .call_unary(
            &session,
            actor,
            unary_request::Payload::BrowserAction(BrowserActionRequest {
                browser: body.browser.unwrap_or_default(),
                action: action.clone(),
                params_json: params_val.to_string(),
                timeout_secs,
            }),
            Duration::from_secs(u64::from(timeout_secs) + 5),
        )
        .await?;

    match resp.result {
        Some(unary_response::Result::BrowserReplyAction(reply)) => {
            let result_val: Value =
                serde_json::from_str(&reply.result_json).unwrap_or_else(|_| json!({}));
            state.audit_batcher.enqueue(OwnedAuditEntry {
                tenant_id: Some(tenant.id),
                user_id: principal.user_id(),
                agent_id: principal.agent_id().map(ToOwned::to_owned),
                token_id: principal.token_id(),
                app_slug: None,
                surface: "machine_tunnel",
                action: format!("browser_action:{action}"),
                resource: machine.slug,
                status_code: 200,
                latency_ms: start.elapsed().as_millis() as i32,
                meta: json!({
                    "browser_id": reply.browser_id,
                    "action": action,
                }),
            });
            Ok(Json(json!({
                "browser_id": reply.browser_id,
                "result": result_val,
            })))
        }
        Some(unary_response::Result::Error(err)) => Err(rpc_error_to_api(err)),
        _ => Err(BrevityError::Internal("unexpected browser_action reply".to_owned()).into()),
    }
}

#[cfg(test)]
mod tests {
    use super::clamp_browser_action_timeout;

    #[test]
    fn clamps_browser_action_timeouts() {
        assert_eq!(clamp_browser_action_timeout(None), 90);
        assert_eq!(clamp_browser_action_timeout(Some(1)), 5);
        assert_eq!(clamp_browser_action_timeout(Some(45)), 45);
        assert_eq!(clamp_browser_action_timeout(Some(999)), 120);
    }
}

pub async fn bridge_binary_ws(
    socket: WebSocket,
    session: std::sync::Arc<LiveMachineSession>,
    registry: MachineRegistry,
    stream_id: u64,
    mut rx: mpsc::Receiver<MachineStreamEvent>,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let mut unacked_from_machine: u32 = 0;

    loop {
        tokio::select! {
            ev = rx.recv() => {
                let Some(ev) = ev else {
                    break;
                };
                match ev {
                    MachineStreamEvent::Opened(_) | MachineStreamEvent::Exit(_) => {}
                    MachineStreamEvent::Data(d) => {
                        if !d.data.is_empty() {
                            unacked_from_machine = unacked_from_machine.saturating_add(d.data.len() as u32);
                            if ws_tx.send(Message::Binary(d.data.into())).await.is_err() {
                                break;
                            }
                            if unacked_from_machine >= CREDIT_REFILL_THRESHOLD {
                                let grant = unacked_from_machine;
                                unacked_from_machine = 0;
                                let _ = session.send_frame(ServerFrame {
                                    body: Some(server_frame::Body::StreamData(StreamData {
                                        stream_id,
                                        data: Vec::new(),
                                        credit_grant: grant,
                                    })),
                                }).await;
                            }
                        }
                    }
                    MachineStreamEvent::Closed(_) => {
                        let _ = ws_tx.send(Message::Close(None)).await;
                        break;
                    }
                }
            }
            ws_msg = ws_rx.next() => {
                match ws_msg {
                    Some(Ok(Message::Binary(data))) => {
                        for chunk in data.chunks(WS_CHUNK_SIZE) {
                            let send_res = session.send_frame(ServerFrame {
                                body: Some(server_frame::Body::StreamData(StreamData {
                                    stream_id,
                                    data: chunk.to_vec(),
                                    credit_grant: 0,
                                })),
                            }).await;
                            if send_res.is_err() {
                                registry.close_stream(&session, stream_id, None);
                                return;
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    _ => {}
                }
            }
        }
    }
    registry.close_stream(&session, stream_id, None);
}
