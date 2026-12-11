use std::time::Instant;

use axum::extract::{FromRequestParts, Path, State};
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

use brevity_core::auth::{AppScope, Capability, MachineScope};
use brevity_core::error::BrevityError;

use crate::control::audit::{record_audit, AuditEntry};
use crate::control::crypto::{
    constant_time_eq, hash_password, random_hex, sha256_bytes, verify_password,
};
use crate::control::{ApiError, AppState};

#[derive(Debug, Clone)]
pub struct CachedToken {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub user_id: Option<Uuid>,
    pub agent_id: String,
    pub app_scopes: AppScope,
    pub machine_scopes: MachineScope,
    pub capabilities: Vec<Capability>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub enum Principal {
    RootAdmin { user_id: Option<Uuid> },
    User { user_id: Uuid, email: String },
    Token(CachedToken),
}

impl Principal {
    pub fn user_id(&self) -> Option<Uuid> {
        match self {
            Self::RootAdmin { user_id } => *user_id,
            Self::User { user_id, .. } => Some(*user_id),
            Self::Token(t) => t.user_id,
        }
    }

    pub fn agent_id(&self) -> Option<&str> {
        match self {
            Self::Token(t) => Some(&t.agent_id),
            _ => None,
        }
    }

    pub fn token_id(&self) -> Option<Uuid> {
        match self {
            Self::Token(t) => Some(t.id),
            _ => None,
        }
    }

    pub fn is_root_admin(&self) -> bool {
        matches!(self, Self::RootAdmin { .. })
    }
}

impl FromRequestParts<AppState> for Principal {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| BrevityError::Unauthorized("missing authorization header".to_owned()))?;
        let bearer = header
            .strip_prefix("Bearer ")
            .ok_or_else(|| BrevityError::Unauthorized("expected Bearer token".to_owned()))?
            .trim();
        if bearer.is_empty() {
            return Err(BrevityError::Unauthorized("empty bearer token".to_owned()).into());
        }

        authenticate_bearer(state, bearer).await.map_err(Into::into)
    }
}

pub async fn authenticate_bearer(
    state: &AppState,
    bearer: &str,
) -> Result<Principal, BrevityError> {
    if constant_time_eq(bearer, &state.config.root_key) {
        return Ok(Principal::RootAdmin { user_id: None });
    }

    if bearer.starts_with("brv_join_") || bearer.starts_with("brv_mach_") {
        return Err(BrevityError::Forbidden(
            "machine credentials cannot access user or agent endpoints".to_owned(),
        ));
    }

    if bearer.starts_with("brv_pat_") {
        return resolve_user_token(state, bearer).await;
    }

    if bearer.starts_with("brv_") {
        let cached = resolve_bearer_token(state, bearer).await?;
        return Ok(Principal::Token(cached));
    }

    let claims = state.config.master_key.verify_jwt(bearer)?;
    if claims.is_root_admin {
        Ok(Principal::RootAdmin {
            user_id: Some(claims.sub),
        })
    } else {
        Ok(Principal::User {
            user_id: claims.sub,
            email: claims.email,
        })
    }
}

pub async fn resolve_user_token(state: &AppState, bearer: &str) -> Result<Principal, BrevityError> {
    resolve_user_token_with_id(state, bearer)
        .await
        .map(|(p, _)| p)
}

pub async fn resolve_user_token_with_id(
    state: &AppState,
    bearer: &str,
) -> Result<(Principal, Uuid), BrevityError> {
    let hash = sha256_bytes(bearer.as_bytes());
    let row = sqlx::query(
        "SELECT ut.id AS pat_id, u.id, u.email, u.is_root_admin \
         FROM user_tokens ut \
         JOIN users u ON u.id = ut.user_id \
         WHERE ut.token_hash = $1 \
           AND ut.revoked_at IS NULL \
           AND (ut.expires_at IS NULL OR ut.expires_at > now())",
    )
    .bind(hash.as_slice())
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("user token lookup failed: {e}")))?
    .ok_or_else(|| BrevityError::Unauthorized("invalid or revoked user token".to_owned()))?;

    let pat_id: Uuid = row.get("pat_id");
    let user_id: Uuid = row.get("id");
    let email: String = row.get("email");
    let is_root_admin: bool = row.get("is_root_admin");
    let principal = if is_root_admin {
        Principal::RootAdmin {
            user_id: Some(user_id),
        }
    } else {
        Principal::User { user_id, email }
    };
    Ok((principal, pat_id))
}

#[derive(Debug, Clone)]
pub struct OptionalPrincipal(pub Option<Principal>);

impl FromRequestParts<AppState> for OptionalPrincipal {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if !parts.headers.contains_key(AUTHORIZATION) {
            return Ok(Self(None));
        }
        let principal = Principal::from_request_parts(parts, state).await?;
        Ok(Self(Some(principal)))
    }
}

pub async fn resolve_bearer_token(
    state: &AppState,
    bearer: &str,
) -> Result<CachedToken, BrevityError> {
    let hash = sha256_bytes(bearer.as_bytes());
    if let Some(cached) = state.token_cache.get(&hash).await {
        if cached.expires_at.is_some_and(|exp| exp <= Utc::now()) {
            state.token_cache.invalidate(&hash).await;
            return Err(BrevityError::Unauthorized("token expired".to_owned()));
        }
        return Ok(cached);
    }
    let row = sqlx::query(
        "SELECT tk.id, tk.tenant_id, tk.user_id, tk.agent_id, tk.app_scopes, tk.machine_scopes, tk.capabilities, tk.expires_at \
         FROM tokens tk \
         JOIN tenants te ON te.id = tk.tenant_id \
         WHERE tk.token_hash = $1 \
           AND te.status = 'active' \
           AND tk.revoked_at IS NULL \
           AND (tk.expires_at IS NULL OR tk.expires_at > now())",
    )
    .bind(hash.as_slice())
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("token lookup failed: {e}")))?
    .ok_or_else(|| BrevityError::Unauthorized("invalid or revoked token".to_owned()))?;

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

    let cached = CachedToken {
        id: row.get("id"),
        tenant_id: row.get("tenant_id"),
        user_id: row.get("user_id"),
        agent_id: row.get("agent_id"),
        app_scopes,
        machine_scopes,
        capabilities,
        expires_at: row.get("expires_at"),
    };
    state.token_cache.insert(hash, cached.clone()).await;
    Ok(cached)
}

#[derive(Debug, Deserialize)]
pub struct BootstrapAdminRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct UserView {
    pub id: Uuid,
    pub email: String,
    pub is_root_admin: bool,
}

#[derive(Debug, Serialize)]
pub struct AuthResponse {
    pub token: String,
    pub user: UserView,
}

#[derive(Debug, Serialize)]
pub struct MeTenantView {
    pub id: Uuid,
    pub uid: String,
    pub slug: String,
    pub role: String,
    pub status: String,
}

#[derive(Debug, Serialize)]
pub struct MeResponse {
    pub user: UserView,
    pub tenants: Vec<MeTenantView>,
}

pub async fn bootstrap_admin(
    State(state): State<AppState>,
    principal: Principal,
    Json(req): Json<BootstrapAdminRequest>,
) -> Result<Json<AuthResponse>, ApiError> {
    let start = Instant::now();
    if !principal.is_root_admin() {
        return Err(BrevityError::Forbidden("root admin key required".to_owned()).into());
    }
    let email = normalize_email(&req.email)?;
    let pw_hash = hash_password(&req.password)?;
    let user_id = Uuid::new_v4();

    sqlx::query(
        "INSERT INTO users (id, email, password_hash, is_root_admin) VALUES ($1, $2, $3, true)",
    )
    .bind(user_id)
    .bind(&email)
    .bind(&pw_hash)
    .execute(&state.control_pool)
    .await
    .map_err(map_unique_user_err)?;

    let jwt = state.config.master_key.issue_jwt(user_id, &email, true)?;
    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: None,
            user_id: Some(user_id),
            agent_id: None,
            token_id: None,
            app_slug: None,
            surface: "control",
            action: "bootstrap_admin",
            resource: &email,
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({ "user_id": user_id }),
        },
    )
    .await?;

    Ok(Json(AuthResponse {
        token: jwt,
        user: UserView {
            id: user_id,
            email,
            is_root_admin: true,
        },
    }))
}

pub async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<AuthResponse>, ApiError> {
    let start = Instant::now();
    let email = normalize_email(&req.email)?;
    let row =
        sqlx::query("SELECT id, email, password_hash, is_root_admin FROM users WHERE email = $1")
            .bind(&email)
            .fetch_optional(&state.control_pool)
            .await
            .map_err(|e| BrevityError::Internal(format!("user lookup failed: {e}")))?
            .ok_or_else(|| BrevityError::Unauthorized("invalid email or password".to_owned()))?;

    let password_hash: String = row.get("password_hash");
    if !verify_password(&req.password, &password_hash) {
        return Err(BrevityError::Unauthorized("invalid email or password".to_owned()).into());
    }

    let user_id: Uuid = row.get("id");
    let is_root_admin: bool = row.get("is_root_admin");
    let jwt = state
        .config
        .master_key
        .issue_jwt(user_id, &email, is_root_admin)?;

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: None,
            user_id: Some(user_id),
            agent_id: None,
            token_id: None,
            app_slug: None,
            surface: "control",
            action: "login",
            resource: &email,
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({}),
        },
    )
    .await?;

    Ok(Json(AuthResponse {
        token: jwt,
        user: UserView {
            id: user_id,
            email,
            is_root_admin,
        },
    }))
}

pub async fn me(
    State(state): State<AppState>,
    principal: Principal,
) -> Result<Json<MeResponse>, ApiError> {
    let user_id = match principal {
        Principal::User { user_id, .. } => user_id,
        Principal::RootAdmin {
            user_id: Some(user_id),
        } => user_id,
        Principal::RootAdmin { user_id: None } | Principal::Token(_) => {
            return Err(BrevityError::Forbidden("user session token required".to_owned()).into());
        }
    };

    let user_row = sqlx::query("SELECT id, email, is_root_admin FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("user lookup failed: {e}")))?
        .ok_or_else(|| BrevityError::Unauthorized("user not found".to_owned()))?;

    let tenant_rows = sqlx::query(
        "SELECT t.id, t.uid, t.slug, m.role, t.status \
         FROM tenant_memberships m \
         JOIN tenants t ON t.id = m.tenant_id \
         WHERE m.user_id = $1 AND t.status = 'active' \
         ORDER BY t.slug ASC",
    )
    .bind(user_id)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("memberships lookup failed: {e}")))?;

    let tenants = tenant_rows
        .into_iter()
        .map(|r| MeTenantView {
            id: r.get("id"),
            uid: r.get("uid"),
            slug: r.get("slug"),
            role: r.get("role"),
            status: r.get("status"),
        })
        .collect();

    Ok(Json(MeResponse {
        user: UserView {
            id: user_row.get("id"),
            email: user_row.get("email"),
            is_root_admin: user_row.get("is_root_admin"),
        },
        tenants,
    }))
}

#[derive(Debug, Deserialize)]
pub struct CreateUserTokenRequest {
    pub name: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct UserTokenView {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub token_prefix: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct CreateUserTokenResponse {
    pub token: String,
    pub metadata: UserTokenView,
}

#[derive(Debug, Serialize)]
pub struct RevokeUserTokenResponse {
    pub id: Uuid,
    pub revoked_at: DateTime<Utc>,
}

fn require_user_id(principal: &Principal) -> Result<Uuid, BrevityError> {
    match principal {
        Principal::User { user_id, .. } => Ok(*user_id),
        Principal::RootAdmin {
            user_id: Some(user_id),
        } => Ok(*user_id),
        Principal::RootAdmin { user_id: None } | Principal::Token(_) => Err(
            BrevityError::Forbidden("user session token required".to_owned()),
        ),
    }
}

pub async fn create_user_token(
    State(state): State<AppState>,
    principal: Principal,
    Json(req): Json<CreateUserTokenRequest>,
) -> Result<(StatusCode, Json<CreateUserTokenResponse>), ApiError> {
    let start = Instant::now();
    let user_id = require_user_id(&principal)?;
    let name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("cli")
        .to_owned();
    if name.len() > 128 {
        return Err(BrevityError::Validation("invalid token name".to_owned()).into());
    }

    let prefix = format!("brv_pat_{}", random_hex(4));
    let secret = random_hex(24);
    let raw_token = format!("{prefix}_{secret}");
    let token_hash = sha256_bytes(raw_token.as_bytes());
    let token_id = Uuid::new_v4();

    let created_at: DateTime<Utc> = sqlx::query_scalar(
        "INSERT INTO user_tokens (id, user_id, name, token_prefix, token_hash, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING created_at",
    )
    .bind(token_id)
    .bind(user_id)
    .bind(&name)
    .bind(&prefix)
    .bind(token_hash.as_slice())
    .bind(req.expires_at)
    .fetch_one(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("insert user token failed: {e}")))?;

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: None,
            user_id: Some(user_id),
            agent_id: None,
            token_id: Some(token_id),
            app_slug: None,
            surface: "control",
            action: "user_token_create",
            resource: &name,
            status_code: 201,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({ "prefix": prefix }),
        },
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(CreateUserTokenResponse {
            token: raw_token,
            metadata: UserTokenView {
                id: token_id,
                user_id,
                name,
                token_prefix: prefix,
                expires_at: req.expires_at,
                revoked_at: None,
                created_at,
            },
        }),
    ))
}

pub async fn list_user_tokens(
    State(state): State<AppState>,
    principal: Principal,
) -> Result<Json<Vec<UserTokenView>>, ApiError> {
    let user_id = require_user_id(&principal)?;
    let rows = sqlx::query(
        "SELECT id, user_id, name, token_prefix, expires_at, revoked_at, created_at \
         FROM user_tokens WHERE user_id = $1 ORDER BY created_at DESC",
    )
    .bind(user_id)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("list user tokens failed: {e}")))?;

    let out = rows
        .into_iter()
        .map(|r| UserTokenView {
            id: r.get("id"),
            user_id: r.get("user_id"),
            name: r.get("name"),
            token_prefix: r.get("token_prefix"),
            expires_at: r.get("expires_at"),
            revoked_at: r.get("revoked_at"),
            created_at: r.get("created_at"),
        })
        .collect();
    Ok(Json(out))
}

pub async fn revoke_user_token(
    State(state): State<AppState>,
    principal: Principal,
    Path(token_id): Path<Uuid>,
) -> Result<Json<RevokeUserTokenResponse>, ApiError> {
    let start = Instant::now();
    let user_id = require_user_id(&principal)?;
    let revoked_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        "UPDATE user_tokens SET revoked_at = now() \
         WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL \
         RETURNING revoked_at",
    )
    .bind(token_id)
    .bind(user_id)
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("revoke user token failed: {e}")))?;

    let Some(revoked_at) = revoked_at else {
        return Err(
            BrevityError::NotFound("user token not found or already revoked".to_owned()).into(),
        );
    };

    state.fs_handles.revoke_token(token_id);

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: None,
            user_id: Some(user_id),
            agent_id: None,
            token_id: Some(token_id),
            app_slug: None,
            surface: "control",
            action: "user_token_revoke",
            resource: &token_id.to_string(),
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({}),
        },
    )
    .await?;

    Ok(Json(RevokeUserTokenResponse {
        id: token_id,
        revoked_at,
    }))
}

pub fn normalize_email(raw: &str) -> Result<String, BrevityError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() || !trimmed.contains('@') || trimmed.len() > 254 {
        return Err(BrevityError::Validation(format!("invalid email '{raw}'")));
    }
    Ok(trimmed)
}

pub fn map_unique_user_err(err: sqlx::Error) -> ApiError {
    if let sqlx::Error::Database(ref db_err) = err {
        if db_err.code().as_deref() == Some("23505") {
            return BrevityError::Conflict("user email already exists".to_owned()).into();
        }
    }
    BrevityError::Internal(format!("database error: {err}")).into()
}
