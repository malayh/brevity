use std::str::FromStr;
use std::time::Instant;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::postgres::PgConnectOptions;
use sqlx::{Connection, Executor, PgConnection, PgPool, Row};
use uuid::Uuid;

use brevity_core::error::BrevityError;
use brevity_core::ids::{TenantSlug, TenantUid};

use crate::config::ensure_dir_0700;
use crate::control::audit::{record_audit, AuditEntry};
use crate::control::auth::{map_unique_user_err, normalize_email, Principal};
use crate::control::crypto::{hash_password, random_hex};
use crate::control::{ApiError, AppState};

#[derive(Debug, Clone, Serialize)]
pub struct TenantView {
    pub id: Uuid,
    pub uid: String,
    pub slug: String,
    pub pg_db_name: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TenantAccess {
    Read,
    MemberWrite,
    OwnerWrite,
}

#[derive(Debug, Deserialize)]
pub struct CreateTenantRequest {
    pub slug: String,
}

#[derive(Debug, Deserialize)]
pub struct AddTenantUserRequest {
    pub email: String,
    pub password: Option<String>,
    pub role: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct TenantMemberView {
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub email: String,
    pub role: String,
}

pub async fn resolve_tenant(pool: &PgPool, ident: &str) -> Result<TenantView, BrevityError> {
    let row = if let Ok(id) = Uuid::parse_str(ident) {
        sqlx::query(
            "SELECT id, uid, slug, pg_db_name, status, created_at FROM tenants WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await
    } else {
        sqlx::query(
            "SELECT id, uid, slug, pg_db_name, status, created_at \
             FROM tenants WHERE slug = $1 OR uid = $1",
        )
        .bind(ident)
        .fetch_optional(pool)
        .await
    }
    .map_err(|e| BrevityError::Internal(format!("tenant lookup failed: {e}")))?
    .ok_or_else(|| BrevityError::NotFound(format!("tenant '{ident}' not found")))?;

    Ok(TenantView {
        id: row.get("id"),
        uid: row.get("uid"),
        slug: row.get("slug"),
        pg_db_name: row.get("pg_db_name"),
        status: row.get("status"),
        created_at: row.get("created_at"),
    })
}

pub async fn check_tenant_access(
    pool: &PgPool,
    principal: &Principal,
    tenant: &TenantView,
    access: TenantAccess,
) -> Result<(), BrevityError> {
    match principal {
        Principal::RootAdmin { .. } => Ok(()),
        Principal::Token(tok) => {
            if tok.tenant_id != tenant.id {
                return Err(BrevityError::Forbidden(
                    "token does not belong to target tenant".to_owned(),
                ));
            }
            if access == TenantAccess::Read {
                Ok(())
            } else {
                Err(BrevityError::Forbidden(
                    "runtime token cannot perform control-plane mutations".to_owned(),
                ))
            }
        }
        Principal::User { user_id, .. } => {
            let role: Option<String> = sqlx::query_scalar(
                "SELECT role FROM tenant_memberships WHERE tenant_id = $1 AND user_id = $2",
            )
            .bind(tenant.id)
            .bind(user_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| BrevityError::Internal(format!("membership lookup failed: {e}")))?;

            let Some(role) = role else {
                return Err(BrevityError::Forbidden(
                    "user is not a member of target tenant".to_owned(),
                ));
            };
            if access == TenantAccess::OwnerWrite && role != "owner" {
                return Err(BrevityError::Forbidden(
                    "tenant owner role required".to_owned(),
                ));
            }
            Ok(())
        }
    }
}

pub async fn create_tenant(
    State(state): State<AppState>,
    principal: Principal,
    Json(req): Json<CreateTenantRequest>,
) -> Result<(StatusCode, Json<TenantView>), ApiError> {
    let start = Instant::now();
    if matches!(principal, Principal::Token(_)) {
        return Err(
            BrevityError::Forbidden("runtime tokens cannot create tenants".to_owned()).into(),
        );
    }

    let slug = TenantSlug::parse(&req.slug)?;
    let uid = TenantUid::generate();
    let pg_db_name = uid.pg_db_name();
    let tenant_id = Uuid::new_v4();

    let row = sqlx::query(
        "INSERT INTO tenants (id, uid, slug, pg_db_name) \
         VALUES ($1, $2, $3, $4) \
         RETURNING id, uid, slug, pg_db_name, status, created_at",
    )
    .bind(tenant_id)
    .bind(uid.as_str())
    .bind(slug.as_str())
    .bind(&pg_db_name)
    .fetch_one(&state.control_pool)
    .await
    .map_err(|err| {
        if let sqlx::Error::Database(ref db_err) = err {
            if db_err.code().as_deref() == Some("23505") {
                return ApiError::from(BrevityError::Conflict(format!(
                    "tenant '{}' already exists",
                    slug
                )));
            }
        }
        ApiError::from(BrevityError::Internal(format!(
            "failed to create tenant record: {err}"
        )))
    })?;

    if let Err(err) = provision_tenant_resources(&state, tenant_id, &uid).await {
        let _ = sqlx::query("DELETE FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .execute(&state.control_pool)
            .await;
        return Err(err.into());
    }

    if let Some(user_id) = principal.user_id() {
        sqlx::query(
            "INSERT INTO tenant_memberships (tenant_id, user_id, role) \
             VALUES ($1, $2, 'owner') ON CONFLICT DO NOTHING",
        )
        .bind(tenant_id)
        .bind(user_id)
        .execute(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to attach tenant owner: {e}")))?;
    }

    let tenant = TenantView {
        id: row.get("id"),
        uid: row.get("uid"),
        slug: row.get("slug"),
        pg_db_name: row.get("pg_db_name"),
        status: row.get("status"),
        created_at: row.get("created_at"),
    };

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: None,
            surface: "control",
            action: "tenant_create",
            resource: &tenant.slug,
            status_code: 201,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({ "uid": tenant.uid, "pg_db_name": tenant.pg_db_name }),
        },
    )
    .await?;

    Ok((StatusCode::CREATED, Json(tenant)))
}

pub async fn list_tenants(
    State(state): State<AppState>,
    principal: Principal,
) -> Result<Json<Vec<TenantView>>, ApiError> {
    let rows = match principal {
        Principal::RootAdmin { .. } => {
            sqlx::query(
                "SELECT id, uid, slug, pg_db_name, status, created_at \
                 FROM tenants ORDER BY created_at DESC",
            )
            .fetch_all(&state.control_pool)
            .await
        }
        Principal::User { user_id, .. } => {
            sqlx::query(
                "SELECT t.id, t.uid, t.slug, t.pg_db_name, t.status, t.created_at \
                 FROM tenants t \
                 JOIN tenant_memberships m ON m.tenant_id = t.id \
                 WHERE m.user_id = $1 \
                 ORDER BY t.created_at DESC",
            )
            .bind(user_id)
            .fetch_all(&state.control_pool)
            .await
        }
        Principal::Token(tok) => {
            sqlx::query(
                "SELECT id, uid, slug, pg_db_name, status, created_at \
                 FROM tenants WHERE id = $1",
            )
            .bind(tok.tenant_id)
            .fetch_all(&state.control_pool)
            .await
        }
    }
    .map_err(|e| BrevityError::Internal(format!("list tenants failed: {e}")))?;

    let tenants = rows
        .into_iter()
        .map(|r| TenantView {
            id: r.get("id"),
            uid: r.get("uid"),
            slug: r.get("slug"),
            pg_db_name: r.get("pg_db_name"),
            status: r.get("status"),
            created_at: r.get("created_at"),
        })
        .collect();

    Ok(Json(tenants))
}

pub async fn add_tenant_user(
    State(state): State<AppState>,
    principal: Principal,
    Path(tenant_ident): Path<String>,
    Json(req): Json<AddTenantUserRequest>,
) -> Result<(StatusCode, Json<TenantMemberView>), ApiError> {
    let start = Instant::now();
    let tenant = resolve_tenant(&state.control_pool, &tenant_ident).await?;
    check_tenant_access(
        &state.control_pool,
        &principal,
        &tenant,
        TenantAccess::OwnerWrite,
    )
    .await?;

    let email = normalize_email(&req.email)?;
    let role = req.role.unwrap_or_else(|| "member".to_owned());
    if !matches!(role.as_str(), "owner" | "member") {
        return Err(BrevityError::Validation("role must be 'owner' or 'member'".to_owned()).into());
    }

    let existing_user: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(&email)
        .fetch_optional(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("user lookup failed: {e}")))?;

    let user_id = match existing_user {
        Some(id) => id,
        None => {
            let password = req.password.as_deref().ok_or_else(|| {
                BrevityError::Validation("password required when creating a new user".to_owned())
            })?;
            let pw_hash = hash_password(password)?;
            let id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO users (id, email, password_hash, is_root_admin) \
                 VALUES ($1, $2, $3, false)",
            )
            .bind(id)
            .bind(&email)
            .bind(&pw_hash)
            .execute(&state.control_pool)
            .await
            .map_err(map_unique_user_err)?;
            id
        }
    };

    sqlx::query(
        "INSERT INTO tenant_memberships (tenant_id, user_id, role) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (tenant_id, user_id) DO UPDATE SET role = EXCLUDED.role",
    )
    .bind(tenant.id)
    .bind(user_id)
    .bind(&role)
    .execute(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("membership upsert failed: {e}")))?;

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: None,
            surface: "control",
            action: "tenant_user_add",
            resource: &email,
            status_code: 201,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({ "target_user_id": user_id, "role": role }),
        },
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(TenantMemberView {
            tenant_id: tenant.id,
            user_id,
            email,
            role,
        }),
    ))
}

async fn provision_tenant_resources(
    state: &AppState,
    tenant_id: Uuid,
    uid: &TenantUid,
) -> Result<(), BrevityError> {
    let db_name = uid.pg_db_name();
    let create_db_sql = format!(r#"CREATE DATABASE "{db_name}""#);
    state
        .admin_pool
        .execute(create_db_sql.as_str())
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to create database {db_name}: {e}")))?;

    let mut tenant_opts = PgConnectOptions::from_str(&state.config.pg_admin_url)
        .map_err(|e| BrevityError::Internal(format!("invalid pg admin url: {e}")))?;
    tenant_opts = tenant_opts.database(&db_name);
    let mut tenant_conn = PgConnection::connect_with(&tenant_opts)
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to connect to {db_name}: {e}")))?;

    let init_stmts = [
        "REVOKE CREATE ON SCHEMA public FROM PUBLIC",
        "CREATE EXTENSION IF NOT EXISTS vector",
        "CREATE EXTENSION IF NOT EXISTS pg_trgm",
        "CREATE EXTENSION IF NOT EXISTS pgcrypto",
    ];
    for stmt in init_stmts {
        tenant_conn
            .execute(stmt)
            .await
            .map_err(|e| BrevityError::Internal(format!("tenant db init failed ({stmt}): {e}")))?;
    }

    let b_ro = uid.all_ro_group_role();
    let b_rw = uid.all_rw_group_role();
    let u_ro = uid.all_ro_login_role();
    let u_rw = uid.all_rw_login_role();
    let ro_pw = random_hex(32);
    let rw_pw = random_hex(32);

    let role_stmts = [
        format!(r#"CREATE ROLE "{b_ro}" NOLOGIN"#),
        format!(r#"CREATE ROLE "{b_rw}" NOLOGIN"#),
        format!(r#"CREATE ROLE "{u_ro}" LOGIN PASSWORD '{ro_pw}' IN ROLE "{b_ro}""#),
        format!(r#"CREATE ROLE "{u_rw}" LOGIN PASSWORD '{rw_pw}' IN ROLE "{b_rw}""#),
        format!(r#"GRANT CONNECT ON DATABASE "{db_name}" TO "{b_ro}", "{b_rw}""#),
        format!(r#"GRANT USAGE ON SCHEMA public TO "{b_ro}", "{b_rw}""#),
    ];
    for stmt in role_stmts {
        tenant_conn
            .execute(stmt.as_str())
            .await
            .map_err(|e| BrevityError::Internal(format!("tenant role setup failed: {e}")))?;
    }

    for (role_name, pw) in [(&u_ro, &ro_pw), (&u_rw, &rw_pw)] {
        let (ct, nonce) = state.config.master_key.encrypt(pw.as_bytes())?;
        sqlx::query(
            "INSERT INTO pg_role_credentials (tenant_id, role_name, password_ciphertext, nonce) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (tenant_id, role_name) DO UPDATE \
             SET password_ciphertext = EXCLUDED.password_ciphertext, nonce = EXCLUDED.nonce",
        )
        .bind(tenant_id)
        .bind(role_name)
        .bind(ct)
        .bind(nonce)
        .execute(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to store role credential: {e}")))?;
    }

    ensure_dir_0700(&state.config.fs_root.join(uid.as_str()))?;
    Ok(())
}
