use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;

use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, RepoName};

use crate::code::git::{repo_dir, resolve_head_sha};
use crate::code::resolve_app_code_context;
use crate::control::auth::Principal;
use crate::control::{ApiError, AppState};

#[derive(Debug, Deserialize)]
pub struct CodeTenantQuery {
    pub tenant: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct RepoListItem {
    pub name: String,
    pub default_branch: String,
    pub head_sha: Option<String>,
    pub is_empty: bool,
    pub clone_path: String,
    pub created_at: DateTime<Utc>,
}

pub async fn list_repos(
    State(state): State<AppState>,
    principal: Principal,
    Path(app_param): Path<String>,
    Query(query): Query<CodeTenantQuery>,
) -> Result<Json<Vec<RepoListItem>>, ApiError> {
    let app_slug = AppSlug::parse(&app_param)?;
    let ctx = resolve_app_code_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        &app_slug,
        false,
    )
    .await?;

    let rows = sqlx::query(
        "SELECT name, default_branch, created_at \
         FROM app_repos WHERE app_id = $1 ORDER BY name ASC",
    )
    .bind(ctx.app_id)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("list repos failed: {e}")))?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let name: String = row.get("name");
        let default_branch: String = row.get("default_branch");
        let created_at: DateTime<Utc> = row.get("created_at");
        let parsed = RepoName::parse(&name)?;
        let path = repo_dir(&state.config.git_root, &ctx.tenant_uid, &ctx.app_slug, &parsed);
        let head_sha = if path.join("HEAD").is_file() {
            resolve_head_sha(&state.config.git_bin, &path).await?
        } else {
            None
        };
        let is_empty = head_sha.is_none();
        out.push(RepoListItem {
            clone_path: format!("/v1/git/{}/{}/{}.git", ctx.tenant.slug, ctx.app_slug, name),
            name,
            default_branch,
            head_sha,
            is_empty,
            created_at,
        });
    }

    Ok(Json(out))
}
