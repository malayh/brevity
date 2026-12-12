use std::collections::HashMap;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::header::CONTENT_TYPE;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

use brevity_core::auth::Capability;
use brevity_core::error::BrevityError;
use brevity_proto::machine::{
    server_frame, stream_open, unary_request, unary_response, ActorMeta, EnvVar, ExecRunRequest,
    ExecStreamOpen, PtyOpen, ServerFrame, StreamData, StreamOpen, StreamResize, StreamSignal,
};

use crate::control::audit::OwnedAuditEntry;
use crate::control::auth::{OptionalPrincipal, Principal};
use crate::control::AppState;
use crate::machines::http::resolve_machine_access;
use crate::machines::leases::check_lease_conflict;
use crate::machines::registry::MachineStreamEvent;
use crate::machines::ws_ticket::{resolve_ws_auth, WsTicketKind};
use crate::machines::MachineApiError;

#[derive(Debug, Default, Deserialize)]
pub struct ExecQuery {
    pub tenant: Option<String>,
    #[serde(default)]
    pub wait: u64,
    #[serde(default)]
    pub stream: bool,
}

#[derive(Debug, Deserialize)]
pub struct ExecBody {
    pub cmd: Vec<String>,
    #[serde(default)]
    pub shell: bool,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub stdin: String,
    #[serde(default)]
    pub timeout_secs: u64,
}

#[derive(Debug, Default, Deserialize)]
pub struct PtyQuery {
    pub tenant: Option<String>,
    pub ticket: Option<String>,
    #[serde(default)]
    pub wait: u64,
    #[serde(default = "default_cols")]
    pub cols: u32,
    #[serde(default = "default_rows")]
    pub rows: u32,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub cmd: Vec<String>,
}

fn default_cols() -> u32 {
    80
}

fn default_rows() -> u32 {
    24
}

pub async fn exec_command(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<ExecQuery>,
    Json(body): Json<ExecBody>,
) -> Result<Response, MachineApiError> {
    let start = Instant::now();
    if body.cmd.is_empty() {
        return Err(BrevityError::Validation("cmd must not be empty".to_owned()).into());
    }
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineExec,
    )
    .await?;
    check_lease_conflict(&state.control_pool, machine.id, &principal, "exec").await?;

    let Some(session) = state.machines.wait_online(machine.id, query.wait).await else {
        return Err(MachineApiError::Offline {
            machine: machine.slug,
            last_seen_at: machine.last_seen_at,
        });
    };

    let actor = build_actor_meta(tenant.id, &principal);
    let env_list: Vec<EnvVar> = body
        .env
        .into_iter()
        .map(|(key, value)| EnvVar { key, value })
        .collect();
    let cmd_summary = body.cmd.first().cloned().unwrap_or_default();

    if !query.stream {
        let timeout_secs = if body.timeout_secs == 0 {
            300
        } else {
            body.timeout_secs.min(3600)
        };
        let resp = state
            .machines
            .call_unary(
                &session,
                actor,
                unary_request::Payload::ExecRun(ExecRunRequest {
                    cmd: body.cmd,
                    shell: body.shell,
                    cwd: body.cwd,
                    env: env_list,
                    stdin: body.stdin.into_bytes(),
                    timeout_secs: body.timeout_secs,
                }),
                Duration::from_secs(timeout_secs + 5),
            )
            .await?;

        match resp.result {
            Some(unary_response::Result::ExecReply(reply)) => {
                state.audit_batcher.enqueue(OwnedAuditEntry {
                    tenant_id: Some(tenant.id),
                    user_id: principal.user_id(),
                    agent_id: principal.agent_id().map(ToOwned::to_owned),
                    token_id: principal.token_id(),
                    app_slug: None,
                    surface: "machine_exec",
                    action: "exec".to_owned(),
                    resource: machine.slug.clone(),
                    status_code: 200,
                    latency_ms: start.elapsed().as_millis() as i32,
                    meta: json!({
                        "cmd": cmd_summary,
                        "exit_code": reply.exit_code,
                        "timed_out": reply.timed_out,
                    }),
                });
                return Ok(Json(json!({
                    "exit_code": reply.exit_code,
                    "stdout": String::from_utf8_lossy(&reply.stdout),
                    "stderr": String::from_utf8_lossy(&reply.stderr),
                    "timed_out": reply.timed_out,
                    "duration_ms": reply.duration_ms,
                }))
                .into_response());
            }
            Some(unary_response::Result::Error(err)) => {
                return Err(rpc_error_to_api(err));
            }
            _ => {
                return Err(
                    BrevityError::Internal("unexpected machine exec reply".to_owned()).into(),
                );
            }
        }
    }

    let stream_id = state.machines.next_stream_id();
    let (_, mut rx) = state
        .machines
        .open_stream(
            &session,
            StreamOpen {
                stream_id,
                actor: Some(actor),
                initial_window_bytes: 2 * 1024 * 1024,
                target: Some(stream_open::Target::ExecStream(ExecStreamOpen {
                    cmd: body.cmd,
                    shell: body.shell,
                    cwd: body.cwd,
                    env: env_list,
                    timeout_secs: body.timeout_secs,
                })),
            },
        )
        .await?;

    if !body.stdin.is_empty() {
        let _ = session
            .send_frame(ServerFrame {
                body: Some(server_frame::Body::StreamData(StreamData {
                    stream_id,
                    data: body.stdin.into_bytes(),
                    credit_grant: 0,
                })),
            })
            .await;
    }

    let (line_tx, line_rx) = mpsc::channel::<Result<String, std::io::Error>>(32);
    let registry = state.machines.clone();
    let audit = state.audit_batcher.clone();
    let machine_slug_owned = machine.slug.clone();
    let user_id = principal.user_id();
    let agent_id = principal.agent_id().map(ToOwned::to_owned);
    let token_id = principal.token_id();
    let tenant_id = tenant.id;

    tokio::spawn(async move {
        let mut final_exit: i32 = -1;
        let mut timed_out = false;
        while let Some(ev) = rx.recv().await {
            match ev {
                MachineStreamEvent::Opened(_) => {}
                MachineStreamEvent::Data(d) => {
                    if let Some((&tag, payload)) = d.data.split_first() {
                        let kind = if tag == 2 { "stderr" } else { "stdout" };
                        let line = format!(
                            "{}\n",
                            json!({
                                "type": kind,
                                "data": String::from_utf8_lossy(payload),
                            })
                        );
                        if line_tx.send(Ok(line)).await.is_err() {
                            registry.close_stream(&session, stream_id, Some("client disconnected"));
                            return;
                        }
                    }
                }
                MachineStreamEvent::Exit(ex) => {
                    final_exit = ex.exit_code;
                    timed_out = ex.signal == "TIMEOUT";
                    let line = format!(
                        "{}\n",
                        json!({
                            "type": "exit",
                            "exit_code": ex.exit_code,
                            "timed_out": timed_out,
                        })
                    );
                    let _ = line_tx.send(Ok(line)).await;
                }
                MachineStreamEvent::Closed(cl) => {
                    if let Some(err) = cl.error {
                        let line = format!(
                            "{}\n",
                            json!({
                                "type": "error",
                                "code": err.code,
                                "message": err.message,
                            })
                        );
                        let _ = line_tx.send(Ok(line)).await;
                    }
                    break;
                }
            }
        }
        audit.enqueue(OwnedAuditEntry {
            tenant_id: Some(tenant_id),
            user_id,
            agent_id,
            token_id,
            app_slug: None,
            surface: "machine_exec",
            action: "exec_stream".to_owned(),
            resource: machine_slug_owned,
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({
                "cmd": cmd_summary,
                "exit_code": final_exit,
                "timed_out": timed_out,
            }),
        });
    });

    let body_stream = Body::from_stream(ReceiverStream::new(line_rx));
    Ok(([(CONTENT_TYPE, "application/x-ndjson")], body_stream).into_response())
}

pub async fn pty_ws(
    State(state): State<AppState>,
    OptionalPrincipal(opt_principal): OptionalPrincipal,
    Path(machine_slug): Path<String>,
    Query(query): Query<PtyQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, MachineApiError> {
    let (principal, tenant, machine, _) = resolve_ws_auth(
        &state,
        opt_principal,
        query.ticket.as_deref(),
        query.tenant.as_deref(),
        &machine_slug,
        WsTicketKind::Pty,
        Capability::MachineExec,
    )
    .await?;
    check_lease_conflict(&state.control_pool, machine.id, &principal, "exec").await?;

    let Some(session) = state.machines.wait_online(machine.id, query.wait).await else {
        return Err(MachineApiError::Offline {
            machine: machine.slug,
            last_seen_at: machine.last_seen_at,
        });
    };

    let actor = build_actor_meta(tenant.id, &principal);
    let stream_id = state.machines.next_stream_id();
    let (_, rx) = state
        .machines
        .open_stream(
            &session,
            StreamOpen {
                stream_id,
                actor: Some(actor),
                initial_window_bytes: 2 * 1024 * 1024,
                target: Some(stream_open::Target::Pty(PtyOpen {
                    cmd: query.cmd,
                    cwd: query.cwd,
                    env: Vec::new(),
                    cols: query.cols,
                    rows: query.rows,
                })),
            },
        )
        .await?;

    let start = Instant::now();
    let registry = state.machines.clone();
    let audit = state.audit_batcher.clone();
    let machine_slug_owned = machine.slug.clone();
    let user_id = principal.user_id();
    let agent_id = principal.agent_id().map(ToOwned::to_owned);
    let token_id = principal.token_id();
    let tenant_id = tenant.id;

    Ok(ws.on_upgrade(move |socket| async move {
        bridge_pty_ws(socket, session, registry, stream_id, rx).await;
        audit.enqueue(OwnedAuditEntry {
            tenant_id: Some(tenant_id),
            user_id,
            agent_id,
            token_id,
            app_slug: None,
            surface: "machine_exec",
            action: "pty".to_owned(),
            resource: machine_slug_owned,
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({}),
        });
    }))
}

async fn bridge_pty_ws(
    socket: WebSocket,
    session: std::sync::Arc<crate::machines::registry::LiveMachineSession>,
    registry: crate::machines::registry::MachineRegistry,
    stream_id: u64,
    mut rx: mpsc::Receiver<MachineStreamEvent>,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    loop {
        tokio::select! {
            ev = rx.recv() => {
                let Some(ev) = ev else {
                    break;
                };
                match ev {
                    MachineStreamEvent::Opened(_) => {}
                    MachineStreamEvent::Data(d) => {
                        if ws_tx.send(Message::Binary(d.data.into())).await.is_err() {
                            break;
                        }
                    }
                    MachineStreamEvent::Exit(ex) => {
                        let msg = json!({
                            "type": "exit",
                            "code": ex.exit_code,
                            "signal": ex.signal,
                        }).to_string();
                        let _ = ws_tx.send(Message::Text(msg.into())).await;
                    }
                    MachineStreamEvent::Closed(cl) => {
                        if let Some(err) = cl.error {
                            let msg = json!({
                                "type": "error",
                                "code": err.code,
                                "message": err.message,
                            }).to_string();
                            let _ = ws_tx.send(Message::Text(msg.into())).await;
                        }
                        let _ = ws_tx.send(Message::Close(None)).await;
                        break;
                    }
                }
            }
            ws_msg = ws_rx.next() => {
                match ws_msg {
                    Some(Ok(Message::Binary(data))) => {
                        let send_res = session.send_frame(ServerFrame {
                            body: Some(server_frame::Body::StreamData(StreamData {
                                stream_id,
                                data: data.to_vec(),
                                credit_grant: 0,
                            })),
                        }).await;
                        if send_res.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(val) = serde_json::from_str::<Value>(&text) {
                            match val["type"].as_str() {
                                Some("resize") => {
                                    let cols = val["cols"].as_u64().unwrap_or(80) as u32;
                                    let rows = val["rows"].as_u64().unwrap_or(24) as u32;
                                    let _ = session.send_frame(ServerFrame {
                                        body: Some(server_frame::Body::StreamResize(StreamResize {
                                            stream_id,
                                            cols,
                                            rows,
                                        })),
                                    }).await;
                                }
                                Some("signal") => {
                                    let signal = val["signal"].as_str().unwrap_or("SIGINT").to_owned();
                                    let _ = session.send_frame(ServerFrame {
                                        body: Some(server_frame::Body::StreamSignal(StreamSignal {
                                            stream_id,
                                            signal,
                                        })),
                                    }).await;
                                }
                                _ => {}
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
    registry.close_stream(&session, stream_id, None);
}

pub fn build_actor_meta(tenant_id: uuid::Uuid, principal: &Principal) -> ActorMeta {
    let caps = match principal {
        Principal::Token(tok) => tok.capabilities.iter().map(|c| c.to_string()).collect(),
        Principal::User { .. } | Principal::RootAdmin { .. } => vec![
            "machine:read".to_owned(),
            "machine:fs:read".to_owned(),
            "machine:fs:write".to_owned(),
            "machine:exec".to_owned(),
            "machine:tunnel".to_owned(),
            "machine:screen:read".to_owned(),
            "machine:screen:control".to_owned(),
            "machine:clipboard".to_owned(),
            "machine:lease".to_owned(),
        ],
    };
    ActorMeta {
        tenant_id: tenant_id.to_string(),
        user_id: principal
            .user_id()
            .map(|u| u.to_string())
            .unwrap_or_default(),
        agent_id: principal.agent_id().unwrap_or_default().to_owned(),
        token_id: principal
            .token_id()
            .map(|t| t.to_string())
            .unwrap_or_default(),
        capabilities: caps,
    }
}

pub fn rpc_error_to_api(err: brevity_proto::machine::RpcError) -> MachineApiError {
    let status = StatusCode::from_u16(err.status_code as u16)
        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    if !err.code.trim().is_empty() {
        return MachineApiError::Rpc {
            status,
            code: err.code,
            message: err.message,
        };
    }
    let brevity_err = match status {
        StatusCode::BAD_REQUEST => BrevityError::Validation(err.message),
        StatusCode::UNAUTHORIZED => BrevityError::Unauthorized(err.message),
        StatusCode::FORBIDDEN => BrevityError::Forbidden(err.message),
        StatusCode::NOT_FOUND => BrevityError::NotFound(err.message),
        StatusCode::CONFLICT => BrevityError::Conflict(err.message),
        StatusCode::SERVICE_UNAVAILABLE => BrevityError::ServiceUnavailable(err.message),
        StatusCode::GATEWAY_TIMEOUT => BrevityError::GatewayTimeout(err.message),
        _ => BrevityError::Internal(err.message),
    };
    MachineApiError::Brevity(brevity_err)
}

#[cfg(test)]
mod tests {
    use super::rpc_error_to_api;
    use axum::response::IntoResponse;
    use brevity_proto::machine::RpcError;

    #[tokio::test]
    async fn rpc_error_preserves_daemon_code_on_503() {
        let resp = rpc_error_to_api(RpcError {
            status_code: 503,
            code: "browser_paused".to_owned(),
            errno: 0,
            message: "browser is paused".to_owned(),
        })
        .into_response();
        assert_eq!(resp.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let val: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(val["code"], "browser_paused");
        assert_eq!(val["message"], "browser is paused");
    }
}
