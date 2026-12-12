pub mod exec;
pub mod fs_http;
pub mod grpc;
pub mod http;
pub mod leases;
pub mod net;
pub mod reaper;
pub mod registry;
pub mod screen;
pub mod ws_ticket;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde_json::json;

use brevity_core::error::BrevityError;

pub enum MachineApiError {
    Brevity(BrevityError),
    Rpc {
        status: StatusCode,
        code: String,
        message: String,
    },
    Offline {
        machine: String,
        last_seen_at: Option<DateTime<Utc>>,
    },
    Leased {
        surface: String,
        holder_agent_id: String,
        expires_at: DateTime<Utc>,
    },
}

impl From<BrevityError> for MachineApiError {
    fn from(value: BrevityError) -> Self {
        Self::Brevity(value)
    }
}

impl IntoResponse for MachineApiError {
    fn into_response(self) -> Response {
        match self {
            Self::Brevity(err) => {
                let status = StatusCode::from_u16(err.status_code())
                    .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                (status, Json(err.body())).into_response()
            }
            Self::Rpc {
                status,
                code,
                message,
            } => (
                status,
                Json(json!({
                    "code": code,
                    "message": message,
                })),
            )
                .into_response(),
            Self::Offline {
                machine,
                last_seen_at,
            } => (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "code": "machine_offline",
                    "message": format!("machine '{machine}' is offline"),
                    "machine": machine,
                    "last_seen_at": last_seen_at,
                })),
            )
                .into_response(),
            Self::Leased {
                surface,
                holder_agent_id,
                expires_at,
            } => (
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "machine_leased",
                    "message": format!("machine surface '{surface}' is leased by '{holder_agent_id}'"),
                    "surface": surface,
                    "holder_agent_id": holder_agent_id,
                    "expires_at": expires_at,
                })),
            )
                .into_response(),
        }
    }
}
