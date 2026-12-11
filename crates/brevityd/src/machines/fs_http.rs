use std::time::{Duration, Instant};

use axum::body::{to_bytes, Body};
use axum::extract::{Path, Query, State};
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, HOST,
    IF_MATCH, LAST_MODIFIED, RANGE,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bytes::Bytes;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::Row;
use subtle::ConstantTimeEq;

use brevity_core::auth::Capability;
use brevity_core::error::BrevityError;
use brevity_core::ids::MachineSlug;
use brevity_proto::fs::{
    FileAttr, FileKind, HandleRequest, MkdirRequest, OpenRequest, PathRequest, ReadDirRequest,
    ReadRequest, RenameRequest, WriteRequest,
};
use brevity_proto::machine::{
    fs_op_request, fs_op_response, unary_request, unary_response, ActorMeta,
    DeleteRecursiveRequest, FsOpRequest, FsOpResponse,
};

use crate::control::audit::OwnedAuditEntry;
use crate::control::auth::{OptionalPrincipal, Principal};
use crate::control::tenants::resolve_tenant;
use crate::control::AppState;
use crate::machines::exec::{build_actor_meta, rpc_error_to_api};
use crate::machines::http::{resolve_machine_access, MachineView};
use crate::machines::leases::check_lease_conflict;
use crate::machines::MachineApiError;

type HmacSha256 = Hmac<Sha256>;

const MAX_HTTP_FS_UPLOAD: usize = 64 * 1024 * 1024;
const FS_RPC_CHUNK: usize = 512 * 1024;
const FS_RPC_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_PRESIGN_TTL: i64 = 900;
const MAX_PRESIGN_TTL: i64 = 3600;

#[derive(Debug, Default, Deserialize)]
pub struct MachineFsListQuery {
    pub tenant: Option<String>,
    #[serde(default)]
    pub wait: u64,
    pub path: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct MachineFsReadQuery {
    pub tenant: Option<String>,
    #[serde(default)]
    pub wait: u64,
    pub download: Option<String>,
    pub method: Option<String>,
    pub exp: Option<i64>,
    pub sig: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct MachineFsPresignRequest {
    pub method: Option<String>,
    pub ttl_secs: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct MachineFsPresignResponse {
    pub url: String,
    pub path: String,
    pub method: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Default, Deserialize)]
pub struct MachineFsWriteQuery {
    pub tenant: Option<String>,
    #[serde(default)]
    pub wait: u64,
}

#[derive(Debug, Default, Deserialize)]
pub struct MachineFsDeleteQuery {
    pub tenant: Option<String>,
    #[serde(default)]
    pub wait: u64,
    #[serde(default)]
    pub recursive: bool,
}

#[derive(Debug, Deserialize)]
pub struct MachineFsRenameBody {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Serialize)]
pub struct MachineDirEntry {
    pub name: String,
    pub kind: &'static str,
    pub size: u64,
    pub mode: u32,
    pub mtime_sec: i64,
}

pub async fn list_dir(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<MachineFsListQuery>,
) -> Result<Json<Vec<MachineDirEntry>>, MachineApiError> {
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineFsRead,
    )
    .await?;
    let session = require_online(&state, &machine, query.wait).await?;
    let actor = build_actor_meta(tenant.id, &principal);

    let reply = call_fs_op(
        &state,
        &session,
        actor,
        fs_op_request::Op::ReadDirPlus(ReadDirRequest {
            path: query.path.unwrap_or_default(),
        }),
    )
    .await?;

    let entries = match reply.reply {
        Some(fs_op_response::Reply::ReadDir(r)) => r.entries,
        _ => return Err(BrevityError::Internal("unexpected fs readdir reply".to_owned()).into()),
    };

    let out = entries
        .into_iter()
        .filter_map(|e| {
            let a = e.attr?;
            let kind = match FileKind::try_from(a.kind).unwrap_or(FileKind::File) {
                FileKind::Dir => "dir",
                FileKind::Symlink => "symlink",
                _ => "file",
            };
            Some(MachineDirEntry {
                name: e.name,
                kind,
                size: a.size,
                mode: a.mode,
                mtime_sec: a.mtime_sec,
            })
        })
        .collect();
    Ok(Json(out))
}

pub async fn read_file(
    State(state): State<AppState>,
    OptionalPrincipal(opt_principal): OptionalPrincipal,
    Path((machine_slug, rel_path)): Path<(String, String)>,
    Query(query): Query<MachineFsReadQuery>,
    headers: HeaderMap,
) -> Result<Response, MachineApiError> {
    let clean_path = rel_path.trim_start_matches('/').to_owned();
    let (machine, actor) = if let Some(principal) = opt_principal {
        let (tenant, machine) = resolve_machine_access(
            &state,
            &principal,
            query.tenant.as_deref(),
            &machine_slug,
            Capability::MachineFsRead,
        )
        .await?;
        let actor = build_actor_meta(tenant.id, &principal);
        (machine, actor)
    } else if query.sig.is_some() {
        let (tenant, machine) =
            verify_machine_fs_presign(&state, &query, "GET", &machine_slug, &clean_path).await?;
        let actor = ActorMeta {
            tenant_id: tenant.id.to_string(),
            user_id: String::new(),
            agent_id: String::new(),
            token_id: String::new(),
            capabilities: vec!["machine:fs:read".to_owned()],
        };
        (machine, actor)
    } else {
        return Err(BrevityError::Unauthorized("missing authorization header".to_owned()).into());
    };
    let session = require_online(&state, &machine, query.wait).await?;

    let open_reply = call_fs_op(
        &state,
        &session,
        actor.clone(),
        fs_op_request::Op::Open(OpenRequest {
            path: clean_path.clone(),
            read: true,
            write: false,
            create: false,
            exclusive: false,
            truncate: false,
            append: false,
            mode: 0,
        }),
    )
    .await?;
    let (handle_id, attr) = match open_reply.reply {
        Some(fs_op_response::Reply::Open(o)) => (
            o.handle_id,
            o.attr
                .ok_or_else(|| BrevityError::Internal("missing attr on open".to_owned()))?,
        ),
        _ => return Err(BrevityError::Internal("unexpected fs open reply".to_owned()).into()),
    };

    let total_size = attr.size;
    let etag = format_etag(&attr);
    let mut out_headers = HeaderMap::new();
    if let Ok(hv) = HeaderValue::from_str(infer_content_type(&clean_path)) {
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
                let _ = call_fs_op(
                    &state,
                    &session,
                    actor,
                    fs_op_request::Op::Release(HandleRequest { handle_id }),
                )
                .await;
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

    let mut data = Vec::with_capacity(len.min(MAX_HTTP_FS_UPLOAD as u64) as usize);
    let mut offset = start;
    let mut remaining = len;
    let mut read_err: Option<MachineApiError> = None;

    while remaining > 0 {
        let want = (remaining as usize).min(FS_RPC_CHUNK) as u32;
        match call_fs_op(
            &state,
            &session,
            actor.clone(),
            fs_op_request::Op::Read(ReadRequest {
                handle_id,
                offset,
                size: want,
            }),
        )
        .await
        {
            Ok(FsOpResponse {
                reply: Some(fs_op_response::Reply::Read(r)),
            }) => {
                if r.data.is_empty() {
                    break;
                }
                let got = r.data.len() as u64;
                data.extend_from_slice(&r.data);
                offset += got;
                remaining = remaining.saturating_sub(got);
            }
            Ok(_) => {
                read_err =
                    Some(BrevityError::Internal("unexpected fs read reply".to_owned()).into());
                break;
            }
            Err(err) => {
                read_err = Some(err);
                break;
            }
        }
    }

    let _ = call_fs_op(
        &state,
        &session,
        actor,
        fs_op_request::Op::Release(HandleRequest { handle_id }),
    )
    .await;

    if let Some(err) = read_err {
        return Err(err);
    }

    if let Ok(hv) = HeaderValue::from_str(&data.len().to_string()) {
        out_headers.insert(CONTENT_LENGTH, hv);
    }
    Ok((status, out_headers, Body::from(Bytes::from(data))).into_response())
}

pub async fn presign_file(
    State(state): State<AppState>,
    principal: Principal,
    Path((machine_slug, rel_path)): Path<(String, String)>,
    Query(query): Query<MachineFsWriteQuery>,
    headers: HeaderMap,
    Json(req): Json<MachineFsPresignRequest>,
) -> Result<Json<MachineFsPresignResponse>, MachineApiError> {
    let clean_path = rel_path.trim_start_matches('/').to_owned();
    if clean_path.is_empty() {
        return Err(BrevityError::Validation("file path is required".to_owned()).into());
    }
    let method = req.method.as_deref().unwrap_or("GET").to_ascii_uppercase();
    if method != "GET" {
        return Err(
            BrevityError::Validation("machine fs presign supports GET only".to_owned()).into(),
        );
    }

    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineFsRead,
    )
    .await?;
    let ttl = req
        .ttl_secs
        .unwrap_or(DEFAULT_PRESIGN_TTL)
        .clamp(1, MAX_PRESIGN_TTL);
    let expires_at = Utc::now() + ChronoDuration::seconds(ttl);
    let exp = expires_at.timestamp();
    let sig = compute_machine_fs_presign_sig(
        &state,
        &tenant.uid,
        &machine.slug,
        &clean_path,
        &method,
        exp,
    )?;

    let path = format!(
        "/v1/machines/{}/fs/file/{}?tenant={}&method={}&exp={}&sig={}",
        machine.slug, clean_path, tenant.uid, method, exp, sig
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

    Ok(Json(MachineFsPresignResponse {
        url,
        path,
        method,
        expires_at,
    }))
}

async fn verify_machine_fs_presign(
    state: &AppState,
    query: &MachineFsReadQuery,
    expected_method: &str,
    machine_slug_raw: &str,
    clean_path: &str,
) -> Result<(crate::control::tenants::TenantView, MachineView), MachineApiError> {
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
        return Err(BrevityError::Forbidden("presigned URL method mismatch".to_owned()).into());
    }
    if exp < Utc::now().timestamp() {
        return Err(BrevityError::Unauthorized("presigned URL expired".to_owned()).into());
    }
    let tenant_ident = query
        .tenant
        .as_deref()
        .ok_or_else(|| BrevityError::Unauthorized("missing presign tenant".to_owned()))?;
    let tenant = resolve_tenant(&state.control_pool, tenant_ident).await?;
    let slug = MachineSlug::parse(machine_slug_raw)?;
    let expected = compute_machine_fs_presign_sig(
        state,
        &tenant.uid,
        slug.as_str(),
        clean_path,
        &method,
        exp,
    )?;
    let matched: bool = expected.as_bytes().ct_eq(sig.as_bytes()).into();
    if !matched {
        return Err(BrevityError::Unauthorized("invalid presign signature".to_owned()).into());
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

    let app_scopes = serde_json::from_value(row.get("app_scopes"))
        .map_err(|e| BrevityError::Internal(format!("corrupt machine app_scopes: {e}")))?;
    let machine = MachineView {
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
    };
    Ok((tenant, machine))
}

fn compute_machine_fs_presign_sig(
    state: &AppState,
    tenant_uid: &str,
    machine_slug: &str,
    clean_path: &str,
    method: &str,
    exp: i64,
) -> Result<String, BrevityError> {
    let key_bytes = state
        .config
        .master_key
        .derive_subkey(b"brevity-machine-fs-presign-v1:");
    let mut mac = <HmacSha256 as Mac>::new_from_slice(&key_bytes)
        .map_err(|e| BrevityError::Internal(format!("machine fs presign hmac init: {e}")))?;
    let payload = format!("{tenant_uid}:{machine_slug}:{clean_path}:{method}:{exp}");
    mac.update(Sha256::digest(payload.as_bytes()).as_slice());
    Ok(hex::encode(mac.finalize().into_bytes()))
}

pub async fn write_file(
    State(state): State<AppState>,
    principal: Principal,
    Path((machine_slug, rel_path)): Path<(String, String)>,
    Query(query): Query<MachineFsWriteQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, MachineApiError> {
    let start = Instant::now();
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineFsWrite,
    )
    .await?;
    check_lease_conflict(&state.control_pool, machine.id, &principal, "fs").await?;
    let session = require_online(&state, &machine, query.wait).await?;
    let actor = build_actor_meta(tenant.id, &principal);
    let clean_path = rel_path.trim_start_matches('/').to_owned();

    if let Some(if_match) = headers
        .get(IF_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "*")
    {
        if let Ok(FsOpResponse {
            reply: Some(fs_op_response::Reply::Attr(a)),
        }) = call_fs_op(
            &state,
            &session,
            actor.clone(),
            fs_op_request::Op::GetAttr(PathRequest {
                path: clean_path.clone(),
            }),
        )
        .await
        {
            if let Some(attr) = a.attr {
                let current_etag = format_etag(&attr);
                if normalize_etag(if_match) != normalize_etag(&current_etag) {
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

    let bytes = to_bytes(body, MAX_HTTP_FS_UPLOAD)
        .await
        .map_err(|e| BrevityError::Validation(format!("body too large or unreadable: {e}")))?;

    let open_reply = call_fs_op(
        &state,
        &session,
        actor.clone(),
        fs_op_request::Op::Open(OpenRequest {
            path: clean_path.clone(),
            read: false,
            write: true,
            create: true,
            exclusive: false,
            truncate: true,
            append: false,
            mode: 0o644,
        }),
    )
    .await?;
    let handle_id = match open_reply.reply {
        Some(fs_op_response::Reply::Open(o)) => o.handle_id,
        _ => return Err(BrevityError::Internal("unexpected fs open reply".to_owned()).into()),
    };

    let mut offset: u64 = 0;
    let mut write_err: Option<MachineApiError> = None;
    for chunk in bytes.chunks(FS_RPC_CHUNK) {
        match call_fs_op(
            &state,
            &session,
            actor.clone(),
            fs_op_request::Op::Write(WriteRequest {
                handle_id,
                offset,
                data: chunk.to_vec(),
            }),
        )
        .await
        {
            Ok(_) => offset += chunk.len() as u64,
            Err(err) => {
                write_err = Some(err);
                break;
            }
        }
    }

    if write_err.is_none() {
        let _ = call_fs_op(
            &state,
            &session,
            actor.clone(),
            fs_op_request::Op::Flush(HandleRequest { handle_id }),
        )
        .await;
    }
    let _ = call_fs_op(
        &state,
        &session,
        actor.clone(),
        fs_op_request::Op::Release(HandleRequest { handle_id }),
    )
    .await;

    if let Some(err) = write_err {
        return Err(err);
    }

    let attr = match call_fs_op(
        &state,
        &session,
        actor,
        fs_op_request::Op::GetAttr(PathRequest {
            path: clean_path.clone(),
        }),
    )
    .await?
    .reply
    {
        Some(fs_op_response::Reply::Attr(a)) => a
            .attr
            .ok_or_else(|| BrevityError::Internal("missing attr after write".to_owned()))?,
        _ => return Err(BrevityError::Internal("unexpected getattr reply".to_owned()).into()),
    };

    let etag = format_etag(&attr);
    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: None,
        surface: "machine_fs",
        action: "write".to_owned(),
        resource: format!("{}:{}", machine.slug, clean_path),
        status_code: 200,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({ "size": attr.size }),
    });

    let mut out_headers = HeaderMap::new();
    if let Ok(hv) = HeaderValue::from_str(&etag) {
        out_headers.insert(ETAG, hv);
    }
    Ok((
        StatusCode::OK,
        out_headers,
        Json(json!({
            "path": clean_path,
            "size": attr.size,
            "etag": etag,
            "mtime_sec": attr.mtime_sec,
        })),
    )
        .into_response())
}

pub async fn delete_path(
    State(state): State<AppState>,
    principal: Principal,
    Path((machine_slug, rel_path)): Path<(String, String)>,
    Query(query): Query<MachineFsDeleteQuery>,
) -> Result<StatusCode, MachineApiError> {
    let start = Instant::now();
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineFsWrite,
    )
    .await?;
    check_lease_conflict(&state.control_pool, machine.id, &principal, "fs").await?;
    let session = require_online(&state, &machine, query.wait).await?;
    let actor = build_actor_meta(tenant.id, &principal);
    let clean_path = rel_path.trim_start_matches('/').to_owned();

    if query.recursive {
        call_fs_op(
            &state,
            &session,
            actor,
            fs_op_request::Op::DeleteRecursive(DeleteRecursiveRequest {
                path: clean_path.clone(),
            }),
        )
        .await?;
    } else {
        let attr = match call_fs_op(
            &state,
            &session,
            actor.clone(),
            fs_op_request::Op::GetAttr(PathRequest {
                path: clean_path.clone(),
            }),
        )
        .await?
        .reply
        {
            Some(fs_op_response::Reply::Attr(a)) => a
                .attr
                .ok_or_else(|| BrevityError::NotFound("path not found".to_owned()))?,
            _ => return Err(BrevityError::Internal("unexpected getattr reply".to_owned()).into()),
        };
        let op = if FileKind::try_from(attr.kind) == Ok(FileKind::Dir) {
            fs_op_request::Op::Rmdir(PathRequest {
                path: clean_path.clone(),
            })
        } else {
            fs_op_request::Op::Unlink(PathRequest {
                path: clean_path.clone(),
            })
        };
        call_fs_op(&state, &session, actor, op).await?;
    }

    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: None,
        surface: "machine_fs",
        action: "delete".to_owned(),
        resource: format!("{}:{}", machine.slug, clean_path),
        status_code: 204,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({ "recursive": query.recursive }),
    });

    Ok(StatusCode::NO_CONTENT)
}

pub async fn mkdir_path(
    State(state): State<AppState>,
    principal: Principal,
    Path((machine_slug, rel_path)): Path<(String, String)>,
    Query(query): Query<MachineFsWriteQuery>,
) -> Result<Json<serde_json::Value>, MachineApiError> {
    let start = Instant::now();
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineFsWrite,
    )
    .await?;
    check_lease_conflict(&state.control_pool, machine.id, &principal, "fs").await?;
    let session = require_online(&state, &machine, query.wait).await?;
    let actor = build_actor_meta(tenant.id, &principal);
    let clean_path = rel_path.trim_start_matches('/').to_owned();

    call_fs_op(
        &state,
        &session,
        actor,
        fs_op_request::Op::Mkdir(MkdirRequest {
            path: clean_path.clone(),
            mode: 0o755,
        }),
    )
    .await?;

    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: None,
        surface: "machine_fs",
        action: "mkdir".to_owned(),
        resource: format!("{}:{}", machine.slug, clean_path),
        status_code: 200,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({}),
    });

    Ok(Json(json!({ "created": clean_path })))
}

pub async fn rename_path(
    State(state): State<AppState>,
    principal: Principal,
    Path(machine_slug): Path<String>,
    Query(query): Query<MachineFsWriteQuery>,
    Json(req): Json<MachineFsRenameBody>,
) -> Result<Json<serde_json::Value>, MachineApiError> {
    let start = Instant::now();
    let (tenant, machine) = resolve_machine_access(
        &state,
        &principal,
        query.tenant.as_deref(),
        &machine_slug,
        Capability::MachineFsWrite,
    )
    .await?;
    check_lease_conflict(&state.control_pool, machine.id, &principal, "fs").await?;
    let session = require_online(&state, &machine, query.wait).await?;
    let actor = build_actor_meta(tenant.id, &principal);
    let from = req.from.trim_start_matches('/').to_owned();
    let to = req.to.trim_start_matches('/').to_owned();

    call_fs_op(
        &state,
        &session,
        actor,
        fs_op_request::Op::Rename(RenameRequest {
            old_path: from.clone(),
            new_path: to.clone(),
        }),
    )
    .await?;

    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: None,
        surface: "machine_fs",
        action: "rename".to_owned(),
        resource: format!("{}:{}->{}", machine.slug, from, to),
        status_code: 200,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({}),
    });

    Ok(Json(json!({ "from": from, "to": to })))
}

async fn require_online(
    state: &AppState,
    machine: &crate::machines::http::MachineView,
    wait: u64,
) -> Result<std::sync::Arc<crate::machines::registry::LiveMachineSession>, MachineApiError> {
    state
        .machines
        .wait_online(machine.id, wait)
        .await
        .ok_or_else(|| MachineApiError::Offline {
            machine: machine.slug.clone(),
            last_seen_at: machine.last_seen_at,
        })
}

async fn call_fs_op(
    state: &AppState,
    session: &crate::machines::registry::LiveMachineSession,
    actor: brevity_proto::machine::ActorMeta,
    op: fs_op_request::Op,
) -> Result<FsOpResponse, MachineApiError> {
    let resp = state
        .machines
        .call_unary(
            session,
            actor,
            unary_request::Payload::FsOp(FsOpRequest { op: Some(op) }),
            FS_RPC_TIMEOUT,
        )
        .await?;
    match resp.result {
        Some(unary_response::Result::FsReply(reply)) => Ok(reply),
        Some(unary_response::Result::Error(err)) => Err(rpc_error_to_api(err)),
        _ => Err(BrevityError::Internal("unexpected machine fs reply".to_owned()).into()),
    }
}

fn format_etag(attr: &FileAttr) -> String {
    format!(
        "\"{}-{}-{}-{}\"",
        attr.ino, attr.size, attr.mtime_sec, attr.mtime_nsec
    )
}

fn normalize_etag(raw: &str) -> &str {
    raw.trim().trim_start_matches("W/").trim_matches('"')
}

fn parse_single_range(header: &str, total: u64) -> Option<(u64, u64)> {
    let spec = header.strip_prefix("bytes=")?.trim();
    if spec.contains(',') || total == 0 {
        return None;
    }
    let (s_str, e_str) = spec.split_once('-')?;
    if s_str.is_empty() {
        let suffix: u64 = e_str.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: u64 = s_str.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if e_str.is_empty() {
        total - 1
    } else {
        e_str.parse::<u64>().ok()?.min(total - 1)
    };
    if start > end {
        return None;
    }
    Some((start, end))
}

fn infer_content_type(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "txt" | "log" | "sh" | "rs" | "py" | "ts" | "tsx" | "js" | "toml" | "yaml" | "yml" => {
            "text/plain; charset=utf-8"
        }
        "md" => "text/markdown; charset=utf-8",
        "json" => "application/json",
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}
