use std::io::{Read, Write};
use std::time::Instant;

use axum::body::{to_bytes, Body};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use brevity_core::auth::{has_capability, Capability};
use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, TenantUid};

use crate::control::audit::OwnedAuditEntry;
use crate::control::auth::Principal;
use crate::control::tenants::{check_tenant_access, resolve_tenant, TenantAccess, TenantView};
use crate::control::{ApiError, AppState};
use crate::fs::jail::{AppJail, EntryKind, OpenOpts};

const MAX_HTTP_FS_UPLOAD: usize = 64 * 1024 * 1024;

#[derive(Debug, Deserialize)]
pub struct FsListQuery {
    pub tenant: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FsTenantQuery {
    pub tenant: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct HttpDirEntry {
    pub name: String,
    pub kind: &'static str,
    pub size: u64,
    pub mode: u32,
    pub mtime_sec: i64,
}

pub async fn list_dir(
    State(state): State<AppState>,
    principal: Principal,
    Path(app_param): Path<String>,
    Query(query): Query<FsListQuery>,
) -> Result<Json<Vec<HttpDirEntry>>, ApiError> {
    let app = AppSlug::parse(&app_param)?;
    let tenant =
        resolve_fs_context(&state, &principal, query.tenant.as_deref(), &app, false).await?;
    let tid = TenantUid::parse(&tenant.uid)?;
    let jail = AppJail::open(&state.config.fs_root, &tid, &app).map_err(map_io_err)?;
    let rel = query.path.as_deref().unwrap_or("");
    let entries = jail.readdir_plus(rel).map_err(map_io_err)?;
    let out = entries
        .into_iter()
        .map(|(name, a)| HttpDirEntry {
            name,
            kind: match a.kind {
                EntryKind::File => "file",
                EntryKind::Dir => "dir",
                EntryKind::Symlink => "symlink",
            },
            size: a.size,
            mode: a.mode,
            mtime_sec: a.mtime_sec,
        })
        .collect();
    Ok(Json(out))
}

pub async fn read_file(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, rel_path)): Path<(String, String)>,
    Query(query): Query<FsTenantQuery>,
) -> Result<Response, ApiError> {
    let app = AppSlug::parse(&app_param)?;
    let tenant =
        resolve_fs_context(&state, &principal, query.tenant.as_deref(), &app, false).await?;
    let tid = TenantUid::parse(&tenant.uid)?;
    let jail = AppJail::open(&state.config.fs_root, &tid, &app).map_err(map_io_err)?;
    let (mut file, _) = jail
        .open_file(
            &rel_path,
            OpenOpts {
                read: true,
                write: false,
                create: false,
                exclusive: false,
                truncate: false,
                append: false,
                mode: 0,
            },
        )
        .map_err(map_io_err)?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).map_err(map_io_err)?;
    Ok((StatusCode::OK, buf).into_response())
}

pub async fn write_file(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, rel_path)): Path<(String, String)>,
    Query(query): Query<FsTenantQuery>,
    body: Body,
) -> Result<Json<serde_json::Value>, ApiError> {
    let start = Instant::now();
    let app = AppSlug::parse(&app_param)?;
    let tenant =
        resolve_fs_context(&state, &principal, query.tenant.as_deref(), &app, true).await?;
    let tid = TenantUid::parse(&tenant.uid)?;
    let bytes = to_bytes(body, MAX_HTTP_FS_UPLOAD)
        .await
        .map_err(|e| BrevityError::Validation(format!("body too large or unreadable: {e}")))?;

    let jail = AppJail::open(&state.config.fs_root, &tid, &app).map_err(map_io_err)?;
    let (mut file, _) = jail
        .open_file(
            &rel_path,
            OpenOpts {
                read: false,
                write: true,
                create: true,
                exclusive: false,
                truncate: true,
                append: false,
                mode: 0o644,
            },
        )
        .map_err(map_io_err)?;
    file.write_all(&bytes).map_err(map_io_err)?;
    file.sync_data().map_err(map_io_err)?;

    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: Some(app.as_str().to_owned()),
        surface: "fs_http",
        action: "write".to_owned(),
        resource: rel_path.clone(),
        status_code: 200,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({ "bytes": bytes.len() }),
    });

    Ok(Json(json!({ "path": rel_path, "size": bytes.len() })))
}

pub async fn delete_path(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, rel_path)): Path<(String, String)>,
    Query(query): Query<FsTenantQuery>,
) -> Result<StatusCode, ApiError> {
    let start = Instant::now();
    let app = AppSlug::parse(&app_param)?;
    let tenant =
        resolve_fs_context(&state, &principal, query.tenant.as_deref(), &app, true).await?;
    let tid = TenantUid::parse(&tenant.uid)?;
    let jail = AppJail::open(&state.config.fs_root, &tid, &app).map_err(map_io_err)?;
    let attr = jail.getattr(&rel_path).map_err(map_io_err)?;
    if attr.kind == EntryKind::Dir {
        jail.rmdir(&rel_path).map_err(map_io_err)?;
    } else {
        jail.unlink(&rel_path).map_err(map_io_err)?;
    }

    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: Some(app.as_str().to_owned()),
        surface: "fs_http",
        action: "delete".to_owned(),
        resource: rel_path,
        status_code: 204,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({}),
    });

    Ok(StatusCode::NO_CONTENT)
}

pub async fn mkdir_path(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, rel_path)): Path<(String, String)>,
    Query(query): Query<FsTenantQuery>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let start = Instant::now();
    let app = AppSlug::parse(&app_param)?;
    let tenant =
        resolve_fs_context(&state, &principal, query.tenant.as_deref(), &app, true).await?;
    let tid = TenantUid::parse(&tenant.uid)?;
    let jail = AppJail::open(&state.config.fs_root, &tid, &app).map_err(map_io_err)?;
    jail.ensure_dir_tree(&rel_path).map_err(map_io_err)?;

    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: Some(app.as_str().to_owned()),
        surface: "fs_http",
        action: "mkdir".to_owned(),
        resource: rel_path.clone(),
        status_code: 201,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({}),
    });

    Ok((StatusCode::CREATED, Json(json!({ "path": rel_path }))))
}

async fn resolve_fs_context(
    state: &AppState,
    principal: &Principal,
    tenant_query: Option<&str>,
    app: &AppSlug,
    require_write: bool,
) -> Result<TenantView, BrevityError> {
    let tenant = match principal {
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
            if !tok.app_scopes.allows(app) {
                return Err(BrevityError::Forbidden(format!(
                    "token is not scoped for app '{}'",
                    app
                )));
            }
            let needed = if require_write {
                Capability::FsWrite
            } else {
                Capability::FsRead
            };
            if !has_capability(&tok.capabilities, needed) {
                return Err(BrevityError::Forbidden(format!(
                    "{needed} capability required"
                )));
            }
            tenant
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
            tenant
        }
    };

    let exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM apps WHERE tenant_id = $1 AND slug = $2")
            .bind(tenant.id)
            .bind(app.as_str())
            .fetch_optional(&state.control_pool)
            .await
            .map_err(|e| BrevityError::Internal(format!("app lookup failed: {e}")))?;
    if exists.is_none() {
        return Err(BrevityError::NotFound(format!("app '{}' not found", app)));
    }

    Ok(tenant)
}

fn map_io_err(err: std::io::Error) -> ApiError {
    let brevity_err = match err.raw_os_error() {
        Some(libc::ENOENT) => BrevityError::NotFound(err.to_string()),
        Some(libc::EACCES | libc::EPERM) => BrevityError::Forbidden(err.to_string()),
        Some(libc::EEXIST) => BrevityError::Conflict(err.to_string()),
        Some(libc::ELOOP | libc::EISDIR | libc::ENOTDIR | libc::EINVAL | libc::ENOTEMPTY) => {
            BrevityError::Validation(err.to_string())
        }
        _ => BrevityError::Internal(err.to_string()),
    };
    brevity_err.into()
}
