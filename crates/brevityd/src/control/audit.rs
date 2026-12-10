use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use brevity_core::error::BrevityError;

use crate::control::auth::Principal;
use crate::control::tenants::{check_tenant_access, resolve_tenant, TenantAccess};
use crate::control::{ApiError, AppState};

pub struct AuditEntry<'a> {
    pub tenant_id: Option<Uuid>,
    pub user_id: Option<Uuid>,
    pub agent_id: Option<&'a str>,
    pub token_id: Option<Uuid>,
    pub app_slug: Option<&'a str>,
    pub surface: &'a str,
    pub action: &'a str,
    pub resource: &'a str,
    pub status_code: i32,
    pub latency_ms: i32,
    pub meta: Value,
}

pub async fn record_audit(pool: &PgPool, entry: AuditEntry<'_>) -> Result<(), BrevityError> {
    sqlx::query(
        "INSERT INTO audit_log \
         (tenant_id, user_id, agent_id, token_id, app_slug, surface, action, resource, status_code, latency_ms, meta) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(entry.tenant_id)
    .bind(entry.user_id)
    .bind(entry.agent_id)
    .bind(entry.token_id)
    .bind(entry.app_slug)
    .bind(entry.surface)
    .bind(entry.action)
    .bind(entry.resource)
    .bind(entry.status_code)
    .bind(entry.latency_ms)
    .bind(entry.meta)
    .execute(pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("audit log write failed: {e}")))?;
    Ok(())
}

#[derive(Debug, Deserialize)]
pub struct AuditQuery {
    pub limit: Option<i64>,
    pub after_id: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct AuditRowView {
    pub id: i64,
    pub ts: DateTime<Utc>,
    pub tenant_id: Option<Uuid>,
    pub user_id: Option<Uuid>,
    pub agent_id: Option<String>,
    pub token_id: Option<Uuid>,
    pub app_slug: Option<String>,
    pub surface: String,
    pub action: String,
    pub resource: String,
    pub status_code: i32,
    pub latency_ms: i32,
    pub meta: Value,
}

pub async fn list_audit(
    State(state): State<AppState>,
    principal: Principal,
    Path(tenant_ident): Path<String>,
    Query(query): Query<AuditQuery>,
) -> Result<Json<Vec<AuditRowView>>, ApiError> {
    let tenant = resolve_tenant(&state.control_pool, &tenant_ident).await?;
    check_tenant_access(&state.control_pool, &principal, &tenant, TenantAccess::Read).await?;

    let limit = query.limit.unwrap_or(50).clamp(1, 500);
    let rows = if let Some(after_id) = query.after_id {
        sqlx::query(
            "SELECT id, ts, tenant_id, user_id, agent_id, token_id, app_slug, surface, action, resource, status_code, latency_ms, meta \
             FROM audit_log \
             WHERE tenant_id = $1 AND id > $2 \
             ORDER BY id ASC \
             LIMIT $3",
        )
        .bind(tenant.id)
        .bind(after_id)
        .bind(limit)
        .fetch_all(&state.control_pool)
        .await
    } else {
        sqlx::query(
            "SELECT id, ts, tenant_id, user_id, agent_id, token_id, app_slug, surface, action, resource, status_code, latency_ms, meta \
             FROM audit_log \
             WHERE tenant_id = $1 \
             ORDER BY id DESC \
             LIMIT $2",
        )
        .bind(tenant.id)
        .bind(limit)
        .fetch_all(&state.control_pool)
        .await
    }
    .map_err(|e| BrevityError::Internal(format!("audit log query failed: {e}")))?;

    let entries = rows
        .into_iter()
        .map(|r| AuditRowView {
            id: r.get("id"),
            ts: r.get("ts"),
            tenant_id: r.get("tenant_id"),
            user_id: r.get("user_id"),
            agent_id: r.get("agent_id"),
            token_id: r.get("token_id"),
            app_slug: r.get("app_slug"),
            surface: r.get("surface"),
            action: r.get("action"),
            resource: r.get("resource"),
            status_code: r.get("status_code"),
            latency_ms: r.get("latency_ms"),
            meta: r.get("meta"),
        })
        .collect();

    Ok(Json(entries))
}
