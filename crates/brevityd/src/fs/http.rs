use std::io::{SeekFrom, Write};
use std::time::Instant;

use axum::body::{to_bytes, Body};
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, HOST,
    IF_MATCH, LAST_MODIFIED, RANGE,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bytes::Bytes;
use chrono::{DateTime, Duration, Utc};
use futures_util::stream;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use uuid::Uuid;

use brevity_core::auth::{has_capability, Capability};
use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, TenantUid};

use crate::control::audit::OwnedAuditEntry;
use crate::control::auth::Principal;
use crate::control::tenants::{check_tenant_access, resolve_tenant, TenantAccess, TenantView};
use crate::control::{ApiError, AppState};
use crate::fs::jail::{AppJail, EntryKind, FsAttr, OpenOpts};

type HmacSha256 = Hmac<Sha256>;

const MAX_HTTP_FS_UPLOAD: usize = 64 * 1024 * 1024;
const STREAM_CHUNK_SIZE: usize = 64 * 1024;
const DEFAULT_FS_PRESIGN_TTL: i64 = 900;
const MAX_FS_PRESIGN_TTL: i64 = 3600;

#[derive(Debug, Deserialize)]
pub struct FsListQuery {
    pub tenant: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FsTenantQuery {
    pub tenant: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FsReadQuery {
    pub tenant: Option<String>,
    pub method: Option<String>,
    pub exp: Option<i64>,
    pub sig: Option<String>,
    pub download: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FsDeleteQuery {
    pub tenant: Option<String>,
    pub recursive: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct FsRenameRequest {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Deserialize)]
pub struct FsPresignRequest {
    pub method: Option<String>,
    pub ttl_secs: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct FsPresignResponse {
    pub url: String,
    pub path: String,
    pub method: String,
    pub expires_at: DateTime<Utc>,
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
    Path((app_param, rel_path)): Path<(String, String)>,
    Query(query): Query<FsReadQuery>,
    headers: HeaderMap,
    req: axum::extract::Request,
) -> Result<Response, ApiError> {
    let app = AppSlug::parse(&app_param)?;
    let clean_path = rel_path.trim_start_matches('/').to_owned();
    let (mut parts, _) = req.into_parts();
    let tenant = if query.sig.is_some() {
        verify_fs_presign(&state, &query, "GET", &app, &clean_path).await?
    } else {
        let principal = Principal::from_request_parts(&mut parts, &state).await?;
        resolve_fs_context(&state, &principal, query.tenant.as_deref(), &app, false).await?
    };

    let tid = TenantUid::parse(&tenant.uid)?;
    let jail = AppJail::open(&state.config.fs_root, &tid, &app).map_err(map_io_err)?;
    let (std_file, attr) = jail
        .open_file(
            &clean_path,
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

    let total_size = attr.size;
    let etag = format_etag(&attr);
    let mime = infer_content_type(&clean_path);

    let mut out_headers = HeaderMap::new();
    if let Ok(hv) = HeaderValue::from_str(mime) {
        out_headers.insert(CONTENT_TYPE, hv);
    }
    if let Ok(hv) = HeaderValue::from_str(&etag) {
        out_headers.insert(ETAG, hv);
    }
    out_headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Some(dt) = DateTime::from_timestamp(attr.mtime_sec, attr.mtime_nsec) {
        if let Ok(hv) = HeaderValue::from_str(&dt.to_rfc2822()) {
            out_headers.insert(LAST_MODIFIED, hv);
        }
    }
    if matches!(query.download.as_deref(), Some("1" | "true")) {
        let filename = clean_path
            .rsplit('/')
            .next()
            .unwrap_or("download")
            .replace('"', "");
        if let Ok(hv) = HeaderValue::from_str(&format!(r#"attachment; filename="{filename}""#)) {
            out_headers.insert(CONTENT_DISPOSITION, hv);
        }
    }

    let range_hdr = headers.get(RANGE).and_then(|v| v.to_str().ok());
    let (status, start, len) = if let Some(raw_range) = range_hdr {
        match parse_single_range(raw_range, total_size) {
            Some((s, e)) => {
                let slice_len = e - s + 1;
                if let Ok(hv) = HeaderValue::from_str(&format!("bytes {s}-{e}/{total_size}")) {
                    out_headers.insert(CONTENT_RANGE, hv);
                }
                (StatusCode::PARTIAL_CONTENT, s, slice_len)
            }
            None => {
                if let Ok(hv) = HeaderValue::from_str(&format!("bytes */{total_size}")) {
                    out_headers.insert(CONTENT_RANGE, hv);
                }
                return Ok((
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    out_headers,
                    Body::empty(),
                )
                    .into_response());
            }
        }
    } else {
        (StatusCode::OK, 0, total_size)
    };

    if let Ok(hv) = HeaderValue::from_str(&len.to_string()) {
        out_headers.insert(CONTENT_LENGTH, hv);
    }

    let mut file = tokio::fs::File::from_std(std_file);
    if start > 0 {
        file.seek(SeekFrom::Start(start))
            .await
            .map_err(map_io_err)?;
    }

    let body_stream = stream::try_unfold((file, len), |(mut f, remaining)| async move {
        if remaining == 0 {
            return Ok::<Option<(Bytes, (tokio::fs::File, u64))>, std::io::Error>(None);
        }
        let to_read = (remaining as usize).min(STREAM_CHUNK_SIZE);
        let mut buf = vec![0u8; to_read];
        let n = f.read(&mut buf).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.truncate(n);
        Ok(Some((Bytes::from(buf), (f, remaining - n as u64))))
    });

    Ok((status, out_headers, Body::from_stream(body_stream)).into_response())
}

pub async fn presign_file(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, rel_path)): Path<(String, String)>,
    Query(query): Query<FsTenantQuery>,
    headers: HeaderMap,
    Json(req): Json<FsPresignRequest>,
) -> Result<Json<FsPresignResponse>, ApiError> {
    let app = AppSlug::parse(&app_param)?;
    let clean_path = rel_path.trim_start_matches('/').to_owned();
    if clean_path.is_empty() {
        return Err(BrevityError::Validation("file path is required".to_owned()).into());
    }
    let method = req.method.as_deref().unwrap_or("GET").to_ascii_uppercase();
    if method != "GET" {
        return Err(BrevityError::Validation("fs presign supports GET only".to_owned()).into());
    }

    let tenant =
        resolve_fs_context(&state, &principal, query.tenant.as_deref(), &app, false).await?;
    let ttl = req
        .ttl_secs
        .unwrap_or(DEFAULT_FS_PRESIGN_TTL)
        .clamp(1, MAX_FS_PRESIGN_TTL);
    let expires_at = Utc::now() + Duration::seconds(ttl);
    let exp = expires_at.timestamp();
    let sig = compute_fs_presign_sig(&state, &tenant.uid, app.as_str(), &clean_path, &method, exp)?;

    let path = format!(
        "/v1/apps/{}/fs/file/{}?tenant={}&method={}&exp={}&sig={}",
        app, clean_path, tenant.uid, method, exp, sig
    );
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|s| matches!(*s, "http" | "https"))
        .unwrap_or("http");
    let url = match headers.get(HOST).and_then(|v| v.to_str().ok()) {
        Some(host) => format!("{scheme}://{host}{path}"),
        None => path.clone(),
    };

    Ok(Json(FsPresignResponse {
        url,
        path,
        method,
        expires_at,
    }))
}

pub async fn write_file(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, rel_path)): Path<(String, String)>,
    Query(query): Query<FsTenantQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let start = Instant::now();
    let app = AppSlug::parse(&app_param)?;
    let tenant =
        resolve_fs_context(&state, &principal, query.tenant.as_deref(), &app, true).await?;
    let tid = TenantUid::parse(&tenant.uid)?;
    let bytes = to_bytes(body, MAX_HTTP_FS_UPLOAD)
        .await
        .map_err(|e| BrevityError::Validation(format!("body too large or unreadable: {e}")))?;

    let jail = AppJail::open(&state.config.fs_root, &tid, &app).map_err(map_io_err)?;

    if let Some(if_match) = headers.get(IF_MATCH).and_then(|v| v.to_str().ok()) {
        let expected = if_match.trim();
        if expected != "*" {
            if let Ok(cur_attr) = jail.getattr(&rel_path) {
                let current_etag = format_etag(&cur_attr);
                if normalize_etag(expected) != normalize_etag(&current_etag) {
                    return Ok((
                        StatusCode::PRECONDITION_FAILED,
                        Json(json!({
                            "error": "conflict",
                            "message": "file modified since read",
                            "current_etag": current_etag,
                        })),
                    )
                        .into_response());
                }
            }
        }
    }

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
    drop(file);

    let new_attr = jail.getattr(&rel_path).map_err(map_io_err)?;
    let new_etag = format_etag(&new_attr);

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

    let mut out_headers = HeaderMap::new();
    if let Ok(hv) = HeaderValue::from_str(&new_etag) {
        out_headers.insert(ETAG, hv);
    }

    Ok((
        StatusCode::OK,
        out_headers,
        Json(json!({
            "path": rel_path,
            "size": bytes.len(),
            "etag": new_etag,
            "mtime_sec": new_attr.mtime_sec,
        })),
    )
        .into_response())
}

pub async fn rename_path(
    State(state): State<AppState>,
    principal: Principal,
    Path(app_param): Path<String>,
    Query(query): Query<FsTenantQuery>,
    Json(req): Json<FsRenameRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let start = Instant::now();
    let app = AppSlug::parse(&app_param)?;
    let tenant =
        resolve_fs_context(&state, &principal, query.tenant.as_deref(), &app, true).await?;
    let tid = TenantUid::parse(&tenant.uid)?;
    let jail = AppJail::open(&state.config.fs_root, &tid, &app).map_err(map_io_err)?;
    jail.rename(&req.from, &req.to).map_err(map_io_err)?;

    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: Some(app.as_str().to_owned()),
        surface: "fs_http",
        action: "rename".to_owned(),
        resource: format!("{} -> {}", req.from, req.to),
        status_code: 200,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({}),
    });

    Ok(Json(json!({ "from": req.from, "to": req.to })))
}

pub async fn delete_path(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, rel_path)): Path<(String, String)>,
    Query(query): Query<FsDeleteQuery>,
) -> Result<StatusCode, ApiError> {
    let start = Instant::now();
    let app = AppSlug::parse(&app_param)?;
    let tenant =
        resolve_fs_context(&state, &principal, query.tenant.as_deref(), &app, true).await?;
    let tid = TenantUid::parse(&tenant.uid)?;
    let jail = AppJail::open(&state.config.fs_root, &tid, &app).map_err(map_io_err)?;
    let attr = jail.getattr(&rel_path).map_err(map_io_err)?;
    if attr.kind == EntryKind::Dir {
        if query.recursive.unwrap_or(false) {
            jail.remove_tree(&rel_path).map_err(map_io_err)?;
        } else {
            jail.rmdir(&rel_path).map_err(map_io_err)?;
        }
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
        meta: json!({ "recursive": query.recursive.unwrap_or(false) }),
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

async fn verify_fs_presign(
    state: &AppState,
    query: &FsReadQuery,
    expected_method: &str,
    app: &AppSlug,
    rel_path: &str,
) -> Result<TenantView, BrevityError> {
    let sig = query
        .sig
        .as_deref()
        .ok_or_else(|| BrevityError::Unauthorized("missing presign signature".to_owned()))?;
    let exp = query
        .exp
        .ok_or_else(|| BrevityError::Unauthorized("missing presign expiry".to_owned()))?;
    let method = query
        .method
        .as_deref()
        .unwrap_or("GET")
        .to_ascii_uppercase();
    if method != expected_method {
        return Err(BrevityError::Forbidden(
            "presigned URL method mismatch".to_owned(),
        ));
    }
    if exp < Utc::now().timestamp() {
        return Err(BrevityError::Unauthorized(
            "presigned URL expired".to_owned(),
        ));
    }
    let tenant_ident = query
        .tenant
        .as_deref()
        .ok_or_else(|| BrevityError::Unauthorized("missing presign tenant".to_owned()))?;
    let tenant = resolve_tenant(&state.control_pool, tenant_ident).await?;
    let expected =
        compute_fs_presign_sig(state, &tenant.uid, app.as_str(), rel_path, &method, exp)?;
    let matched: bool = expected.as_bytes().ct_eq(sig.as_bytes()).into();
    if !matched {
        return Err(BrevityError::Unauthorized(
            "invalid presign signature".to_owned(),
        ));
    }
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

fn compute_fs_presign_sig(
    state: &AppState,
    tenant_uid: &str,
    app: &str,
    rel_path: &str,
    method: &str,
    exp: i64,
) -> Result<String, BrevityError> {
    let key_bytes = state
        .config
        .master_key
        .derive_subkey(b"brevity-fs-presign-v1:");
    let mut mac = <HmacSha256 as Mac>::new_from_slice(&key_bytes)
        .map_err(|e| BrevityError::Internal(format!("fs presign hmac init: {e}")))?;
    let payload = format!("{tenant_uid}:{app}:{rel_path}:{method}:{exp}");
    mac.update(Sha256::digest(payload.as_bytes()).as_slice());
    Ok(hex::encode(mac.finalize().into_bytes()))
}

fn format_etag(attr: &FsAttr) -> String {
    format!(
        r#""{}-{}-{}-{}""#,
        attr.ino, attr.size, attr.mtime_sec, attr.mtime_nsec
    )
}

fn normalize_etag(raw: &str) -> &str {
    raw.trim().trim_start_matches("W/").trim_matches('"')
}

fn parse_single_range(header: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let spec = header.strip_prefix("bytes=")?.trim();
    if spec.contains(',') {
        return None;
    }
    let (start_s, end_s) = spec.split_once('-')?;
    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: u64 = start_s.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if end_s.is_empty() {
        total - 1
    } else {
        let parsed: u64 = end_s.parse().ok()?;
        parsed.min(total - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

fn infer_content_type(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "txt" | "log" | "env" | "gitignore" => "text/plain; charset=utf-8",
        "md" | "markdown" => "text/markdown; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "toml" | "brevity" => "application/toml; charset=utf-8",
        "yaml" | "yml" => "text/yaml; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "ts" | "tsx" | "jsx" => "text/plain; charset=utf-8",
        "py" | "rs" | "go" | "sh" | "sql" | "c" | "h" | "cpp" | "java" | "rb" => {
            "text/plain; charset=utf-8"
        }
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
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
