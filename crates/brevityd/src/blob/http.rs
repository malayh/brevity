use std::time::Instant;

use axum::body::Body;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, HOST,
    IF_NONE_MATCH, LAST_MODIFIED, RANGE,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, BucketName, TenantUid};

use crate::blob::store::BlobStore;
use crate::blob::{resolve_blob_context, verify_bucket_exists};
use crate::control::audit::OwnedAuditEntry;
use crate::control::auth::Principal;
use crate::control::tenants::resolve_tenant;
use crate::control::{ApiError, AppState};

type HmacSha256 = Hmac<Sha256>;

const DEFAULT_PRESIGN_TTL_SECS: i64 = 900;
const MAX_PRESIGN_TTL_SECS: i64 = 86_400;

#[derive(Debug, Deserialize)]
pub struct ListBlobsQuery {
    pub tenant: Option<String>,
    pub prefix: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
    pub delimiter: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BlobObjectQuery {
    pub tenant: Option<String>,
    pub method: Option<String>,
    pub exp: Option<i64>,
    pub sig: Option<String>,
    pub download: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PresignRequest {
    pub method: Option<String>,
    pub ttl_secs: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct PresignResponse {
    pub url: String,
    pub path: String,
    pub method: String,
    pub expires_at: DateTime<Utc>,
}

pub async fn list_blobs(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, bucket_param)): Path<(String, String)>,
    Query(query): Query<ListBlobsQuery>,
) -> Result<Json<Value>, ApiError> {
    let app = AppSlug::parse(&app_param)?;
    let bucket = BucketName::parse(&bucket_param)?;
    let tenant = resolve_blob_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        &app,
        &bucket,
        false,
    )
    .await?;
    let tenant_uid = TenantUid::parse(&tenant.uid)?;

    let res = state
        .blob_store
        .list_objects(
            &tenant_uid,
            &app,
            &bucket,
            query.prefix.as_deref(),
            query.cursor.as_deref(),
            query.limit,
            query.delimiter.as_deref(),
        )
        .await?;

    Ok(Json(json!({
        "objects": res.objects,
        "common_prefixes": res.common_prefixes,
        "next_cursor": res.next_cursor,
        "is_truncated": res.is_truncated,
    })))
}

pub async fn put_blob(
    State(state): State<AppState>,
    Path((app_param, bucket_param, key)): Path<(String, String, String)>,
    Query(query): Query<BlobObjectQuery>,
    headers: HeaderMap,
    req: axum::extract::Request,
) -> Result<Json<Value>, ApiError> {
    let start = Instant::now();
    let app = AppSlug::parse(&app_param)?;
    let bucket = BucketName::parse(&bucket_param)?;
    let obj_key = normalize_key(&key)?;

    let (mut parts, body) = req.into_parts();
    let (tenant, principal_opt) = if query.sig.is_some() {
        let tenant = verify_presign(&state, &query, "PUT", &app, &bucket, &obj_key).await?;
        (tenant, None)
    } else {
        let principal = Principal::from_request_parts(&mut parts, &state).await?;
        let tenant = resolve_blob_context(
            &state,
            &principal,
            query.tenant.as_deref(),
            &app,
            &bucket,
            true,
        )
        .await?;
        (tenant, Some(principal))
    };

    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let backing_key = BlobStore::backing_key(&tenant_uid, &app, &bucket, &obj_key);

    let mut extra_headers = Vec::new();
    if let Some(ct) = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()) {
        extra_headers.push(("content-type", ct.to_owned()));
    }
    let content_len = headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    if let Some(ref cl) = content_len {
        extra_headers.push(("content-length", cl.clone()));
    }

    let req_body = reqwest::Body::wrap_stream(body.into_data_stream());
    let resp = state
        .blob_store
        .send_signed(
            reqwest::Method::PUT,
            Some(&backing_key),
            &[],
            &extra_headers,
            Some(req_body),
        )
        .await?;

    let status = resp.status();
    let etag = resp
        .headers()
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    if !status.is_success() {
        let msg = resp.text().await.unwrap_or_default();
        return Err(BrevityError::Internal(format!("blob upload failed ({status}): {msg}")).into());
    }

    let size: Option<u64> = content_len.as_deref().and_then(|s| s.parse().ok());
    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal_opt.as_ref().and_then(Principal::user_id),
        agent_id: principal_opt
            .as_ref()
            .and_then(Principal::agent_id)
            .map(ToOwned::to_owned),
        token_id: principal_opt.as_ref().and_then(Principal::token_id),
        app_slug: Some(app.as_str().to_owned()),
        surface: "blob_http",
        action: "put".to_owned(),
        resource: format!("{bucket}/{obj_key}"),
        status_code: 200,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({ "etag": etag, "size": size }),
    });

    Ok(Json(json!({
        "key": obj_key,
        "etag": etag,
        "size": size,
    })))
}

pub async fn get_blob(
    State(state): State<AppState>,
    Path((app_param, bucket_param, key)): Path<(String, String, String)>,
    Query(query): Query<BlobObjectQuery>,
    headers: HeaderMap,
    req: axum::extract::Request,
) -> Result<Response, ApiError> {
    let app = AppSlug::parse(&app_param)?;
    let bucket = BucketName::parse(&bucket_param)?;
    let obj_key = normalize_key(&key)?;

    let (mut parts, _) = req.into_parts();
    let tenant = if query.sig.is_some() {
        verify_presign(&state, &query, "GET", &app, &bucket, &obj_key).await?
    } else {
        let principal = Principal::from_request_parts(&mut parts, &state).await?;
        resolve_blob_context(
            &state,
            &principal,
            query.tenant.as_deref(),
            &app,
            &bucket,
            false,
        )
        .await?
    };

    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let backing_key = BlobStore::backing_key(&tenant_uid, &app, &bucket, &obj_key);

    let mut extra_headers = Vec::new();
    if let Some(r) = headers.get(RANGE).and_then(|v| v.to_str().ok()) {
        extra_headers.push(("range", r.to_owned()));
    }
    if let Some(inm) = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
        extra_headers.push(("if-none-match", inm.to_owned()));
    }

    let resp = state
        .blob_store
        .send_signed(
            reqwest::Method::GET,
            Some(&backing_key),
            &[],
            &extra_headers,
            None,
        )
        .await?;

    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(BrevityError::NotFound(format!("blob '{obj_key}' not found")).into());
    }
    if status == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(StatusCode::NOT_MODIFIED.into_response());
    }
    if !status.is_success() {
        let msg = resp.text().await.unwrap_or_default();
        return Err(
            BrevityError::Internal(format!("blob download failed ({status}): {msg}")).into(),
        );
    }

    let mut out_headers = HeaderMap::new();
    copy_header(resp.headers(), &mut out_headers, CONTENT_TYPE);
    copy_header(resp.headers(), &mut out_headers, CONTENT_LENGTH);
    copy_header(resp.headers(), &mut out_headers, CONTENT_RANGE);
    copy_header(resp.headers(), &mut out_headers, ETAG);
    copy_header(resp.headers(), &mut out_headers, LAST_MODIFIED);
    copy_header(resp.headers(), &mut out_headers, ACCEPT_RANGES);
    if matches!(query.download.as_deref(), Some("1" | "true")) {
        let filename = obj_key
            .rsplit('/')
            .next()
            .unwrap_or("download")
            .replace('"', "");
        if let Ok(hv) = HeaderValue::from_str(&format!(r#"attachment; filename="{filename}""#)) {
            out_headers.insert(CONTENT_DISPOSITION, hv);
        }
    }

    let axum_status = StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::OK);
    let body = Body::from_stream(resp.bytes_stream());
    Ok((axum_status, out_headers, body).into_response())
}

pub async fn head_blob(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, bucket_param, key)): Path<(String, String, String)>,
    Query(query): Query<BlobObjectQuery>,
) -> Result<Response, ApiError> {
    let app = AppSlug::parse(&app_param)?;
    let bucket = BucketName::parse(&bucket_param)?;
    let obj_key = normalize_key(&key)?;
    let tenant = resolve_blob_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        &app,
        &bucket,
        false,
    )
    .await?;
    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let backing_key = BlobStore::backing_key(&tenant_uid, &app, &bucket, &obj_key);

    let resp = state
        .blob_store
        .send_signed(reqwest::Method::HEAD, Some(&backing_key), &[], &[], None)
        .await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(BrevityError::NotFound(format!("blob '{obj_key}' not found")).into());
    }
    if !resp.status().is_success() {
        return Err(BrevityError::Internal(format!("blob head failed ({})", resp.status())).into());
    }

    let mut out_headers = HeaderMap::new();
    copy_header(resp.headers(), &mut out_headers, CONTENT_TYPE);
    copy_header(resp.headers(), &mut out_headers, CONTENT_LENGTH);
    copy_header(resp.headers(), &mut out_headers, ETAG);
    copy_header(resp.headers(), &mut out_headers, LAST_MODIFIED);
    Ok((StatusCode::OK, out_headers, Body::empty()).into_response())
}

pub async fn delete_blob(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, bucket_param, key)): Path<(String, String, String)>,
    Query(query): Query<BlobObjectQuery>,
) -> Result<StatusCode, ApiError> {
    let start = Instant::now();
    let app = AppSlug::parse(&app_param)?;
    let bucket = BucketName::parse(&bucket_param)?;
    let obj_key = normalize_key(&key)?;
    let tenant = resolve_blob_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        &app,
        &bucket,
        true,
    )
    .await?;
    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let backing_key = BlobStore::backing_key(&tenant_uid, &app, &bucket, &obj_key);

    let resp = state
        .blob_store
        .send_signed(reqwest::Method::DELETE, Some(&backing_key), &[], &[], None)
        .await?;
    let status = resp.status();
    if !status.is_success() && status != reqwest::StatusCode::NOT_FOUND {
        let msg = resp.text().await.unwrap_or_default();
        return Err(BrevityError::Internal(format!("blob delete failed ({status}): {msg}")).into());
    }

    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: Some(app.as_str().to_owned()),
        surface: "blob_http",
        action: "delete".to_owned(),
        resource: format!("{bucket}/{obj_key}"),
        status_code: 204,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({}),
    });

    Ok(StatusCode::NO_CONTENT)
}

pub async fn presign_blob(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, bucket_param, raw_key)): Path<(String, String, String)>,
    Query(query): Query<BlobObjectQuery>,
    headers: HeaderMap,
    Json(req): Json<PresignRequest>,
) -> Result<Json<PresignResponse>, ApiError> {
    let key = raw_key
        .strip_suffix("/presign")
        .ok_or_else(|| BrevityError::NotFound("expected /presign suffix".to_owned()))?;
    let app = AppSlug::parse(&app_param)?;
    let bucket = BucketName::parse(&bucket_param)?;
    let obj_key = normalize_key(key)?;

    let method = req.method.as_deref().unwrap_or("GET").to_ascii_uppercase();
    let require_write = match method.as_str() {
        "GET" => false,
        "PUT" => true,
        _ => {
            return Err(
                BrevityError::Validation("presign method must be GET or PUT".to_owned()).into(),
            )
        }
    };

    let tenant = resolve_blob_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        &app,
        &bucket,
        require_write,
    )
    .await?;

    let ttl = req
        .ttl_secs
        .unwrap_or(DEFAULT_PRESIGN_TTL_SECS)
        .clamp(1, MAX_PRESIGN_TTL_SECS);
    let expires_at = Utc::now() + Duration::seconds(ttl);
    let exp = expires_at.timestamp();
    let sig = compute_presign_sig(
        &state,
        &tenant.uid,
        app.as_str(),
        bucket.as_str(),
        &obj_key,
        &method,
        exp,
    )?;

    let path = format!(
        "/v1/apps/{}/blobs/{}/{}?tenant={}&method={}&exp={}&sig={}",
        app, bucket, obj_key, tenant.uid, method, exp, sig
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

    Ok(Json(PresignResponse {
        url,
        path,
        method,
        expires_at,
    }))
}

async fn verify_presign(
    state: &AppState,
    query: &BlobObjectQuery,
    expected_method: &str,
    app: &AppSlug,
    bucket: &BucketName,
    obj_key: &str,
) -> Result<crate::control::tenants::TenantView, BrevityError> {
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
    let expected = compute_presign_sig(
        state,
        &tenant.uid,
        app.as_str(),
        bucket.as_str(),
        obj_key,
        &method,
        exp,
    )?;
    let matched: bool = expected.as_bytes().ct_eq(sig.as_bytes()).into();
    if !matched {
        return Err(BrevityError::Unauthorized(
            "invalid presign signature".to_owned(),
        ));
    }
    verify_bucket_exists(&state.control_pool, tenant.id, app, bucket).await?;
    Ok(tenant)
}

fn compute_presign_sig(
    state: &AppState,
    tenant_uid: &str,
    app: &str,
    bucket: &str,
    key: &str,
    method: &str,
    exp: i64,
) -> Result<String, BrevityError> {
    let key_bytes = state
        .config
        .master_key
        .derive_subkey(b"brevity-presign-v1:");
    let mut mac = <HmacSha256 as Mac>::new_from_slice(&key_bytes)
        .map_err(|e| BrevityError::Internal(format!("presign hmac init: {e}")))?;
    let payload = format!("{tenant_uid}:{app}:{bucket}:{key}:{method}:{exp}");
    mac.update(Sha256::digest(payload.as_bytes()).as_slice());
    Ok(hex::encode(mac.finalize().into_bytes()))
}

fn normalize_key(raw: &str) -> Result<String, BrevityError> {
    let trimmed = raw.trim_start_matches('/');
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(BrevityError::Validation(
            "invalid blob object key".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

fn copy_header(
    src: &reqwest::header::HeaderMap,
    dst: &mut HeaderMap,
    name: axum::http::HeaderName,
) {
    if let Some(val) = src.get(name.as_str()).and_then(|v| v.to_str().ok()) {
        if let Ok(hv) = HeaderValue::from_str(val) {
            dst.insert(name, hv);
        }
    }
}
