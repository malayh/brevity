use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Path, Query, State};
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bytes::Bytes;
use serde::Deserialize;
use serde_json::{json, Value};

use brevity_core::auth::{has_capability, Capability};
use brevity_core::error::BrevityError;
use brevity_proto::machine::{
    stream_open, unary_request, unary_response, ClipboardGetRequest, ClipboardSetRequest,
    ScreenInfoRequest, ScreenInputRequest, ScreenShotRequest, StreamOpen, VncOpen,
};

use crate::control::audit::OwnedAuditEntry;
use crate::control::auth::{OptionalPrincipal, Principal};
use crate::control::AppState;
use crate::machines::exec::{build_actor_meta, rpc_error_to_api};
use crate::machines::http::resolve_machine_access;
use crate::machines::leases::check_lease_conflict;
use crate::machines::net::bridge_binary_ws;
use crate::machines::registry::MachineStreamEvent;
use crate::machines::ws_ticket::{resolve_ws_auth, WsTicketKind};
use crate::machines::MachineApiError;

const SCREEN_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024;

#[derive(Debug, Default, Deserialize)]
pub struct ScreenWaitQuery {
    pub tenant: Option<String>,
    #[serde(default)]
    pub wait: u64,
}

#[derive(Debug, Default, Deserialize)]
pub struct ScreenShotQuery {
    pub tenant: Option<String>,
    #[serde(default)]
    pub wait: u64,
    #[serde(default = "default_png")]
    pub format: String,
    #[serde(default = "default_quality")]
    pub quality: u32,
    #[serde(default)]
    pub max_width: u32,
}

fn default_png() -> String {
    "png".to_owned()
}

fn default_quality() -> u32 {
    80
}

#[derive(Debug, Deserialize)]
pub struct ScreenInputBody {
    pub action: String,
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    #[serde(default = "default_left")]
    pub button: String,
    #[serde(default)]
    pub delta_x: i32,
    #[serde(default)]
    pub delta_y: i32,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub keys: Vec<String>,
}

fn default_left() -> String {
    "left".to_owned()
}

#[derive(Debug, Default, Deserialize)]
pub struct VncQuery {
    pub tenant: Option<String>,
    pub ticket: Option<String>,
    #[serde(default)]
    pub wait: u64,
    #[serde(default)]
    pub view_only: bool,
}

#[derive(Debug, Deserialize)]
pub struct ClipboardPutBody {
    pub text: String,
}

pub async fn screen_info(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<ScreenWaitQuery>,
) -> Result<Json<Value>, MachineApiError> {
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineScreenRead,
    )
    .await?;
    let Some(session) = state.machines.wait_online(machine.id, query.wait).await else {
        return Err(MachineApiError::Offline {
            machine: machine.slug,
            last_seen_at: machine.last_seen_at,
        });
    };

    let actor = build_actor_meta(tenant.id, &principal);
    let resp = state
        .machines
        .call_unary(
            &session,
            actor,
            unary_request::Payload::ScreenInfo(ScreenInfoRequest {}),
            SCREEN_TIMEOUT,
        )
        .await?;
    match resp.result {
        Some(unary_response::Result::ScreenInfoReply(info)) => Ok(Json(json!({
            "width": info.width,
            "height": info.height,
            "backend": info.backend,
            "control_enabled": info.control_enabled,
        }))),
        Some(unary_response::Result::Error(err)) => Err(rpc_error_to_api(err)),
        _ => Err(BrevityError::Internal("unexpected screen info reply".to_owned()).into()),
    }
}

pub async fn screen_screenshot(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<ScreenShotQuery>,
) -> Result<Response, MachineApiError> {
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineScreenRead,
    )
    .await?;
    let Some(session) = state.machines.wait_online(machine.id, query.wait).await else {
        return Err(MachineApiError::Offline {
            machine: machine.slug,
            last_seen_at: machine.last_seen_at,
        });
    };

    let actor = build_actor_meta(tenant.id, &principal);
    let resp = state
        .machines
        .call_unary(
            &session,
            actor,
            unary_request::Payload::ScreenShot(ScreenShotRequest {
                format: query.format,
                quality: query.quality,
                max_width: query.max_width,
            }),
            SCREEN_TIMEOUT,
        )
        .await?;

    match resp.result {
        Some(unary_response::Result::ScreenShotReply(shot)) => {
            let mut headers = HeaderMap::new();
            if let Ok(hv) = HeaderValue::from_str(&shot.content_type) {
                headers.insert(CONTENT_TYPE, hv);
            }
            insert_u32_header(&mut headers, "x-screen-width", shot.screen_width);
            insert_u32_header(&mut headers, "x-screen-height", shot.screen_height);
            insert_u32_header(&mut headers, "x-image-width", shot.image_width);
            insert_u32_header(&mut headers, "x-image-height", shot.image_height);
            Ok((StatusCode::OK, headers, Body::from(Bytes::from(shot.data))).into_response())
        }
        Some(unary_response::Result::Error(err)) => Err(rpc_error_to_api(err)),
        _ => Err(BrevityError::Internal("unexpected screenshot reply".to_owned()).into()),
    }
}

pub async fn screen_input(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<ScreenWaitQuery>,
    Json(body): Json<ScreenInputBody>,
) -> Result<Json<Value>, MachineApiError> {
    let start = Instant::now();
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineScreenControl,
    )
    .await?;
    check_lease_conflict(&state.control_pool, machine.id, &principal, "screen").await?;

    let Some(session) = state.machines.wait_online(machine.id, query.wait).await else {
        return Err(MachineApiError::Offline {
            machine: machine.slug,
            last_seen_at: machine.last_seen_at,
        });
    };

    let actor = build_actor_meta(tenant.id, &principal);
    let action_name = body.action.clone();
    let resp = state
        .machines
        .call_unary(
            &session,
            actor,
            unary_request::Payload::ScreenInput(ScreenInputRequest {
                action: body.action,
                x: body.x,
                y: body.y,
                button: body.button,
                delta_x: body.delta_x,
                delta_y: body.delta_y,
                text: body.text,
                keys: body.keys,
            }),
            SCREEN_TIMEOUT,
        )
        .await?;

    match resp.result {
        Some(unary_response::Result::EmptyOk(_)) => {
            state.audit_batcher.enqueue(OwnedAuditEntry {
                tenant_id: Some(tenant.id),
                user_id: principal.user_id(),
                agent_id: principal.agent_id().map(ToOwned::to_owned),
                token_id: principal.token_id(),
                app_slug: None,
                surface: "machine_screen",
                action: format!("input:{action_name}"),
                resource: machine.slug,
                status_code: 200,
                latency_ms: start.elapsed().as_millis() as i32,
                meta: json!({}),
            });
            Ok(Json(json!({ "ok": true })))
        }
        Some(unary_response::Result::Error(err)) => Err(rpc_error_to_api(err)),
        _ => Err(BrevityError::Internal("unexpected screen input reply".to_owned()).into()),
    }
}

pub async fn screen_vnc_ws(
    State(state): State<AppState>,
    OptionalPrincipal(opt_principal): OptionalPrincipal,
    Path(machine_slug): Path<String>,
    Query(query): Query<VncQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, MachineApiError> {
    let (principal, tenant, machine, ticket_view_only) = resolve_ws_auth(
        &state,
        opt_principal,
        query.ticket.as_deref(),
        query.tenant.as_deref(),
        &machine_slug,
        WsTicketKind::Vnc,
        Capability::MachineScreenRead,
    )
    .await?;

    let can_control = match &principal {
        Principal::Token(tok) => {
            has_capability(&tok.capabilities, Capability::MachineScreenControl)
        }
        Principal::User { .. } | Principal::RootAdmin { .. } => true,
    };
    let effective_view_only = query.view_only || ticket_view_only || !can_control;

    if !effective_view_only {
        check_lease_conflict(&state.control_pool, machine.id, &principal, "screen").await?;
    }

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
                initial_window_bytes: 2 * 1024 * 1024,
                target: Some(stream_open::Target::Vnc(VncOpen {
                    view_only: effective_view_only,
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
            return Err(BrevityError::ServiceUnavailable("vnc stream closed".to_owned()).into());
        }
        Ok(_) => {
            state.machines.close_stream(&session, stream_id, None);
            return Err(BrevityError::Internal("unexpected vnc open event".to_owned()).into());
        }
        Err(_) => {
            state
                .machines
                .close_stream(&session, stream_id, Some("open timeout"));
            return Err(BrevityError::GatewayTimeout("vnc open timed out".to_owned()).into());
        }
    }

    let start = Instant::now();
    let registry = state.machines.clone();
    let audit = state.audit_batcher.clone();
    let machine_slug_owned = machine.slug.clone();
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
            surface: "machine_screen",
            action: if effective_view_only {
                "vnc_view".to_owned()
            } else {
                "vnc_control".to_owned()
            },
            resource: machine_slug_owned,
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({ "view_only": effective_view_only }),
        });
    }))
}

pub async fn clipboard_get(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<ScreenWaitQuery>,
) -> Result<Json<Value>, MachineApiError> {
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineClipboard,
    )
    .await?;
    let Some(session) = state.machines.wait_online(machine.id, query.wait).await else {
        return Err(MachineApiError::Offline {
            machine: machine.slug,
            last_seen_at: machine.last_seen_at,
        });
    };

    let actor = build_actor_meta(tenant.id, &principal);
    let resp = state
        .machines
        .call_unary(
            &session,
            actor,
            unary_request::Payload::ClipboardGet(ClipboardGetRequest {}),
            SCREEN_TIMEOUT,
        )
        .await?;
    match resp.result {
        Some(unary_response::Result::ClipboardReply(r)) => Ok(Json(json!({ "text": r.text }))),
        Some(unary_response::Result::Error(err)) => Err(rpc_error_to_api(err)),
        _ => Err(BrevityError::Internal("unexpected clipboard reply".to_owned()).into()),
    }
}

pub async fn clipboard_put(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<ScreenWaitQuery>,
    Json(body): Json<ClipboardPutBody>,
) -> Result<Json<Value>, MachineApiError> {
    let start = Instant::now();
    if body.text.len() > MAX_CLIPBOARD_BYTES {
        return Err(BrevityError::Validation("clipboard payload exceeds 1 MiB".to_owned()).into());
    }
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineClipboard,
    )
    .await?;
    check_lease_conflict(&state.control_pool, machine.id, &principal, "all").await?;

    let Some(session) = state.machines.wait_online(machine.id, query.wait).await else {
        return Err(MachineApiError::Offline {
            machine: machine.slug,
            last_seen_at: machine.last_seen_at,
        });
    };

    let actor = build_actor_meta(tenant.id, &principal);
    let len = body.text.len();
    let resp = state
        .machines
        .call_unary(
            &session,
            actor,
            unary_request::Payload::ClipboardSet(ClipboardSetRequest { text: body.text }),
            SCREEN_TIMEOUT,
        )
        .await?;

    match resp.result {
        Some(unary_response::Result::EmptyOk(_)) => {
            state.audit_batcher.enqueue(OwnedAuditEntry {
                tenant_id: Some(tenant.id),
                user_id: principal.user_id(),
                agent_id: principal.agent_id().map(ToOwned::to_owned),
                token_id: principal.token_id(),
                app_slug: None,
                surface: "machine_clipboard",
                action: "clipboard_set".to_owned(),
                resource: machine.slug,
                status_code: 200,
                latency_ms: start.elapsed().as_millis() as i32,
                meta: json!({ "bytes": len }),
            });
            Ok(Json(json!({ "ok": true, "bytes": len })))
        }
        Some(unary_response::Result::Error(err)) => Err(rpc_error_to_api(err)),
        _ => Err(BrevityError::Internal("unexpected clipboard set reply".to_owned()).into()),
    }
}

fn insert_u32_header(headers: &mut HeaderMap, name: &'static str, val: u32) {
    if let Ok(hv) = HeaderValue::from_str(&val.to_string()) {
        headers.insert(HeaderName::from_static(name), hv);
    }
}
