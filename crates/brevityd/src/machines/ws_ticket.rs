use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use brevity_core::auth::{has_capability, Capability};
use brevity_core::error::BrevityError;

use crate::control::auth::Principal;
use crate::control::crypto::{random_hex, sha256_bytes};
use crate::control::tenants::{resolve_tenant, TenantView};
use crate::control::AppState;
use crate::machines::http::{resolve_machine_access, MachineView, TenantWaitQuery};
use crate::machines::MachineApiError;

pub const WS_TICKET_TTL_SECS: i64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsTicketKind {
    Pty,
    Vnc,
}

#[derive(Debug, Clone)]
pub struct WsTicket {
    pub tenant_id: Uuid,
    pub machine_id: Uuid,
    pub kind: WsTicketKind,
    pub view_only: bool,
    pub principal: Principal,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreateWsTicketRequest {
    pub kind: String,
    pub view_only: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct CreateWsTicketResponse {
    pub ticket: String,
    pub expires_at: DateTime<Utc>,
}

pub async fn create_ws_ticket(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<TenantWaitQuery>,
    Json(req): Json<CreateWsTicketRequest>,
) -> Result<(StatusCode, Json<CreateWsTicketResponse>), MachineApiError> {
    let (kind, required_cap) = match req.kind.trim().to_ascii_lowercase().as_str() {
        "pty" => (WsTicketKind::Pty, Capability::MachineExec),
        "vnc" => (WsTicketKind::Vnc, Capability::MachineScreenRead),
        other => {
            return Err(BrevityError::Validation(format!(
                "invalid ws ticket kind '{other}': expected pty or vnc"
            ))
            .into());
        }
    };

    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        required_cap,
    )
    .await?;

    let view_only = match kind {
        WsTicketKind::Pty => false,
        WsTicketKind::Vnc => {
            let can_control = match &principal {
                Principal::Token(tok) => {
                    has_capability(&tok.capabilities, Capability::MachineScreenControl)
                }
                Principal::User { .. } | Principal::RootAdmin { .. } => true,
            };
            req.view_only.unwrap_or(true) || !can_control
        }
    };

    let raw_ticket = format!("brv_wst_{}", random_hex(24));
    let hash = sha256_bytes(raw_ticket.as_bytes());
    let expires_at = Utc::now() + Duration::seconds(WS_TICKET_TTL_SECS);

    state
        .ws_tickets
        .insert(
            hash,
            WsTicket {
                tenant_id: tenant.id,
                machine_id: machine.id,
                kind,
                view_only,
                principal,
                expires_at,
            },
        )
        .await;

    Ok((
        StatusCode::CREATED,
        Json(CreateWsTicketResponse {
            ticket: raw_ticket,
            expires_at,
        }),
    ))
}

pub async fn resolve_ws_auth(
    state: &AppState,
    opt_principal: Option<Principal>,
    ticket_param: Option<&str>,
    tenant_query: Option<&str>,
    machine_slug: &str,
    kind: WsTicketKind,
    required_cap: Capability,
) -> Result<(Principal, TenantView, MachineView, bool), MachineApiError> {
    if let Some(principal) = opt_principal {
        let (tenant, machine) =
            resolve_machine_access(state, &principal, tenant_query, machine_slug, required_cap)
                .await?;
        return Ok((principal, tenant, machine, false));
    }

    let raw = ticket_param
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            BrevityError::Unauthorized("missing authorization header or ws ticket".to_owned())
        })?;
    if !raw.starts_with("brv_wst_") {
        return Err(BrevityError::Unauthorized("invalid ws ticket format".to_owned()).into());
    }

    let hash = sha256_bytes(raw.as_bytes());
    let ticket = state.ws_tickets.remove(&hash).await.ok_or_else(|| {
        BrevityError::Unauthorized("invalid or already used ws ticket".to_owned())
    })?;

    if ticket.expires_at <= Utc::now() {
        return Err(BrevityError::Unauthorized("ws ticket expired".to_owned()).into());
    }
    if ticket.kind != kind {
        return Err(BrevityError::Unauthorized("ws ticket kind mismatch".to_owned()).into());
    }

    let tenant = resolve_tenant(&state.control_pool, &ticket.tenant_id.to_string()).await?;
    if let Some(req_tenant) = tenant_query.map(str::trim).filter(|s| !s.is_empty()) {
        if req_tenant != tenant.slug
            && req_tenant != tenant.uid
            && req_tenant != tenant.id.to_string()
        {
            return Err(BrevityError::Unauthorized("ws ticket tenant mismatch".to_owned()).into());
        }
    }

    let (_, machine) = resolve_machine_access(
        state,
        &ticket.principal,
        Some(&tenant.slug),
        machine_slug,
        required_cap,
    )
    .await?;
    if machine.id != ticket.machine_id {
        return Err(BrevityError::Unauthorized("ws ticket machine mismatch".to_owned()).into());
    }

    Ok((ticket.principal, tenant, machine, ticket.view_only))
}
