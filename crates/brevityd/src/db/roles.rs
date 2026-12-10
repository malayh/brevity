use std::str::FromStr;
use std::time::Duration;

use moka::future::Cache;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{Connection, Executor, PgConnection, PgPool, Row};
use uuid::Uuid;

use brevity_core::auth::{has_capability, AppScope, Capability};
use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, TenantUid};

use crate::control::auth::Principal;
use crate::control::crypto::random_hex;
use crate::control::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbAccessLevel {
    Read,
    Write,
}

impl DbAccessLevel {
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Read => "ro",
            Self::Write => "rw",
        }
    }
}

#[derive(Debug, Clone)]
pub struct EffectiveRole {
    pub role_name: String,
    pub password: String,
    pub db_name: String,
}

#[derive(Clone)]
pub struct RolePoolCache {
    pools: Cache<(String, String), PgPool>,
}

impl RolePoolCache {
    pub fn new() -> Self {
        let pools = Cache::builder()
            .max_capacity(256)
            .time_to_idle(Duration::from_secs(60))
            .build();
        Self { pools }
    }

    pub async fn get_or_connect(
        &self,
        pg_admin_url: &str,
        tenant_uid: &str,
        effective: &EffectiveRole,
    ) -> Result<PgPool, BrevityError> {
        let key = (tenant_uid.to_owned(), effective.role_name.clone());
        if let Some(pool) = self.pools.get(&key).await {
            return Ok(pool);
        }

        let mut opts = PgConnectOptions::from_str(pg_admin_url)
            .map_err(|e| BrevityError::Internal(format!("invalid pg url: {e}")))?;
        opts = opts
            .database(&effective.db_name)
            .username(&effective.role_name)
            .password(&effective.password);

        let pool = PgPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(Duration::from_secs(10))
            .connect_with(opts)
            .await
            .map_err(|e| {
                BrevityError::Internal(format!(
                    "failed to connect pool for {}: {e}",
                    effective.role_name
                ))
            })?;

        self.pools.insert(key, pool.clone()).await;
        Ok(pool)
    }

    pub async fn evict_tenant(&self, tenant_uid: &str) {
        let mut keys = Vec::new();
        for (k, _) in self.pools.iter() {
            if k.0 == tenant_uid {
                keys.push((*k).clone());
            }
        }
        for k in keys {
            if let Some(pool) = self.pools.remove(&k).await {
                pool.close().await;
            }
        }
    }
}

impl Default for RolePoolCache {
    fn default() -> Self {
        Self::new()
    }
}

pub fn effective_access_level(
    principal: &Principal,
    require_write: bool,
) -> Result<DbAccessLevel, BrevityError> {
    match principal {
        Principal::RootAdmin { .. } | Principal::User { .. } => Ok(if require_write {
            DbAccessLevel::Write
        } else {
            DbAccessLevel::Read
        }),
        Principal::Token(tok) => {
            if require_write {
                if has_capability(&tok.capabilities, Capability::DbWrite) {
                    Ok(DbAccessLevel::Write)
                } else {
                    Err(BrevityError::Forbidden(
                        "db:write capability required".to_owned(),
                    ))
                }
            } else if has_capability(&tok.capabilities, Capability::DbWrite) {
                Ok(DbAccessLevel::Write)
            } else if has_capability(&tok.capabilities, Capability::DbRead) {
                Ok(DbAccessLevel::Read)
            } else {
                Err(BrevityError::Forbidden(
                    "db:read capability required".to_owned(),
                ))
            }
        }
    }
}

pub async fn resolve_effective_role(
    state: &AppState,
    tenant_id: Uuid,
    tenant_uid: &TenantUid,
    scope: &AppScope,
    level: DbAccessLevel,
) -> Result<EffectiveRole, BrevityError> {
    let db_name = tenant_uid.pg_db_name();
    match scope {
        AppScope::All => {
            let role_name = match level {
                DbAccessLevel::Read => tenant_uid.all_ro_login_role(),
                DbAccessLevel::Write => tenant_uid.all_rw_login_role(),
            };
            let password = fetch_role_password(state, tenant_id, &role_name).await?;
            Ok(EffectiveRole {
                role_name,
                password,
                db_name,
            })
        }
        AppScope::List { apps } => {
            let mut sorted: Vec<AppSlug> = apps.clone();
            sorted.sort();
            sorted.dedup();
            if sorted.is_empty() {
                return Err(BrevityError::Forbidden(
                    "token has no permitted apps".to_owned(),
                ));
            }
            if sorted.len() == 1 {
                let role_name = tenant_uid.app_login_role(&sorted[0], level.suffix());
                let password = fetch_role_password(state, tenant_id, &role_name).await?;
                return Ok(EffectiveRole {
                    role_name,
                    password,
                    db_name,
                });
            }
            let role_name = multi_app_role_name(tenant_uid, &sorted, level);
            let password =
                ensure_multi_app_role(state, tenant_id, tenant_uid, &role_name, &sorted, level)
                    .await?;
            Ok(EffectiveRole {
                role_name,
                password,
                db_name,
            })
        }
    }
}

pub fn multi_app_role_name(
    tenant_uid: &TenantUid,
    sorted_apps: &[AppSlug],
    level: DbAccessLevel,
) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(tenant_uid.as_str().as_bytes());
    for app in sorted_apps {
        hasher.update(b"|");
        hasher.update(app.as_str().as_bytes());
        hasher.update(b":");
        hasher.update(level.suffix().as_bytes());
    }
    let hex_hash = hasher.finalize().to_hex();
    format!("u_{}_s_{}", tenant_uid.as_str(), &hex_hash[..16])
}

async fn fetch_role_password(
    state: &AppState,
    tenant_id: Uuid,
    role_name: &str,
) -> Result<String, BrevityError> {
    let row = sqlx::query(
        "SELECT password_ciphertext, nonce FROM pg_role_credentials WHERE tenant_id = $1 AND role_name = $2",
    )
    .bind(tenant_id)
    .bind(role_name)
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("role credential lookup failed: {e}")))?
    .ok_or_else(|| {
        BrevityError::NotFound(format!(
            "database role '{role_name}' not provisioned; apply the app manifest first"
        ))
    })?;

    let ct: Vec<u8> = row.get("password_ciphertext");
    let nonce: Vec<u8> = row.get("nonce");
    let plain = state.config.master_key.decrypt(&ct, &nonce)?;
    String::from_utf8(plain).map_err(|_| BrevityError::Internal("corrupt role password".to_owned()))
}

async fn ensure_multi_app_role(
    state: &AppState,
    tenant_id: Uuid,
    tenant_uid: &TenantUid,
    role_name: &str,
    sorted_apps: &[AppSlug],
    level: DbAccessLevel,
) -> Result<String, BrevityError> {
    let db_name = tenant_uid.pg_db_name();
    let existing = sqlx::query(
        "SELECT password_ciphertext, nonce FROM pg_role_credentials WHERE tenant_id = $1 AND role_name = $2",
    )
    .bind(tenant_id)
    .bind(role_name)
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("multi-app role lookup failed: {e}")))?;

    let mut admin_opts = PgConnectOptions::from_str(&state.config.pg_admin_url)
        .map_err(|e| BrevityError::Internal(format!("invalid pg admin url: {e}")))?;
    admin_opts = admin_opts.database(&db_name);
    let mut admin_conn = PgConnection::connect_with(&admin_opts)
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to connect to {db_name}: {e}")))?;

    sqlx::query("SELECT pg_advisory_lock(hashtext('brevity_role:' || $1))")
        .bind(role_name)
        .execute(&mut admin_conn)
        .await
        .map_err(|e| BrevityError::Internal(format!("role advisory lock failed: {e}")))?;

    let result = async {
        let password = match existing {
            Some(row) => {
                let ct: Vec<u8> = row.get("password_ciphertext");
                let nonce: Vec<u8> = row.get("nonce");
                let plain = state.config.master_key.decrypt(&ct, &nonce)?;
                String::from_utf8(plain)
                    .map_err(|_| BrevityError::Internal("corrupt role password".to_owned()))?
            }
            None => {
                let recheck = sqlx::query(
                    "SELECT password_ciphertext, nonce FROM pg_role_credentials WHERE tenant_id = $1 AND role_name = $2",
                )
                .bind(tenant_id)
                .bind(role_name)
                .fetch_optional(&state.control_pool)
                .await
                .map_err(|e| BrevityError::Internal(format!("multi-app role recheck failed: {e}")))?;
                if let Some(row) = recheck {
                    let ct: Vec<u8> = row.get("password_ciphertext");
                    let nonce: Vec<u8> = row.get("nonce");
                    let plain = state.config.master_key.decrypt(&ct, &nonce)?;
                    String::from_utf8(plain)
                        .map_err(|_| BrevityError::Internal("corrupt role password".to_owned()))?
                } else {
                    let pw = random_hex(32);
                    let (ct, nonce) = state.config.master_key.encrypt(pw.as_bytes())?;
                    sqlx::query(
                        "INSERT INTO pg_role_credentials (tenant_id, role_name, password_ciphertext, nonce) \
                         VALUES ($1, $2, $3, $4)",
                    )
                    .bind(tenant_id)
                    .bind(role_name)
                    .bind(ct)
                    .bind(nonce)
                    .execute(&state.control_pool)
                    .await
                    .map_err(|e| {
                        BrevityError::Internal(format!("multi-app credential store failed: {e}"))
                    })?;
                    pw
                }
            }
        };

        let create_stmt = format!(
            r#"DO $$ BEGIN
                IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{role_name}') THEN
                    CREATE ROLE "{role_name}" LOGIN PASSWORD '{password}';
                END IF;
            END $$;"#
        );
        admin_conn
            .execute(create_stmt.as_str())
            .await
            .map_err(|e| BrevityError::Internal(format!("create multi-app role failed: {e}")))?;

        let connect_stmt = format!(r#"GRANT CONNECT ON DATABASE "{db_name}" TO "{role_name}""#);
        admin_conn
            .execute(connect_stmt.as_str())
            .await
            .map_err(|e| BrevityError::Internal(format!("grant connect failed: {e}")))?;

        for app in sorted_apps {
            let group_role = tenant_uid.app_group_role(app, level.suffix());
            let grant_stmt = format!(
                r#"DO $$ BEGIN
                    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{group_role}') THEN
                        GRANT "{group_role}" TO "{role_name}";
                    END IF;
                END $$;"#
            );
            admin_conn
                .execute(grant_stmt.as_str())
                .await
                .map_err(|e| BrevityError::Internal(format!("grant member role failed: {e}")))?;
        }

        Ok::<String, BrevityError>(password)
    }
    .await;

    let _ = sqlx::query("SELECT pg_advisory_unlock(hashtext('brevity_role:' || $1))")
        .bind(role_name)
        .execute(&mut admin_conn)
        .await;

    result
}
