use std::time::Instant;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

use brevity_core::auth::{AppScope, Capability, MachineScope};
use brevity_core::error::BrevityError;
use brevity_core::ids::TokenId;

use crate::control::audit::{record_audit, AuditEntry};
use crate::control::auth::Principal;
use crate::control::crypto::{random_hex, sha256_bytes};
use crate::control::tenants::{check_tenant_access, resolve_tenant, TenantAccess};
use crate::control::{ApiError, AppState};

#[derive(Debug, Deserialize)]
pub struct CreateTokenRequest {
    pub agent_id: String,
    pub name: Option<String>,
    pub app_scopes: AppScope,
    #[serde(default)]
    pub machine_scopes: MachineScope,
    pub capabilities: Vec<Capability>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct TokenMetadataView {
    pub id: TokenId,
    pub tenant_id: Uuid,
    pub user_id: Option<Uuid>,
    pub agent_id: String,
    pub name: String,
    pub token_prefix: String,
    pub s3_access_key: Option<String>,
    pub app_scopes: AppScope,
    pub machine_scopes: MachineScope,
    pub capabilities: Vec<Capability>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct CreateTokenResponse {
    pub token: String,
    pub s3_access_key: Option<String>,
    pub s3_secret_key: Option<String>,
    pub metadata: TokenMetadataView,
}

#[derive(Debug, Serialize)]
pub struct RevokeTokenResponse {
    pub id: TokenId,
    pub revoked_at: DateTime<Utc>,
}

pub async fn create_token(
    State(state): State<AppState>,
    principal: Principal,
    Path(tenant_ident): Path<String>,
    Json(req): Json<CreateTokenRequest>,
) -> Result<(StatusCode, Json<CreateTokenResponse>), ApiError> {
    let start = Instant::now();
    let tenant = resolve_tenant(&state.control_pool, &tenant_ident).await?;
    check_tenant_access(
        &state.control_pool,
        &principal,
        &tenant,
        TenantAccess::MemberWrite,
    )
    .await?;

    let agent_id = req.agent_id.trim().to_owned();
    if agent_id.is_empty() || agent_id.len() > 128 {
        return Err(BrevityError::Validation("invalid agent_id".to_owned()).into());
    }
    let mut capabilities = Vec::with_capacity(req.capabilities.len());
    for cap in req.capabilities {
        if !capabilities.contains(&cap) {
            capabilities.push(cap);
        }
    }
    if capabilities.is_empty() {
        return Err(BrevityError::Validation("capabilities must not be empty".to_owned()).into());
    }

    let name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&agent_id)
        .to_owned();

    let token_id = Uuid::new_v4();
    let prefix_id = random_hex(8);
    let secret = random_hex(24);
    let raw_token = format!("brv_{prefix_id}_{secret}");
    let token_prefix = format!("brv_{prefix_id}");
    let token_hash = sha256_bytes(raw_token.as_bytes());

    let (s3_access_key, s3_secret_plain, s3_ct, s3_nonce) =
        if capabilities.contains(&Capability::DirectS3) {
            let ak = format!("brv_{}", random_hex(8));
            let sk = random_hex(24);
            let (ct, nonce) = state.config.master_key.encrypt(sk.as_bytes())?;
            (Some(ak), Some(sk), Some(ct), Some(nonce))
        } else {
            (None, None, None, None)
        };

    let scopes_json = serde_json::to_value(&req.app_scopes)
        .map_err(|e| BrevityError::Internal(format!("scope serialize failed: {e}")))?;
    let machine_scopes_json = serde_json::to_value(&req.machine_scopes)
        .map_err(|e| BrevityError::Internal(format!("machine scope serialize failed: {e}")))?;
    let cap_strings: Vec<String> = capabilities.iter().map(|c| c.to_string()).collect();

    let created_at: DateTime<Utc> = sqlx::query_scalar(
        "INSERT INTO tokens \
         (id, tenant_id, user_id, agent_id, name, token_prefix, token_hash, s3_access_key, s3_secret_ciphertext, s3_secret_nonce, app_scopes, machine_scopes, capabilities, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
         RETURNING created_at",
    )
    .bind(token_id)
    .bind(tenant.id)
    .bind(principal.user_id())
    .bind(&agent_id)
    .bind(&name)
    .bind(&token_prefix)
    .bind(token_hash.as_slice())
    .bind(&s3_access_key)
    .bind(&s3_ct)
    .bind(&s3_nonce)
    .bind(&scopes_json)
    .bind(&machine_scopes_json)
    .bind(&cap_strings)
    .bind(req.expires_at)
    .fetch_one(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("token insert failed: {e}")))?;

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(tenant.id),
            user_id: principal.user_id(),
            agent_id: Some(&agent_id),
            token_id: Some(token_id),
            app_slug: None,
            surface: "control",
            action: "token_create",
            resource: &token_prefix,
            status_code: 201,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({
                "name": name,
                "app_scopes": scopes_json,
                "machine_scopes": machine_scopes_json,
                "capabilities": cap_strings,
            }),
        },
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(CreateTokenResponse {
            token: raw_token,
            s3_access_key: s3_access_key.clone(),
            s3_secret_key: s3_secret_plain,
            metadata: TokenMetadataView {
                id: TokenId(token_id),
                tenant_id: tenant.id,
                user_id: principal.user_id(),
                agent_id,
                name,
                token_prefix,
                s3_access_key,
                app_scopes: req.app_scopes,
                machine_scopes: req.machine_scopes,
                capabilities,
                expires_at: req.expires_at,
                revoked_at: None,
                created_at,
            },
        }),
    ))
}

pub async fn list_tokens(
    State(state): State<AppState>,
    principal: Principal,
    Path(tenant_ident): Path<String>,
) -> Result<Json<Vec<TokenMetadataView>>, ApiError> {
    let tenant = resolve_tenant(&state.control_pool, &tenant_ident).await?;
    check_tenant_access(&state.control_pool, &principal, &tenant, TenantAccess::Read).await?;

    let rows = sqlx::query(
        "SELECT id, tenant_id, user_id, agent_id, name, token_prefix, s3_access_key, app_scopes, machine_scopes, capabilities, expires_at, revoked_at, created_at \
         FROM tokens \
         WHERE tenant_id = $1 \
         ORDER BY created_at DESC",
    )
    .bind(tenant.id)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("token list failed: {e}")))?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let scopes_val: serde_json::Value = row.get("app_scopes");
        let app_scopes: AppScope = serde_json::from_value(scopes_val)
            .map_err(|e| BrevityError::Internal(format!("corrupt token app_scopes: {e}")))?;
        let machine_scopes_val: serde_json::Value = row.get("machine_scopes");
        let machine_scopes: MachineScope = serde_json::from_value(machine_scopes_val)
            .map_err(|e| BrevityError::Internal(format!("corrupt token machine_scopes: {e}")))?;
        let cap_strings: Vec<String> = row.get("capabilities");
        let capabilities = cap_strings
            .iter()
            .map(|c| c.parse::<Capability>())
            .collect::<Result<Vec<_>, _>>()?;
        out.push(TokenMetadataView {
            id: TokenId(row.get("id")),
            tenant_id: row.get("tenant_id"),
            user_id: row.get("user_id"),
            agent_id: row.get("agent_id"),
            name: row.get("name"),
            token_prefix: row.get("token_prefix"),
            s3_access_key: row.get("s3_access_key"),
            app_scopes,
            machine_scopes,
            capabilities,
            expires_at: row.get("expires_at"),
            revoked_at: row.get("revoked_at"),
            created_at: row.get("created_at"),
        });
    }

    Ok(Json(out))
}

pub async fn revoke_tenant_token(
    State(state): State<AppState>,
    principal: Principal,
    Path((tenant_ident, token_id)): Path<(String, Uuid)>,
) -> Result<Json<RevokeTokenResponse>, ApiError> {
    let tenant = resolve_tenant(&state.control_pool, &tenant_ident).await?;
    check_tenant_access(
        &state.control_pool,
        &principal,
        &tenant,
        TenantAccess::MemberWrite,
    )
    .await?;
    revoke_token_inner(&state, &principal, Some(tenant.id), token_id).await
}

pub async fn revoke_token_by_id(
    State(state): State<AppState>,
    principal: Principal,
    Path(token_id): Path<Uuid>,
) -> Result<Json<RevokeTokenResponse>, ApiError> {
    let tenant_id: Option<Uuid> = sqlx::query_scalar("SELECT tenant_id FROM tokens WHERE id = $1")
        .bind(token_id)
        .fetch_optional(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("token lookup failed: {e}")))?;
    let Some(tenant_id) = tenant_id else {
        return Err(BrevityError::NotFound(format!("token '{token_id}' not found")).into());
    };
    let tenant = resolve_tenant(&state.control_pool, &tenant_id.to_string()).await?;
    check_tenant_access(
        &state.control_pool,
        &principal,
        &tenant,
        TenantAccess::MemberWrite,
    )
    .await?;
    revoke_token_inner(&state, &principal, Some(tenant.id), token_id).await
}

async fn revoke_token_inner(
    state: &AppState,
    principal: &Principal,
    tenant_id: Option<Uuid>,
    token_id: Uuid,
) -> Result<Json<RevokeTokenResponse>, ApiError> {
    let start = Instant::now();
    let row = sqlx::query(
        "UPDATE tokens \
         SET revoked_at = COALESCE(revoked_at, now()) \
         WHERE id = $1 AND ($2::uuid IS NULL OR tenant_id = $2) \
         RETURNING tenant_id, agent_id, token_prefix, token_hash, revoked_at",
    )
    .bind(token_id)
    .bind(tenant_id)
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("token revoke failed: {e}")))?
    .ok_or_else(|| BrevityError::NotFound(format!("token '{token_id}' not found")))?;

    let token_hash_vec: Vec<u8> = row.get("token_hash");
    if let Ok(hash_arr) = <[u8; 32]>::try_from(token_hash_vec.as_slice()) {
        state.token_cache.invalidate(&hash_arr).await;
    }
    state.active_pg_sessions.revoke_token(token_id);
    state.fs_handles.revoke_token(token_id);

    let resolved_tenant_id: Uuid = row.get("tenant_id");
    let agent_id: String = row.get("agent_id");
    let token_prefix: String = row.get("token_prefix");
    let revoked_at: DateTime<Utc> = row.get("revoked_at");

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(resolved_tenant_id),
            user_id: principal.user_id(),
            agent_id: Some(&agent_id),
            token_id: Some(token_id),
            app_slug: None,
            surface: "control",
            action: "token_revoke",
            resource: &token_prefix,
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({ "revoked_at": revoked_at }),
        },
    )
    .await?;

    Ok(Json(RevokeTokenResponse {
        id: TokenId(token_id),
        revoked_at,
    }))
}
