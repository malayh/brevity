pub mod git;
pub mod rest;
pub mod smart_http;

use std::path::PathBuf;

use sqlx::Row;
use uuid::Uuid;

use brevity_core::auth::{has_capability, Capability};
use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, RepoName, TenantUid};

use crate::code::git::repo_dir;
use crate::control::auth::Principal;
use crate::control::tenants::{check_tenant_access, resolve_tenant, TenantAccess, TenantView};
use crate::control::AppState;

pub struct AppCodeContext {
    pub tenant: TenantView,
    pub tenant_uid: TenantUid,
    pub app_id: Uuid,
    pub app_slug: AppSlug,
}

pub struct RepoContext {
    pub tenant: TenantView,
    pub tenant_uid: TenantUid,
    pub app_id: Uuid,
    pub app_slug: AppSlug,
    pub repo_name: RepoName,
    pub default_branch: String,
    pub repo_path: PathBuf,
}

pub async fn resolve_app_code_context(
    state: &AppState,
    principal: &Principal,
    tenant_ident: Option<&str>,
    app: &AppSlug,
    require_write: bool,
) -> Result<AppCodeContext, BrevityError> {
    let tenant = match principal {
        Principal::Token(tok) => {
            let tenant = resolve_tenant(&state.control_pool, &tok.tenant_id.to_string()).await?;
            if let Some(requested) = tenant_ident {
                let req_tenant = resolve_tenant(&state.control_pool, requested).await?;
                if req_tenant.id != tenant.id {
                    return Err(BrevityError::Forbidden(
                        "token does not belong to target tenant".to_owned(),
                    ));
                }
            }
            if !tok.app_scopes.allows(app) {
                return Err(BrevityError::Forbidden(format!(
                    "token is not scoped for app '{app}'"
                )));
            }
            let needed = if require_write {
                Capability::CodeWrite
            } else {
                Capability::CodeRead
            };
            if !has_capability(&tok.capabilities, needed) {
                return Err(BrevityError::Forbidden(format!(
                    "{needed} capability required"
                )));
            }
            tenant
        }
        Principal::RootAdmin { .. } | Principal::User { .. } => {
            let ident = tenant_ident.ok_or_else(|| {
                BrevityError::Validation(
                    "tenant parameter is required when not using a runtime token".to_owned(),
                )
            })?;
            let tenant = resolve_tenant(&state.control_pool, ident).await?;
            let access = if require_write {
                TenantAccess::MemberWrite
            } else {
                TenantAccess::Read
            };
            check_tenant_access(&state.control_pool, principal, &tenant, access).await?;
            tenant
        }
    };

    let app_id: Uuid = sqlx::query_scalar("SELECT id FROM apps WHERE tenant_id = $1 AND slug = $2")
        .bind(tenant.id)
        .bind(app.as_str())
        .fetch_optional(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("app lookup failed: {e}")))?
        .ok_or_else(|| BrevityError::NotFound(format!("app '{app}' not found")))?;

    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    Ok(AppCodeContext {
        tenant,
        tenant_uid,
        app_id,
        app_slug: app.clone(),
    })
}

pub async fn resolve_repo_context(
    state: &AppState,
    principal: &Principal,
    tenant_ident: Option<&str>,
    app: &AppSlug,
    repo: &RepoName,
    require_write: bool,
) -> Result<RepoContext, BrevityError> {
    let app_ctx =
        resolve_app_code_context(state, principal, tenant_ident, app, require_write).await?;
    let row = sqlx::query(
        "SELECT default_branch FROM app_repos WHERE app_id = $1 AND name = $2",
    )
    .bind(app_ctx.app_id)
    .bind(repo.as_str())
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("repo lookup failed: {e}")))?
    .ok_or_else(|| BrevityError::NotFound(format!("repo '{repo}' not found in app '{app}'")))?;

    let default_branch: String = row.get("default_branch");
    let repo_path = repo_dir(&state.config.git_root, &app_ctx.tenant_uid, app, repo);
    if !repo_path.join("HEAD").is_file() {
        return Err(BrevityError::NotFound(format!(
            "repo '{repo}' storage is missing on disk"
        )));
    }

    Ok(RepoContext {
        tenant: app_ctx.tenant,
        tenant_uid: app_ctx.tenant_uid,
        app_id: app_ctx.app_id,
        app_slug: app_ctx.app_slug,
        repo_name: repo.clone(),
        default_branch,
        repo_path,
    })
}
