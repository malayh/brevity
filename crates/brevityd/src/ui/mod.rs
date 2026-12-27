use std::collections::HashMap;
use std::str::FromStr;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::postgres::PgConnectOptions;
use sqlx::{Connection, PgConnection, Row};
use uuid::Uuid;

use brevity_core::auth::{has_capability, AppScope, Capability};
use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, TenantUid};

use crate::apply::{AppBucketView, AppDirView, AppRepoView, AppSummaryView, MigrationRecordView};
use crate::control::auth::Principal;
use crate::control::tenants::{check_tenant_access, resolve_tenant, TenantAccess, TenantView};
use crate::control::{ApiError, AppState};
use crate::db::catalog::TableSchema;
use crate::db::roles::{resolve_effective_role, DbAccessLevel};

#[derive(Debug, Deserialize)]
pub struct ListViewsQuery {
    pub tenant: Option<String>,
    pub table: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TenantOnlyQuery {
    pub tenant: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ListQueriesQuery {
    pub tenant: Option<String>,
    pub app: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateViewRequest {
    pub table_name: String,
    pub name: String,
    pub view_type: String,
    pub visibility: Option<String>,
    pub position: Option<i32>,
    pub config: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateViewRequest {
    pub name: Option<String>,
    pub visibility: Option<String>,
    pub position: Option<i32>,
    pub config: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct UiViewRecord {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub app_slug: String,
    pub table_name: String,
    pub name: String,
    pub view_type: String,
    pub visibility: String,
    pub position: i32,
    pub config: Value,
    pub created_by: Uuid,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreateSavedQueryRequest {
    pub app_slug: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub sql: String,
    pub params: Option<Value>,
    pub visibility: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateSavedQueryRequest {
    pub app_slug: Option<Option<String>>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub sql: Option<String>,
    pub params: Option<Value>,
    pub visibility: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SavedQueryRecord {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub app_slug: Option<String>,
    pub name: String,
    pub description: String,
    pub sql: String,
    pub params: Value,
    pub visibility: String,
    pub created_by: Uuid,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct TenantCatalogInfo {
    pub id: Uuid,
    pub uid: String,
    pub slug: String,
}

#[derive(Debug, Serialize)]
pub struct TenantCatalogApp {
    pub app: AppSummaryView,
    pub buckets: Vec<AppBucketView>,
    pub dirs: Vec<AppDirView>,
    pub repos: Vec<AppRepoView>,
    pub migrations: Vec<MigrationRecordView>,
    pub tables: Vec<TableSchema>,
}

#[derive(Debug, Serialize)]
pub struct TenantCatalogResponse {
    pub tenant: TenantCatalogInfo,
    pub apps: Vec<TenantCatalogApp>,
}

pub async fn tenant_catalog(
    State(state): State<AppState>,
    principal: Principal,
    Path(tenant_ident): Path<String>,
) -> Result<Json<TenantCatalogResponse>, ApiError> {
    let tenant = resolve_tenant(&state.control_pool, &tenant_ident).await?;
    check_tenant_access(&state.control_pool, &principal, &tenant, TenantAccess::Read).await?;

    let rows = sqlx::query(
        "SELECT id, tenant_id, slug, description, schema_version, created_at, updated_at \
         FROM apps WHERE tenant_id = $1 ORDER BY slug ASC",
    )
    .bind(tenant.id)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("list apps failed: {e}")))?;

    let mut apps = Vec::new();
    for row in rows {
        let slug_str: String = row.get("slug");
        if let Principal::Token(ref tok) = principal {
            let parsed = AppSlug::parse(&slug_str)?;
            if !tok.app_scopes.allows(&parsed) {
                continue;
            }
        }
        apps.push(AppSummaryView {
            id: row.get("id"),
            tenant_id: row.get("tenant_id"),
            slug: slug_str,
            description: row.get("description"),
            schema_version: row.get("schema_version"),
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
        });
    }

    if apps.is_empty() {
        return Ok(Json(TenantCatalogResponse {
            tenant: TenantCatalogInfo {
                id: tenant.id,
                uid: tenant.uid,
                slug: tenant.slug,
            },
            apps: Vec::new(),
        }));
    }

    let app_ids: Vec<Uuid> = apps.iter().map(|a| a.id).collect();
    let bucket_rows = sqlx::query(
        "SELECT app_id, name, public_read, created_at \
         FROM app_buckets WHERE app_id = ANY($1) ORDER BY name ASC",
    )
    .bind(&app_ids)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("list app buckets failed: {e}")))?;

    let mut buckets_by_app: HashMap<Uuid, Vec<AppBucketView>> = HashMap::new();
    for r in bucket_rows {
        let app_id: Uuid = r.get("app_id");
        buckets_by_app
            .entry(app_id)
            .or_default()
            .push(AppBucketView {
                name: r.get("name"),
                public_read: r.get("public_read"),
                created_at: r.get("created_at"),
            });
    }

    let dir_rows = sqlx::query(
        "SELECT app_id, rel_path, created_at \
         FROM app_dirs WHERE app_id = ANY($1) ORDER BY rel_path ASC",
    )
    .bind(&app_ids)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("list app dirs failed: {e}")))?;

    let mut dirs_by_app: HashMap<Uuid, Vec<AppDirView>> = HashMap::new();
    for r in dir_rows {
        let app_id: Uuid = r.get("app_id");
        dirs_by_app.entry(app_id).or_default().push(AppDirView {
            rel_path: r.get("rel_path"),
            created_at: r.get("created_at"),
        });
    }

    let repo_rows = sqlx::query(
        "SELECT app_id, name, default_branch, created_at \
         FROM app_repos WHERE app_id = ANY($1) ORDER BY name ASC",
    )
    .bind(&app_ids)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("list app repos failed: {e}")))?;

    let mut repos_by_app: HashMap<Uuid, Vec<AppRepoView>> = HashMap::new();
    for r in repo_rows {
        let app_id: Uuid = r.get("app_id");
        repos_by_app.entry(app_id).or_default().push(AppRepoView {
            name: r.get("name"),
            default_branch: r.get("default_branch"),
            created_at: r.get("created_at"),
        });
    }

    let mut admin_opts = PgConnectOptions::from_str(&state.config.pg_admin_url)
        .map_err(|e| BrevityError::Internal(format!("invalid pg admin url: {e}")))?;
    admin_opts = admin_opts.database(&tenant.pg_db_name);
    let mut admin_conn = PgConnection::connect_with(&admin_opts)
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to connect to tenant db: {e}")))?;

    let can_read_db = match &principal {
        Principal::Token(tok) => {
            has_capability(&tok.capabilities, Capability::DbRead)
                || has_capability(&tok.capabilities, Capability::DbWrite)
        }
        Principal::User { .. } | Principal::RootAdmin { .. } => true,
    };

    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let role_pool = if can_read_db {
        let scope = match &principal {
            Principal::Token(tok) => tok.app_scopes.clone(),
            _ => AppScope::All,
        };
        let effective =
            resolve_effective_role(&state, tenant.id, &tenant_uid, &scope, DbAccessLevel::Read)
                .await?;
        Some(
            state
                .role_pools
                .get_or_connect(&state.config.pg_admin_url, tenant_uid.as_str(), &effective)
                .await?,
        )
    } else {
        None
    };

    let mut out_apps = Vec::with_capacity(apps.len());
    for app in apps {
        let app_slug = AppSlug::parse(&app.slug)?;
        let mig_sql = format!(
            r#"SELECT id, ordinal, checksum, applied_by, applied_at FROM "{}"._brevity_migrations ORDER BY ordinal ASC"#,
            app_slug.as_str()
        );
        let mig_rows = sqlx::query(&mig_sql)
            .fetch_all(&mut admin_conn)
            .await
            .map_err(|e| BrevityError::Internal(format!("failed to load migrations: {e}")))?;
        let migrations = mig_rows
            .into_iter()
            .map(|r| MigrationRecordView {
                id: r.get("id"),
                ordinal: r.get("ordinal"),
                checksum: r.get("checksum"),
                applied_by: r.get("applied_by"),
                applied_at: r.get("applied_at"),
            })
            .collect();

        let tables = if let Some(ref pool) = role_pool {
            state
                .catalog_cache
                .get_or_introspect(pool, &tenant_uid, &app_slug, app.schema_version)
                .await?
                .tables
        } else {
            Vec::new()
        };

        let buckets = buckets_by_app.remove(&app.id).unwrap_or_default();
        let dirs = dirs_by_app.remove(&app.id).unwrap_or_default();
        let repos = repos_by_app.remove(&app.id).unwrap_or_default();
        out_apps.push(TenantCatalogApp {
            app,
            buckets,
            dirs,
            repos,
            migrations,
            tables,
        });
    }

    Ok(Json(TenantCatalogResponse {
        tenant: TenantCatalogInfo {
            id: tenant.id,
            uid: tenant.uid,
            slug: tenant.slug,
        },
        apps: out_apps,
    }))
}

pub async fn list_views(
    State(state): State<AppState>,
    principal: Principal,
    Path(app_param): Path<String>,
    Query(query): Query<ListViewsQuery>,
) -> Result<Json<Vec<UiViewRecord>>, ApiError> {
    let app = AppSlug::parse(&app_param)?;
    let (tenant, user_id, _) = resolve_ui_user(&state, &principal, query.tenant.as_deref()).await?;

    let rows = if let Some(ref table) = query.table {
        sqlx::query(
            "SELECT id, tenant_id, app_slug, table_name, name, view_type, visibility, position, \
                    config, created_by, created_at, updated_at \
             FROM ui_views \
             WHERE tenant_id = $1 AND app_slug = $2 AND table_name = $3 \
               AND (visibility = 'shared' OR created_by = $4) \
             ORDER BY position ASC, created_at ASC",
        )
        .bind(tenant.id)
        .bind(app.as_str())
        .bind(table)
        .bind(user_id)
        .fetch_all(&state.control_pool)
        .await
    } else {
        sqlx::query(
            "SELECT id, tenant_id, app_slug, table_name, name, view_type, visibility, position, \
                    config, created_by, created_at, updated_at \
             FROM ui_views \
             WHERE tenant_id = $1 AND app_slug = $2 \
               AND (visibility = 'shared' OR created_by = $3) \
             ORDER BY table_name ASC, position ASC, created_at ASC",
        )
        .bind(tenant.id)
        .bind(app.as_str())
        .bind(user_id)
        .fetch_all(&state.control_pool)
        .await
    }
    .map_err(|e| BrevityError::Internal(format!("list ui views failed: {e}")))?;

    Ok(Json(rows.into_iter().map(row_to_view).collect()))
}

pub async fn create_view(
    State(state): State<AppState>,
    principal: Principal,
    Path(app_param): Path<String>,
    Query(query): Query<TenantOnlyQuery>,
    Json(req): Json<CreateViewRequest>,
) -> Result<(StatusCode, Json<UiViewRecord>), ApiError> {
    let app = AppSlug::parse(&app_param)?;
    let (tenant, user_id, _) = resolve_ui_user(&state, &principal, query.tenant.as_deref()).await?;
    ensure_app_exists(&state, tenant.id, &app).await?;

    let name = req.name.trim();
    if name.is_empty() || name.len() > 120 {
        return Err(BrevityError::Validation("invalid view name".to_owned()).into());
    }
    let table_name = req.table_name.trim();
    if table_name.is_empty() {
        return Err(BrevityError::Validation("table_name is required".to_owned()).into());
    }
    if !matches!(
        req.view_type.as_str(),
        "grid" | "list" | "kanban" | "gallery" | "calendar" | "form"
    ) {
        return Err(BrevityError::Validation("invalid view_type".to_owned()).into());
    }
    let visibility = req.visibility.unwrap_or_else(|| "shared".to_owned());
    if !matches!(visibility.as_str(), "shared" | "personal") {
        return Err(
            BrevityError::Validation("visibility must be shared or personal".to_owned()).into(),
        );
    }

    let id = Uuid::new_v4();
    let position = req.position.unwrap_or(0);
    let config = req.config.unwrap_or_else(|| json!({}));

    let row = sqlx::query(
        "INSERT INTO ui_views \
         (id, tenant_id, app_slug, table_name, name, view_type, visibility, position, config, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
         RETURNING id, tenant_id, app_slug, table_name, name, view_type, visibility, position, \
                   config, created_by, created_at, updated_at",
    )
    .bind(id)
    .bind(tenant.id)
    .bind(app.as_str())
    .bind(table_name)
    .bind(name)
    .bind(&req.view_type)
    .bind(&visibility)
    .bind(position)
    .bind(&config)
    .bind(user_id)
    .fetch_one(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("create ui view failed: {e}")))?;

    Ok((StatusCode::CREATED, Json(row_to_view(row))))
}

pub async fn update_view(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, view_id)): Path<(String, Uuid)>,
    Query(query): Query<TenantOnlyQuery>,
    Json(req): Json<UpdateViewRequest>,
) -> Result<Json<UiViewRecord>, ApiError> {
    let app = AppSlug::parse(&app_param)?;
    let (tenant, user_id, _) = resolve_ui_user(&state, &principal, query.tenant.as_deref()).await?;

    let existing = sqlx::query(
        "SELECT id, tenant_id, app_slug, table_name, name, view_type, visibility, position, \
                config, created_by, created_at, updated_at \
         FROM ui_views WHERE id = $1 AND tenant_id = $2 AND app_slug = $3",
    )
    .bind(view_id)
    .bind(tenant.id)
    .bind(app.as_str())
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("lookup ui view failed: {e}")))?
    .ok_or_else(|| BrevityError::NotFound("view not found".to_owned()))?;

    let cur = row_to_view(existing);
    if cur.visibility == "personal" && cur.created_by != user_id {
        return Err(BrevityError::Forbidden(
            "cannot modify another user's personal view".to_owned(),
        )
        .into());
    }

    let next_name = match req.name {
        Some(n) => {
            let trimmed = n.trim().to_owned();
            if trimmed.is_empty() || trimmed.len() > 120 {
                return Err(BrevityError::Validation("invalid view name".to_owned()).into());
            }
            trimmed
        }
        None => cur.name,
    };
    let next_vis = match req.visibility {
        Some(v) => {
            if !matches!(v.as_str(), "shared" | "personal") {
                return Err(BrevityError::Validation(
                    "visibility must be shared or personal".to_owned(),
                )
                .into());
            }
            if v == "personal" && cur.created_by != user_id {
                return Err(BrevityError::Forbidden(
                    "only the view creator can make it personal".to_owned(),
                )
                .into());
            }
            v
        }
        None => cur.visibility,
    };
    let next_pos = req.position.unwrap_or(cur.position);
    let next_cfg = req.config.unwrap_or(cur.config);

    let updated = sqlx::query(
        "UPDATE ui_views \
         SET name = $1, visibility = $2, position = $3, config = $4, updated_at = now() \
         WHERE id = $5 AND tenant_id = $6 \
         RETURNING id, tenant_id, app_slug, table_name, name, view_type, visibility, position, \
                   config, created_by, created_at, updated_at",
    )
    .bind(&next_name)
    .bind(&next_vis)
    .bind(next_pos)
    .bind(&next_cfg)
    .bind(view_id)
    .bind(tenant.id)
    .fetch_one(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("update ui view failed: {e}")))?;

    Ok(Json(row_to_view(updated)))
}

pub async fn delete_view(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, view_id)): Path<(String, Uuid)>,
    Query(query): Query<TenantOnlyQuery>,
) -> Result<StatusCode, ApiError> {
    let app = AppSlug::parse(&app_param)?;
    let (tenant, user_id, is_owner) =
        resolve_ui_user(&state, &principal, query.tenant.as_deref()).await?;

    let existing = sqlx::query(
        "SELECT visibility, created_by FROM ui_views \
         WHERE id = $1 AND tenant_id = $2 AND app_slug = $3",
    )
    .bind(view_id)
    .bind(tenant.id)
    .bind(app.as_str())
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("lookup ui view failed: {e}")))?
    .ok_or_else(|| BrevityError::NotFound("view not found".to_owned()))?;

    let vis: String = existing.get("visibility");
    let created_by: Uuid = existing.get("created_by");
    let allowed = if vis == "personal" {
        created_by == user_id
    } else {
        created_by == user_id || is_owner
    };
    if !allowed {
        return Err(BrevityError::Forbidden(
            "only the creator or a tenant owner can delete this view".to_owned(),
        )
        .into());
    }

    sqlx::query("DELETE FROM ui_views WHERE id = $1 AND tenant_id = $2")
        .bind(view_id)
        .bind(tenant.id)
        .execute(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("delete ui view failed: {e}")))?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_saved_queries(
    State(state): State<AppState>,
    principal: Principal,
    Query(query): Query<ListQueriesQuery>,
) -> Result<Json<Vec<SavedQueryRecord>>, ApiError> {
    let (tenant, user_id, _) = resolve_ui_user(&state, &principal, query.tenant.as_deref()).await?;

    let rows = if let Some(ref app_param) = query.app {
        let app = AppSlug::parse(app_param)?;
        sqlx::query(
            "SELECT id, tenant_id, app_slug, name, description, sql, params, visibility, \
                    created_by, created_at, updated_at \
             FROM ui_saved_queries \
             WHERE tenant_id = $1 AND (app_slug = $2 OR app_slug IS NULL) \
               AND (visibility = 'shared' OR created_by = $3) \
             ORDER BY updated_at DESC",
        )
        .bind(tenant.id)
        .bind(app.as_str())
        .bind(user_id)
        .fetch_all(&state.control_pool)
        .await
    } else {
        sqlx::query(
            "SELECT id, tenant_id, app_slug, name, description, sql, params, visibility, \
                    created_by, created_at, updated_at \
             FROM ui_saved_queries \
             WHERE tenant_id = $1 \
               AND (visibility = 'shared' OR created_by = $2) \
             ORDER BY updated_at DESC",
        )
        .bind(tenant.id)
        .bind(user_id)
        .fetch_all(&state.control_pool)
        .await
    }
    .map_err(|e| BrevityError::Internal(format!("list saved queries failed: {e}")))?;

    Ok(Json(rows.into_iter().map(row_to_saved_query).collect()))
}

pub async fn create_saved_query(
    State(state): State<AppState>,
    principal: Principal,
    Query(query): Query<TenantOnlyQuery>,
    Json(req): Json<CreateSavedQueryRequest>,
) -> Result<(StatusCode, Json<SavedQueryRecord>), ApiError> {
    let (tenant, user_id, _) = resolve_ui_user(&state, &principal, query.tenant.as_deref()).await?;
    let app_slug = match req.app_slug.as_deref() {
        Some(s) if !s.trim().is_empty() => {
            let parsed = AppSlug::parse(s)?;
            ensure_app_exists(&state, tenant.id, &parsed).await?;
            Some(parsed.as_str().to_owned())
        }
        _ => None,
    };

    let name = req.name.trim();
    if name.is_empty() || name.len() > 160 {
        return Err(BrevityError::Validation("invalid query name".to_owned()).into());
    }
    if req.sql.trim().is_empty() {
        return Err(BrevityError::Validation("sql must not be empty".to_owned()).into());
    }
    let visibility = req.visibility.unwrap_or_else(|| "shared".to_owned());
    if !matches!(visibility.as_str(), "shared" | "personal") {
        return Err(
            BrevityError::Validation("visibility must be shared or personal".to_owned()).into(),
        );
    }

    let id = Uuid::new_v4();
    let description = req.description.unwrap_or_default();
    let params = req.params.unwrap_or_else(|| json!([]));

    let row = sqlx::query(
        "INSERT INTO ui_saved_queries \
         (id, tenant_id, app_slug, name, description, sql, params, visibility, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
         RETURNING id, tenant_id, app_slug, name, description, sql, params, visibility, \
                   created_by, created_at, updated_at",
    )
    .bind(id)
    .bind(tenant.id)
    .bind(app_slug)
    .bind(name)
    .bind(&description)
    .bind(&req.sql)
    .bind(&params)
    .bind(&visibility)
    .bind(user_id)
    .fetch_one(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("create saved query failed: {e}")))?;

    Ok((StatusCode::CREATED, Json(row_to_saved_query(row))))
}

pub async fn update_saved_query(
    State(state): State<AppState>,
    principal: Principal,
    Path(query_id): Path<Uuid>,
    Query(query): Query<TenantOnlyQuery>,
    Json(req): Json<UpdateSavedQueryRequest>,
) -> Result<Json<SavedQueryRecord>, ApiError> {
    let (tenant, user_id, _) = resolve_ui_user(&state, &principal, query.tenant.as_deref()).await?;

    let existing = sqlx::query(
        "SELECT id, tenant_id, app_slug, name, description, sql, params, visibility, \
                created_by, created_at, updated_at \
         FROM ui_saved_queries WHERE id = $1 AND tenant_id = $2",
    )
    .bind(query_id)
    .bind(tenant.id)
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("lookup saved query failed: {e}")))?
    .ok_or_else(|| BrevityError::NotFound("saved query not found".to_owned()))?;

    let cur = row_to_saved_query(existing);
    if cur.visibility == "personal" && cur.created_by != user_id {
        return Err(BrevityError::Forbidden(
            "cannot modify another user's personal query".to_owned(),
        )
        .into());
    }

    let next_app = match req.app_slug {
        Some(Some(s)) if !s.trim().is_empty() => {
            let parsed = AppSlug::parse(&s)?;
            ensure_app_exists(&state, tenant.id, &parsed).await?;
            Some(parsed.as_str().to_owned())
        }
        Some(_) => None,
        None => cur.app_slug,
    };
    let next_name = match req.name {
        Some(n) => {
            let trimmed = n.trim().to_owned();
            if trimmed.is_empty() || trimmed.len() > 160 {
                return Err(BrevityError::Validation("invalid query name".to_owned()).into());
            }
            trimmed
        }
        None => cur.name,
    };
    let next_desc = req.description.unwrap_or(cur.description);
    let next_sql = match req.sql {
        Some(s) => {
            if s.trim().is_empty() {
                return Err(BrevityError::Validation("sql must not be empty".to_owned()).into());
            }
            s
        }
        None => cur.sql,
    };
    let next_params = req.params.unwrap_or(cur.params);
    let next_vis = match req.visibility {
        Some(v) => {
            if !matches!(v.as_str(), "shared" | "personal") {
                return Err(BrevityError::Validation(
                    "visibility must be shared or personal".to_owned(),
                )
                .into());
            }
            if v == "personal" && cur.created_by != user_id {
                return Err(BrevityError::Forbidden(
                    "only the query creator can make it personal".to_owned(),
                )
                .into());
            }
            v
        }
        None => cur.visibility,
    };

    let updated = sqlx::query(
        "UPDATE ui_saved_queries \
         SET app_slug = $1, name = $2, description = $3, sql = $4, params = $5, \
             visibility = $6, updated_at = now() \
         WHERE id = $7 AND tenant_id = $8 \
         RETURNING id, tenant_id, app_slug, name, description, sql, params, visibility, \
                   created_by, created_at, updated_at",
    )
    .bind(next_app)
    .bind(&next_name)
    .bind(&next_desc)
    .bind(&next_sql)
    .bind(&next_params)
    .bind(&next_vis)
    .bind(query_id)
    .bind(tenant.id)
    .fetch_one(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("update saved query failed: {e}")))?;

    Ok(Json(row_to_saved_query(updated)))
}

pub async fn delete_saved_query(
    State(state): State<AppState>,
    principal: Principal,
    Path(query_id): Path<Uuid>,
    Query(query): Query<TenantOnlyQuery>,
) -> Result<StatusCode, ApiError> {
    let (tenant, user_id, is_owner) =
        resolve_ui_user(&state, &principal, query.tenant.as_deref()).await?;

    let existing = sqlx::query(
        "SELECT visibility, created_by FROM ui_saved_queries WHERE id = $1 AND tenant_id = $2",
    )
    .bind(query_id)
    .bind(tenant.id)
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("lookup saved query failed: {e}")))?
    .ok_or_else(|| BrevityError::NotFound("saved query not found".to_owned()))?;

    let vis: String = existing.get("visibility");
    let created_by: Uuid = existing.get("created_by");
    let allowed = if vis == "personal" {
        created_by == user_id
    } else {
        created_by == user_id || is_owner
    };
    if !allowed {
        return Err(BrevityError::Forbidden(
            "only the creator or a tenant owner can delete this query".to_owned(),
        )
        .into());
    }

    sqlx::query("DELETE FROM ui_saved_queries WHERE id = $1 AND tenant_id = $2")
        .bind(query_id)
        .bind(tenant.id)
        .execute(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("delete saved query failed: {e}")))?;

    Ok(StatusCode::NO_CONTENT)
}

async fn resolve_ui_user(
    state: &AppState,
    principal: &Principal,
    tenant_query: Option<&str>,
) -> Result<(TenantView, Uuid, bool), BrevityError> {
    let user_id = match principal {
        Principal::User { user_id, .. } => *user_id,
        Principal::RootAdmin {
            user_id: Some(user_id),
        } => *user_id,
        _ => {
            return Err(BrevityError::Forbidden(
                "user session token required for UI resources".to_owned(),
            ));
        }
    };
    let ident = tenant_query
        .ok_or_else(|| BrevityError::Validation("tenant query parameter is required".to_owned()))?;
    let tenant = resolve_tenant(&state.control_pool, ident).await?;
    check_tenant_access(
        &state.control_pool,
        principal,
        &tenant,
        TenantAccess::MemberWrite,
    )
    .await?;

    let role: Option<String> = sqlx::query_scalar(
        "SELECT role FROM tenant_memberships WHERE tenant_id = $1 AND user_id = $2",
    )
    .bind(tenant.id)
    .bind(user_id)
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("membership lookup failed: {e}")))?;

    let is_owner = role.as_deref() == Some("owner") || principal.is_root_admin();
    Ok((tenant, user_id, is_owner))
}

async fn ensure_app_exists(
    state: &AppState,
    tenant_id: Uuid,
    app: &AppSlug,
) -> Result<(), BrevityError> {
    let exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM apps WHERE tenant_id = $1 AND slug = $2")
            .bind(tenant_id)
            .bind(app.as_str())
            .fetch_optional(&state.control_pool)
            .await
            .map_err(|e| BrevityError::Internal(format!("app lookup failed: {e}")))?;
    if exists.is_none() {
        return Err(BrevityError::NotFound(format!("app '{}' not found", app)));
    }
    Ok(())
}

fn row_to_view(r: sqlx::postgres::PgRow) -> UiViewRecord {
    UiViewRecord {
        id: r.get("id"),
        tenant_id: r.get("tenant_id"),
        app_slug: r.get("app_slug"),
        table_name: r.get("table_name"),
        name: r.get("name"),
        view_type: r.get("view_type"),
        visibility: r.get("visibility"),
        position: r.get("position"),
        config: r.get("config"),
        created_by: r.get("created_by"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}

fn row_to_saved_query(r: sqlx::postgres::PgRow) -> SavedQueryRecord {
    SavedQueryRecord {
        id: r.get("id"),
        tenant_id: r.get("tenant_id"),
        app_slug: r.get("app_slug"),
        name: r.get("name"),
        description: r.get("description"),
        sql: r.get("sql"),
        params: r.get("params"),
        visibility: r.get("visibility"),
        created_by: r.get("created_by"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}
