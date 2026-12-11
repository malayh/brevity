use std::collections::BTreeSet;
use std::time::Instant;

use axum::extract::{Path, Query, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use brevity_core::auth::{has_capability, AppScope, Capability};
use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, MachineSlug, MachineTag};

use crate::control::audit::{record_audit, AuditEntry};
use crate::control::auth::Principal;
use crate::control::crypto::{random_hex, sha256_bytes};
use crate::control::tenants::{check_tenant_access, resolve_tenant, TenantAccess, TenantView};
use crate::control::{ApiError, AppState};
use crate::machines::leases::{
    acquire_lease, list_leases, release_lease, AcquireLeaseRequest, LeaseView,
};
use crate::machines::MachineApiError;

#[derive(Debug, Deserialize)]
pub struct CreateJoinTokenRequest {
    pub name: String,
    #[serde(default = "default_all_apps")]
    pub app_scopes: AppScope,
    #[serde(default)]
    pub forced_tags: Vec<String>,
    #[serde(default)]
    pub ephemeral_only: bool,
    pub max_uses: Option<i32>,
    pub expires_at: Option<DateTime<Utc>>,
}

fn default_all_apps() -> AppScope {
    AppScope::All
}

#[derive(Debug, Serialize)]
pub struct JoinTokenView {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub token_prefix: String,
    pub app_scopes: AppScope,
    pub forced_tags: Vec<String>,
    pub ephemeral_only: bool,
    pub max_uses: Option<i32>,
    pub uses_count: i32,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct CreateJoinTokenResponse {
    pub token: String,
    pub metadata: JoinTokenView,
}

#[derive(Debug, Deserialize)]
pub struct EnrollMachineRequest {
    pub slug: Option<String>,
    #[serde(default)]
    pub ephemeral: bool,
    #[serde(default = "default_grace")]
    pub ephemeral_grace_secs: i32,
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub agent_version: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub app_scopes: Option<AppScope>,
}

fn default_grace() -> i32 {
    60
}

#[derive(Debug, Serialize)]
pub struct EnrollMachineResponse {
    pub machine_id: Uuid,
    pub tenant_id: Uuid,
    pub tenant_slug: String,
    pub slug: String,
    pub credential: String,
    pub app_scopes: AppScope,
    pub tags: Vec<String>,
    pub ephemeral: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct MachineView {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub slug: String,
    pub app_scopes: AppScope,
    pub tags: Vec<String>,
    pub ephemeral: bool,
    pub ephemeral_grace_secs: i32,
    pub status: String,
    pub os: String,
    pub arch: String,
    pub hostname: String,
    pub agent_version: String,
    pub offered_capabilities: Vec<String>,
    pub fs_roots: Value,
    pub services: Value,
    pub system_info: Value,
    pub last_seen_at: Option<DateTime<Utc>>,
    pub disconnected_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct MachineDetailResponse {
    #[serde(flatten)]
    pub machine: MachineView,
    pub leases: Vec<LeaseView>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ListMachinesQuery {
    pub tenant: Option<String>,
    pub status: Option<String>,
    pub tag: Option<String>,
    pub app: Option<String>,
    pub service: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct TenantWaitQuery {
    pub tenant: Option<String>,
    #[serde(default)]
    pub wait: u64,
}

#[derive(Debug, Default, Deserialize)]
pub struct ReleaseLeaseQuery {
    pub tenant: Option<String>,
    #[serde(default)]
    pub force: bool,
}

pub async fn create_join_token(
    State(state): State<AppState>,
    principal: Principal,
    Path(tenant_ident): Path<String>,
    Json(req): Json<CreateJoinTokenRequest>,
) -> Result<(StatusCode, Json<CreateJoinTokenResponse>), ApiError> {
    let start = Instant::now();
    let tenant = resolve_tenant(&state.control_pool, &tenant_ident).await?;
    check_tenant_access(
        &state.control_pool,
        &principal,
        &tenant,
        TenantAccess::MemberWrite,
    )
    .await?;

    let name = req.name.trim().to_owned();
    if name.is_empty() || name.len() > 128 {
        return Err(BrevityError::Validation("invalid join token name".to_owned()).into());
    }
    if let Some(max_uses) = req.max_uses {
        if max_uses <= 0 {
            return Err(BrevityError::Validation("max_uses must be > 0".to_owned()).into());
        }
    }
    let forced_tags = parse_tags(&req.forced_tags)?;
    let scopes_json = serde_json::to_value(&req.app_scopes)
        .map_err(|e| BrevityError::Internal(format!("scope serialize failed: {e}")))?;

    let id = Uuid::new_v4();
    let prefix_id = random_hex(8);
    let secret = random_hex(24);
    let raw_token = format!("brv_join_{prefix_id}_{secret}");
    let token_prefix = format!("brv_join_{prefix_id}");
    let token_hash = sha256_bytes(raw_token.as_bytes());

    let created_at: DateTime<Utc> = sqlx::query_scalar(
        "INSERT INTO machine_join_tokens \
         (id, tenant_id, name, token_prefix, token_hash, app_scopes, forced_tags, ephemeral_only, max_uses, expires_at, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
         RETURNING created_at",
    )
    .bind(id)
    .bind(tenant.id)
    .bind(&name)
    .bind(&token_prefix)
    .bind(token_hash.as_slice())
    .bind(&scopes_json)
    .bind(&forced_tags)
    .bind(req.ephemeral_only)
    .bind(req.max_uses)
    .bind(req.expires_at)
    .bind(principal.user_id())
    .fetch_one(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("join token insert failed: {e}")))?;

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: None,
            surface: "machine_control",
            action: "join_token_create",
            resource: &token_prefix,
            status_code: 201,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({
                "name": name,
                "ephemeral_only": req.ephemeral_only,
                "max_uses": req.max_uses,
                "app_scopes": scopes_json,
            }),
        },
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(CreateJoinTokenResponse {
            token: raw_token,
            metadata: JoinTokenView {
                id,
                tenant_id: tenant.id,
                name,
                token_prefix,
                app_scopes: req.app_scopes,
                forced_tags,
                ephemeral_only: req.ephemeral_only,
                max_uses: req.max_uses,
                uses_count: 0,
                expires_at: req.expires_at,
                revoked_at: None,
                created_at,
            },
        }),
    ))
}

pub async fn list_join_tokens(
    State(state): State<AppState>,
    principal: Principal,
    Path(tenant_ident): Path<String>,
) -> Result<Json<Vec<JoinTokenView>>, ApiError> {
    if matches!(principal, Principal::Token(_)) {
        return Err(
            BrevityError::Forbidden("runtime tokens cannot list join tokens".to_owned()).into(),
        );
    }
    let tenant = resolve_tenant(&state.control_pool, &tenant_ident).await?;
    check_tenant_access(&state.control_pool, &principal, &tenant, TenantAccess::Read).await?;

    let rows = sqlx::query(
        "SELECT id, tenant_id, name, token_prefix, app_scopes, forced_tags, ephemeral_only, max_uses, uses_count, expires_at, revoked_at, created_at \
         FROM machine_join_tokens \
         WHERE tenant_id = $1 \
         ORDER BY created_at DESC",
    )
    .bind(tenant.id)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("list join tokens failed: {e}")))?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let scopes_val: Value = row.get("app_scopes");
        let app_scopes: AppScope = serde_json::from_value(scopes_val)
            .map_err(|e| BrevityError::Internal(format!("corrupt join token app_scopes: {e}")))?;
        out.push(JoinTokenView {
            id: row.get("id"),
            tenant_id: row.get("tenant_id"),
            name: row.get("name"),
            token_prefix: row.get("token_prefix"),
            app_scopes,
            forced_tags: row.get("forced_tags"),
            ephemeral_only: row.get("ephemeral_only"),
            max_uses: row.get("max_uses"),
            uses_count: row.get("uses_count"),
            expires_at: row.get("expires_at"),
            revoked_at: row.get("revoked_at"),
            created_at: row.get("created_at"),
        });
    }
    Ok(Json(out))
}

pub async fn revoke_join_token(
    State(state): State<AppState>,
    principal: Principal,
    Path((tenant_ident, id)): Path<(String, Uuid)>,
) -> Result<Json<Value>, ApiError> {
    let start = Instant::now();
    let tenant = resolve_tenant(&state.control_pool, &tenant_ident).await?;
    check_tenant_access(
        &state.control_pool,
        &principal,
        &tenant,
        TenantAccess::MemberWrite,
    )
    .await?;

    let row = sqlx::query(
        "UPDATE machine_join_tokens \
         SET revoked_at = COALESCE(revoked_at, now()) \
         WHERE id = $1 AND tenant_id = $2 \
         RETURNING token_prefix, revoked_at",
    )
    .bind(id)
    .bind(tenant.id)
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("join token revoke failed: {e}")))?
    .ok_or_else(|| BrevityError::NotFound(format!("join token '{id}' not found")))?;

    let token_prefix: String = row.get("token_prefix");
    let revoked_at: DateTime<Utc> = row.get("revoked_at");

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: None,
            surface: "machine_control",
            action: "join_token_revoke",
            resource: &token_prefix,
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({ "id": id, "revoked_at": revoked_at }),
        },
    )
    .await?;

    Ok(Json(json!({ "id": id, "revoked_at": revoked_at })))
}

pub async fn enroll_machine(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<EnrollMachineRequest>,
) -> Result<(StatusCode, Json<EnrollMachineResponse>), ApiError> {
    let start = Instant::now();
    let auth = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| BrevityError::Unauthorized("missing authorization header".to_owned()))?;
    let bearer = auth
        .strip_prefix("Bearer ")
        .ok_or_else(|| BrevityError::Unauthorized("expected Bearer join token".to_owned()))?
        .trim();
    if !bearer.starts_with("brv_join_") {
        return Err(BrevityError::Unauthorized("join token brv_join_ required".to_owned()).into());
    }
    if !(0..=3600).contains(&req.ephemeral_grace_secs) {
        return Err(
            BrevityError::Validation("ephemeral_grace_secs must be 0..=3600".to_owned()).into(),
        );
    }

    let req_tags = parse_tags(&req.tags)?;
    let token_hash = sha256_bytes(bearer.as_bytes());

    let mut tx = state
        .control_pool
        .begin()
        .await
        .map_err(|e| BrevityError::Internal(format!("enroll tx begin failed: {e}")))?;

    let row = sqlx::query(
        "SELECT jt.id, jt.tenant_id, t.slug AS tenant_slug, jt.app_scopes, jt.forced_tags, \
                jt.ephemeral_only, jt.max_uses, jt.uses_count, jt.expires_at, jt.revoked_at, jt.created_by \
         FROM machine_join_tokens jt \
         JOIN tenants t ON t.id = jt.tenant_id \
         WHERE jt.token_hash = $1 AND t.status = 'active' \
         FOR UPDATE OF jt",
    )
    .bind(token_hash.as_slice())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| BrevityError::Internal(format!("join token lookup failed: {e}")))?
    .ok_or_else(|| BrevityError::Unauthorized("invalid join token".to_owned()))?;

    let join_token_id: Uuid = row.get("id");
    let tenant_id: Uuid = row.get("tenant_id");
    let tenant_slug: String = row.get("tenant_slug");
    let revoked_at: Option<DateTime<Utc>> = row.get("revoked_at");
    let expires_at: Option<DateTime<Utc>> = row.get("expires_at");
    let max_uses: Option<i32> = row.get("max_uses");
    let uses_count: i32 = row.get("uses_count");
    let ephemeral_only: bool = row.get("ephemeral_only");
    let created_by: Option<Uuid> = row.get("created_by");

    if revoked_at.is_some() {
        return Err(BrevityError::Unauthorized("join token revoked".to_owned()).into());
    }
    if expires_at.is_some_and(|exp| exp <= Utc::now()) {
        return Err(BrevityError::Unauthorized("join token expired".to_owned()).into());
    }
    if max_uses.is_some_and(|max| uses_count >= max) {
        return Err(BrevityError::Forbidden("join token max_uses exceeded".to_owned()).into());
    }
    if ephemeral_only && !req.ephemeral {
        return Err(BrevityError::Forbidden(
            "join token only allows ephemeral machines".to_owned(),
        )
        .into());
    }

    let token_app_scopes: AppScope = serde_json::from_value(row.get("app_scopes"))
        .map_err(|e| BrevityError::Internal(format!("corrupt join token app_scopes: {e}")))?;
    let effective_app_scopes = match req.app_scopes {
        Some(requested) => {
            if !requested.is_subset_of(&token_app_scopes) {
                return Err(BrevityError::Forbidden(
                    "requested app_scopes exceed join token app_scopes".to_owned(),
                )
                .into());
            }
            requested
        }
        None => token_app_scopes,
    };

    let forced_tags: Vec<String> = row.get("forced_tags");
    let mut tag_set = BTreeSet::new();
    for t in forced_tags.into_iter().chain(req_tags) {
        tag_set.insert(t);
    }
    let final_tags: Vec<String> = tag_set.into_iter().take(16).collect();

    let requested_slug = match req.slug.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => MachineSlug::parse(raw)?,
        None if req.ephemeral => {
            let suffix = random_hex(3);
            MachineSlug::parse(&format!("machine-{suffix}"))?
        }
        None => {
            return Err(BrevityError::Validation(
                "slug is required for persistent machines".to_owned(),
            )
            .into())
        }
    };

    let final_slug = if req.ephemeral {
        let collision: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM machines WHERE tenant_id = $1 AND slug = $2")
                .bind(tenant_id)
                .bind(requested_slug.as_str())
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| BrevityError::Internal(format!("slug check failed: {e}")))?;
        if collision.is_some() {
            let base = requested_slug.as_str();
            let trimmed_base =
                if base.len() > 25 { &base[..25] } else { base }.trim_end_matches('-');
            let suffixed = format!("{trimmed_base}-{}", random_hex(3));
            MachineSlug::parse(&suffixed)?
        } else {
            requested_slug
        }
    } else {
        requested_slug
    };

    let machine_id = Uuid::new_v4();
    let cred_id = random_hex(8);
    let cred_secret = random_hex(24);
    let raw_cred = format!("brv_mach_{cred_id}_{cred_secret}");
    let cred_prefix = format!("brv_mach_{cred_id}");
    let cred_hash = sha256_bytes(raw_cred.as_bytes());
    let scopes_json = serde_json::to_value(&effective_app_scopes)
        .map_err(|e| BrevityError::Internal(format!("scope serialize failed: {e}")))?;

    sqlx::query(
        "INSERT INTO machines \
         (id, tenant_id, slug, credential_prefix, credential_hash, app_scopes, tags, ephemeral, ephemeral_grace_secs, status, os, arch, hostname, agent_version, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'offline', $10, $11, $12, $13, $14)",
    )
    .bind(machine_id)
    .bind(tenant_id)
    .bind(final_slug.as_str())
    .bind(&cred_prefix)
    .bind(cred_hash.as_slice())
    .bind(&scopes_json)
    .bind(&final_tags)
    .bind(req.ephemeral)
    .bind(req.ephemeral_grace_secs)
    .bind(req.os.trim())
    .bind(req.arch.trim())
    .bind(req.hostname.trim())
    .bind(req.agent_version.trim())
    .bind(created_by)
    .execute(&mut *tx)
    .await
    .map_err(|err| {
        if let sqlx::Error::Database(ref db_err) = err {
            if db_err.code().as_deref() == Some("23505") {
                return ApiError::from(BrevityError::Conflict(format!(
                    "machine '{}' already exists in tenant '{}'",
                    final_slug, tenant_slug
                )));
            }
        }
        ApiError::from(BrevityError::Internal(format!("machine insert failed: {err}")))
    })?;

    sqlx::query("UPDATE machine_join_tokens SET uses_count = uses_count + 1 WHERE id = $1")
        .bind(join_token_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| BrevityError::Internal(format!("join token increment failed: {e}")))?;

    tx.commit()
        .await
        .map_err(|e| BrevityError::Internal(format!("enroll tx commit failed: {e}")))?;

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(tenant_id),
            user_id: created_by,
            agent_id: Some(final_slug.as_str()),
            token_id: Some(join_token_id),
            app_slug: None,
            surface: "machine_control",
            action: "machine_enroll",
            resource: final_slug.as_str(),
            status_code: 201,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({
                "machine_id": machine_id,
                "ephemeral": req.ephemeral,
                "tags": final_tags,
            }),
        },
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(EnrollMachineResponse {
            machine_id,
            tenant_id,
            tenant_slug,
            slug: final_slug.as_str().to_owned(),
            credential: raw_cred,
            app_scopes: effective_app_scopes,
            tags: final_tags,
            ephemeral: req.ephemeral,
        }),
    ))
}

pub async fn list_machines(
    State(state): State<AppState>,
    principal: Principal,
    Query(query): Query<ListMachinesQuery>,
) -> Result<Json<Vec<MachineView>>, MachineApiError> {
    let tenant = resolve_request_tenant(&state, &principal, query.tenant.as_deref()).await?;
    if let Principal::Token(ref tok) = principal {
        if !has_capability(&tok.capabilities, Capability::MachineRead) {
            return Err(
                BrevityError::Forbidden("machine:read capability required".to_owned()).into(),
            );
        }
    }

    let rows = sqlx::query(
        "SELECT id, tenant_id, slug, app_scopes, tags, ephemeral, ephemeral_grace_secs, status, os, arch, hostname, agent_version, offered_capabilities, fs_roots, services, system_info, last_seen_at, disconnected_at, created_at \
         FROM machines \
         WHERE tenant_id = $1 AND status != 'revoked' \
         ORDER BY slug ASC",
    )
    .bind(tenant.id)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("list machines failed: {e}")))?;

    let app_filter = match query
        .app
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(AppSlug::parse(raw)?),
        None => None,
    };

    let mut out = Vec::new();
    for row in rows {
        let view = row_to_machine_view(&row)?;
        if let Principal::Token(ref tok) = principal {
            let slug = MachineSlug::parse(&view.slug)?;
            if !tok
                .machine_scopes
                .allows(&tok.app_scopes, &slug, &view.app_scopes, &view.tags)
            {
                continue;
            }
        }
        if let Some(ref st) = query.status {
            if view.status != st.as_str() {
                continue;
            }
        }
        if let Some(ref tag) = query.tag {
            if !view.tags.iter().any(|t| t == tag) {
                continue;
            }
        }
        if let Some(ref app) = app_filter {
            if !view.app_scopes.allows(app) {
                continue;
            }
        }
        if let Some(ref svc) = query.service {
            let has_svc = view
                .services
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .any(|item| item.get("name").and_then(|v| v.as_str()) == Some(svc.as_str()))
                })
                .unwrap_or(false);
            if !has_svc {
                continue;
            }
        }
        out.push(view);
    }

    Ok(Json(out))
}

pub async fn get_machine(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<TenantWaitQuery>,
) -> Result<Json<MachineDetailResponse>, MachineApiError> {
    let (_, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineRead,
    )
    .await?;
    let leases = list_leases(&state.control_pool, machine.id).await?;
    Ok(Json(MachineDetailResponse { machine, leases }))
}

pub async fn ping_machine(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<TenantWaitQuery>,
) -> Result<Json<Value>, MachineApiError> {
    let start = Instant::now();
    let (_, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineRead,
    )
    .await?;

    let Some(_session) = state.machines.wait_online(machine.id, query.wait).await else {
        return Err(MachineApiError::Offline {
            machine: machine.slug,
            last_seen_at: machine.last_seen_at,
        });
    };

    Ok(Json(json!({
        "status": "online",
        "machine": machine.slug,
        "latency_ms": start.elapsed().as_millis() as u64,
    })))
}

pub async fn delete_machine(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<TenantWaitQuery>,
) -> Result<Json<Value>, MachineApiError> {
    let start = Instant::now();
    let tenant = resolve_request_tenant(&state, &principal, query.tenant.as_deref()).await?;
    check_tenant_access(
        &state.control_pool,
        &principal,
        &tenant,
        TenantAccess::MemberWrite,
    )
    .await?;

    let slug = MachineSlug::parse(&machine_slug)?;
    let row = sqlx::query("SELECT id, created_by FROM machines WHERE tenant_id = $1 AND slug = $2")
        .bind(tenant.id)
        .bind(slug.as_str())
        .fetch_optional(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("machine lookup failed: {e}")))?
        .ok_or_else(|| BrevityError::NotFound(format!("machine '{slug}' not found")))?;

    let machine_id: Uuid = row.get("id");
    let created_by: Option<Uuid> = row.get("created_by");

    let is_owner = is_tenant_owner_or_root(&state, &principal, &tenant).await?;
    if !is_owner && created_by != principal.user_id() {
        return Err(BrevityError::Forbidden(
            "only tenant owner or enrolling member can revoke this machine".to_owned(),
        )
        .into());
    }

    state
        .machines
        .disconnect(machine_id, "machine revoked by operator");

    sqlx::query("DELETE FROM machines WHERE id = $1")
        .bind(machine_id)
        .execute(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("machine delete failed: {e}")))?;

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: None,
            surface: "machine_control",
            action: "machine_revoke",
            resource: slug.as_str(),
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({ "machine_id": machine_id }),
        },
    )
    .await?;

    Ok(Json(
        json!({ "revoked": slug.as_str(), "machine_id": machine_id }),
    ))
}

pub async fn acquire_machine_lease(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<TenantWaitQuery>,
    Json(req): Json<AcquireLeaseRequest>,
) -> Result<(StatusCode, Json<LeaseView>), MachineApiError> {
    let start = Instant::now();
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineLease,
    )
    .await?;

    let lease = acquire_lease(
        &state.control_pool,
        machine.id,
        &principal,
        &req.surface,
        req.ttl_secs,
        &req.reason,
    )
    .await?;

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: None,
            surface: "machine_control",
            action: "machine_lease_acquire",
            resource: &machine.slug,
            status_code: 201,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({
                "surface": lease.surface,
                "expires_at": lease.expires_at,
            }),
        },
    )
    .await?;

    Ok((StatusCode::CREATED, Json(lease)))
}

pub async fn list_machine_leases(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<TenantWaitQuery>,
) -> Result<Json<Vec<LeaseView>>, MachineApiError> {
    let (_, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineRead,
    )
    .await?;
    let leases = list_leases(&state.control_pool, machine.id).await?;
    Ok(Json(leases))
}

pub async fn release_machine_lease(
    State(state): State<AppState>,
    principal: Principal,
    Path((machine_slug, surface)): Path<(String, String)>,
    Query(query): Query<ReleaseLeaseQuery>,
) -> Result<StatusCode, MachineApiError> {
    let start = Instant::now();
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineLease,
    )
    .await?;
    let can_force = is_tenant_owner_or_root(&state, &principal, &tenant).await?;

    release_lease(
        &state.control_pool,
        machine.id,
        &principal,
        can_force,
        &surface,
        query.force,
    )
    .await?;

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: None,
            surface: "machine_control",
            action: "machine_lease_release",
            resource: &machine.slug,
            status_code: 204,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({ "surface": surface, "force": query.force }),
        },
    )
    .await?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn resolve_machine_access(
    state: &AppState,
    principal: &Principal,
    tenant_query: Option<&str>,
    machine_slug_raw: &str,
    required_cap: Capability,
) -> Result<(TenantView, MachineView), MachineApiError> {
    let tenant = resolve_request_tenant(state, principal, tenant_query).await?;
    let slug = MachineSlug::parse(machine_slug_raw)?;

    if let Principal::Token(tok) = principal {
        if !has_capability(&tok.capabilities, required_cap) {
            return Err(
                BrevityError::Forbidden(format!("{required_cap} capability required")).into(),
            );
        }
    }

    let row = sqlx::query(
        "SELECT id, tenant_id, slug, app_scopes, tags, ephemeral, ephemeral_grace_secs, status, os, arch, hostname, agent_version, offered_capabilities, fs_roots, services, system_info, last_seen_at, disconnected_at, created_at \
         FROM machines \
         WHERE tenant_id = $1 AND slug = $2 AND status != 'revoked'",
    )
    .bind(tenant.id)
    .bind(slug.as_str())
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("machine lookup failed: {e}")))?
    .ok_or_else(|| BrevityError::NotFound(format!("machine '{slug}' not found")))?;

    let view = row_to_machine_view(&row)?;
    if let Principal::Token(tok) = principal {
        if !tok
            .machine_scopes
            .allows(&tok.app_scopes, &slug, &view.app_scopes, &view.tags)
        {
            return Err(BrevityError::Forbidden(format!(
                "machine '{slug}' is outside token machine_scopes"
            ))
            .into());
        }
    }

    Ok((tenant, view))
}

async fn resolve_request_tenant(
    state: &AppState,
    principal: &Principal,
    tenant_query: Option<&str>,
) -> Result<TenantView, BrevityError> {
    match principal {
        Principal::Token(tok) => {
            let tenant = resolve_tenant(&state.control_pool, &tok.tenant_id.to_string()).await?;
            if let Some(q) = tenant_query {
                if q != tenant.slug && q != tenant.uid && q != tenant.id.to_string() {
                    return Err(BrevityError::Forbidden(
                        "token does not belong to target tenant".to_owned(),
                    ));
                }
            }
            Ok(tenant)
        }
        Principal::User { .. } | Principal::RootAdmin { .. } => {
            let ident = tenant_query.ok_or_else(|| {
                BrevityError::Validation("tenant query parameter is required".to_owned())
            })?;
            let tenant = resolve_tenant(&state.control_pool, ident).await?;
            check_tenant_access(&state.control_pool, principal, &tenant, TenantAccess::Read)
                .await?;
            Ok(tenant)
        }
    }
}

async fn is_tenant_owner_or_root(
    state: &AppState,
    principal: &Principal,
    tenant: &TenantView,
) -> Result<bool, BrevityError> {
    match principal {
        Principal::RootAdmin { .. } => Ok(true),
        Principal::Token(_) => Ok(false),
        Principal::User { user_id, .. } => {
            let role: Option<String> = sqlx::query_scalar(
                "SELECT role FROM tenant_memberships WHERE tenant_id = $1 AND user_id = $2",
            )
            .bind(tenant.id)
            .bind(user_id)
            .fetch_optional(&state.control_pool)
            .await
            .map_err(|e| BrevityError::Internal(format!("membership lookup failed: {e}")))?;
            Ok(role.as_deref() == Some("owner"))
        }
    }
}

fn parse_tags(raw: &[String]) -> Result<Vec<String>, BrevityError> {
    if raw.len() > 16 {
        return Err(BrevityError::Validation(
            "at most 16 tags are allowed".to_owned(),
        ));
    }
    let mut set = BTreeSet::new();
    for item in raw {
        let tag = MachineTag::parse(item.trim())?;
        set.insert(tag.as_str().to_owned());
    }
    Ok(set.into_iter().collect())
}

fn row_to_machine_view(row: &sqlx::postgres::PgRow) -> Result<MachineView, BrevityError> {
    let scopes_val: Value = row.get("app_scopes");
    let app_scopes: AppScope = serde_json::from_value(scopes_val)
        .map_err(|e| BrevityError::Internal(format!("corrupt machine app_scopes: {e}")))?;
    Ok(MachineView {
        id: row.get("id"),
        tenant_id: row.get("tenant_id"),
        slug: row.get("slug"),
        app_scopes,
        tags: row.get("tags"),
        ephemeral: row.get("ephemeral"),
        ephemeral_grace_secs: row.get("ephemeral_grace_secs"),
        status: row.get("status"),
        os: row.get("os"),
        arch: row.get("arch"),
        hostname: row.get("hostname"),
        agent_version: row.get("agent_version"),
        offered_capabilities: row.get("offered_capabilities"),
        fs_roots: row.get("fs_roots"),
        services: row.get("services"),
        system_info: row.get("system_info"),
        last_seen_at: row.get("last_seen_at"),
        disconnected_at: row.get("disconnected_at"),
        created_at: row.get("created_at"),
    })
}
