pub mod catalog;
pub mod query;
pub mod rest;
pub mod roles;
pub mod sql;

use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use brevity_core::auth::AppScope;
use brevity_core::error::BrevityError;
use brevity_core::ids::AppSlug;

use crate::control::auth::Principal;
use crate::control::tenants::{check_tenant_access, resolve_tenant, TenantAccess, TenantView};
use crate::control::AppState;
use crate::db::roles::{effective_access_level, DbAccessLevel};

pub async fn resolve_db_context(
    state: &AppState,
    principal: &Principal,
    tenant_query: Option<&str>,
    target_app: Option<&AppSlug>,
    require_write: bool,
) -> Result<(TenantView, AppScope, DbAccessLevel), BrevityError> {
    let level = effective_access_level(principal, require_write)?;
    match principal {
        Principal::Token(tok) => {
            let tenant = resolve_tenant(&state.control_pool, &tok.tenant_id.to_string()).await?;
            if let Some(requested) = tenant_query {
                let req_tenant = resolve_tenant(&state.control_pool, requested).await?;
                if req_tenant.id != tenant.id {
                    return Err(BrevityError::Forbidden(
                        "token does not belong to target tenant".to_owned(),
                    ));
                }
            }
            if let Some(app) = target_app {
                if !tok.app_scopes.allows(app) {
                    return Err(BrevityError::Forbidden(format!(
                        "token is not scoped for app '{}'",
                        app
                    )));
                }
            }
            Ok((tenant, tok.app_scopes.clone(), level))
        }
        Principal::RootAdmin { .. } | Principal::User { .. } => {
            let ident = tenant_query.ok_or_else(|| {
                BrevityError::Validation(
                    "tenant query parameter is required when not using a runtime token".to_owned(),
                )
            })?;
            let tenant = resolve_tenant(&state.control_pool, ident).await?;
            let access = if require_write {
                TenantAccess::MemberWrite
            } else {
                TenantAccess::Read
            };
            check_tenant_access(&state.control_pool, principal, &tenant, access).await?;
            let scope = match target_app {
                Some(app) => AppScope::List {
                    apps: vec![app.clone()],
                },
                None => AppScope::All,
            };
            Ok((tenant, scope, level))
        }
    }
}

pub async fn set_tx_context(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    principal: &Principal,
    timeout_ms: u64,
) -> Result<(), BrevityError> {
    let user_id = principal
        .user_id()
        .map(|u| u.to_string())
        .unwrap_or_default();
    let agent_id = principal.agent_id().unwrap_or_default();
    sqlx::query(
        "SELECT set_config('brevity.tenant_id', $1, true), \
                set_config('brevity.user_id', $2, true), \
                set_config('brevity.agent_id', $3, true), \
                set_config('statement_timeout', $4, true)",
    )
    .bind(tenant_id.to_string())
    .bind(user_id)
    .bind(agent_id)
    .bind(format!("{timeout_ms}ms"))
    .execute(&mut **tx)
    .await
    .map_err(|e| BrevityError::Internal(format!("failed to set transaction context: {e}")))?;
    Ok(())
}

pub fn map_pg_error(err: sqlx::Error) -> BrevityError {
    if let sqlx::Error::Database(db_err) = err {
        let code = db_err.code().unwrap_or_default().into_owned();
        let msg = db_err.message().to_owned();
        return match code.as_str() {
            "42501" => {
                BrevityError::Forbidden(format!("postgres permission denied (42501): {msg}"))
            }
            "23505" => BrevityError::Conflict(format!("unique violation (23505): {msg}")),
            "22P02" | "23502" | "23503" | "23514" | "42703" | "42P01" | "42601" => {
                BrevityError::Unprocessable(format!("postgres error ({code}): {msg}"))
            }
            "57014" => BrevityError::Unprocessable(format!("statement timeout (57014): {msg}")),
            _ => BrevityError::Unprocessable(format!("postgres error ({code}): {msg}")),
        };
    }
    BrevityError::Internal(format!("database error: {err}"))
}

pub fn quote_ident(ident: &str) -> String {
    format!(r#""{}""#, ident.replace('"', r#""""#))
}
