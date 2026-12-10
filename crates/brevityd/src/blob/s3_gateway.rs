use std::time::Instant;

use axum::body::{to_bytes, Body};
use axum::extract::{Path, Query, State};
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, IF_NONE_MATCH, LAST_MODIFIED,
    RANGE,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;
use chrono::{DateTime, Utc};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde_json::json;
use sqlx::Row;
use tower_http::trace::TraceLayer;
use uuid::Uuid;

use brevity_core::auth::{has_capability, AppScope, Capability};
use brevity_core::ids::{parse_s3_virtual_bucket, AppSlug, BucketName, TenantUid};

use crate::blob::sigv4::{
    decode_aws_chunked, is_aws_chunked, parse_incoming_sigv4, verify_incoming_sigv4,
};
use crate::blob::store::BlobStore;
use crate::blob::verify_bucket_exists;
use crate::control::audit::OwnedAuditEntry;
use crate::control::tenants::resolve_tenant;
use crate::control::AppState;

const MAX_XML_BODY: usize = 4 * 1024 * 1024;
const MAX_CHUNKED_BODY: usize = 128 * 1024 * 1024;

struct S3Principal {
    token_id: Uuid,
    tenant_id: Uuid,
    tenant_uid: TenantUid,
    user_id: Option<Uuid>,
    agent_id: String,
    app_scopes: AppScope,
    capabilities: Vec<Capability>,
}

pub fn build_s3_router(state: AppState) -> Router {
    Router::new()
        .route("/", any(handle_root))
        .route("/{bucket}", any(handle_bucket))
        .route("/{bucket}/", any(handle_bucket))
        .route("/{bucket}/{*key}", any(handle_object))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn authenticate_s3(
    state: &AppState,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<S3Principal, Response> {
    let parsed = parse_incoming_sigv4(headers, query)
        .map_err(|e| s3_error(StatusCode::FORBIDDEN, "AccessDenied", &e.to_string()))?;

    let row = sqlx::query(
        "SELECT tk.id, tk.tenant_id, tk.user_id, tk.agent_id, tk.app_scopes, tk.capabilities, \
                tk.s3_secret_ciphertext, tk.s3_secret_nonce, te.uid AS tenant_uid \
         FROM tokens tk \
         JOIN tenants te ON te.id = tk.tenant_id \
         WHERE tk.s3_access_key = $1 \
           AND te.status = 'active' \
           AND tk.revoked_at IS NULL \
           AND (tk.expires_at IS NULL OR tk.expires_at > now())",
    )
    .bind(&parsed.access_key)
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| {
        s3_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "InternalError",
            &e.to_string(),
        )
    })?
    .ok_or_else(|| {
        s3_error(
            StatusCode::FORBIDDEN,
            "InvalidAccessKeyId",
            "invalid or revoked access key",
        )
    })?;

    let cap_strings: Vec<String> = row.get("capabilities");
    let capabilities = cap_strings
        .iter()
        .map(|c| c.parse::<Capability>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| {
            s3_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "InternalError",
                &e.to_string(),
            )
        })?;
    if !has_capability(&capabilities, Capability::DirectS3) {
        return Err(s3_error(
            StatusCode::FORBIDDEN,
            "AccessDenied",
            "direct:s3 capability required",
        ));
    }

    let ct: Vec<u8> = row
        .get::<Option<Vec<u8>>, _>("s3_secret_ciphertext")
        .ok_or_else(|| s3_error(StatusCode::FORBIDDEN, "AccessDenied", "missing s3 secret"))?;
    let nonce: Vec<u8> = row
        .get::<Option<Vec<u8>>, _>("s3_secret_nonce")
        .ok_or_else(|| s3_error(StatusCode::FORBIDDEN, "AccessDenied", "missing s3 nonce"))?;
    let secret_bytes = state.config.master_key.decrypt(&ct, &nonce).map_err(|e| {
        s3_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "InternalError",
            &e.to_string(),
        )
    })?;
    let secret_key = String::from_utf8(secret_bytes).map_err(|_| {
        s3_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "InternalError",
            "invalid s3 secret",
        )
    })?;

    verify_incoming_sigv4(
        &parsed,
        method.as_str(),
        uri.path(),
        query,
        headers,
        &secret_key,
    )
    .map_err(|e| {
        s3_error(
            StatusCode::FORBIDDEN,
            "SignatureDoesNotMatch",
            &e.to_string(),
        )
    })?;

    let scopes_val: serde_json::Value = row.get("app_scopes");
    let app_scopes: AppScope = serde_json::from_value(scopes_val).map_err(|e| {
        s3_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "InternalError",
            &e.to_string(),
        )
    })?;
    let tenant_uid_str: String = row.get("tenant_uid");
    let tenant_uid = TenantUid::parse(&tenant_uid_str).map_err(|e| {
        s3_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "InternalError",
            &e.to_string(),
        )
    })?;

    Ok(S3Principal {
        token_id: row.get("id"),
        tenant_id: row.get("tenant_id"),
        tenant_uid,
        user_id: row.get("user_id"),
        agent_id: row.get("agent_id"),
        app_scopes,
        capabilities,
    })
}

async fn handle_root(
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    let principal = match authenticate_s3(&state, &method, &uri, &headers, &query).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    if method != Method::GET {
        return s3_error(
            StatusCode::METHOD_NOT_ALLOWED,
            "MethodNotAllowed",
            "method not allowed",
        );
    }
    if !has_capability(&principal.capabilities, Capability::BlobRead) {
        return s3_error(StatusCode::FORBIDDEN, "AccessDenied", "blob:read required");
    }

    let rows = match sqlx::query(
        "SELECT a.slug AS app_slug, b.name AS bucket_name, b.created_at \
         FROM app_buckets b \
         JOIN apps a ON a.id = b.app_id \
         WHERE a.tenant_id = $1 \
         ORDER BY a.slug ASC, b.name ASC",
    )
    .bind(principal.tenant_id)
    .fetch_all(&state.control_pool)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            return s3_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "InternalError",
                &e.to_string(),
            )
        }
    };

    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><ListAllMyBucketsResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Owner><ID>"#,
    );
    xml.push_str(&xml_escape(principal.tenant_uid.as_str()));
    xml.push_str("</ID><DisplayName>brevity</DisplayName></Owner><Buckets>");

    for row in rows {
        let app_str: String = row.get("app_slug");
        let bucket_str: String = row.get("bucket_name");
        let created_at: DateTime<Utc> = row.get("created_at");
        let Ok(app) = AppSlug::parse(&app_str) else {
            continue;
        };
        let Ok(bucket) = BucketName::parse(&bucket_str) else {
            continue;
        };
        if !principal.app_scopes.allows(&app) {
            continue;
        }
        let vbucket = app.s3_virtual_bucket(&bucket);
        xml.push_str("<Bucket><Name>");
        xml.push_str(&xml_escape(&vbucket));
        xml.push_str("</Name><CreationDate>");
        xml.push_str(&created_at.format("%Y-%m-%dT%H:%M:%S.000Z").to_string());
        xml.push_str("</CreationDate></Bucket>");
    }
    xml.push_str("</Buckets></ListAllMyBucketsResult>");

    xml_response(StatusCode::OK, xml)
}

async fn handle_bucket(
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path(vbucket): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    body: Body,
) -> Response {
    let principal = match authenticate_s3(&state, &method, &uri, &headers, &query).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    let (app, bucket) = match resolve_virtual_bucket(&state, &principal, &vbucket).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    match method {
        Method::HEAD => {
            if !has_capability(&principal.capabilities, Capability::BlobRead) {
                return s3_error(StatusCode::FORBIDDEN, "AccessDenied", "blob:read required");
            }
            StatusCode::OK.into_response()
        }
        Method::GET => {
            if !has_capability(&principal.capabilities, Capability::BlobRead) {
                return s3_error(StatusCode::FORBIDDEN, "AccessDenied", "blob:read required");
            }
            let prefix = find_q(&query, "prefix");
            let cursor = find_q(&query, "continuation-token");
            let max_keys: Option<u32> = find_q(&query, "max-keys").and_then(|s| s.parse().ok());
            let delimiter = find_q(&query, "delimiter");

            let res = match state
                .blob_store
                .list_objects(
                    &principal.tenant_uid,
                    &app,
                    &bucket,
                    prefix,
                    cursor,
                    max_keys,
                    delimiter,
                )
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    return s3_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "InternalError",
                        &e.to_string(),
                    )
                }
            };

            let mut xml = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Name>{}</Name><Prefix>{}</Prefix><KeyCount>{}</KeyCount><MaxKeys>{}</MaxKeys><IsTruncated>{}</IsTruncated>"#,
                xml_escape(&vbucket),
                xml_escape(prefix.unwrap_or("")),
                res.objects.len(),
                max_keys.unwrap_or(1000),
                res.is_truncated
            );
            if let Some(next) = res.next_cursor {
                xml.push_str("<NextContinuationToken>");
                xml.push_str(&xml_escape(&next));
                xml.push_str("</NextContinuationToken>");
            }
            for obj in res.objects {
                xml.push_str("<Contents><Key>");
                xml.push_str(&xml_escape(&obj.key));
                xml.push_str("</Key><LastModified>");
                xml.push_str(&xml_escape(&obj.last_modified));
                xml.push_str("</LastModified><ETag>");
                xml.push_str(&xml_escape(&obj.etag));
                xml.push_str("</ETag><Size>");
                xml.push_str(&obj.size.to_string());
                xml.push_str("</Size><StorageClass>STANDARD</StorageClass></Contents>");
            }
            for cp in res.common_prefixes {
                xml.push_str("<CommonPrefixes><Prefix>");
                xml.push_str(&xml_escape(&cp));
                xml.push_str("</Prefix></CommonPrefixes>");
            }
            xml.push_str("</ListBucketResult>");
            xml_response(StatusCode::OK, xml)
        }
        Method::POST if has_q(&query, "delete") => {
            if !has_capability(&principal.capabilities, Capability::BlobWrite) {
                return s3_error(StatusCode::FORBIDDEN, "AccessDenied", "blob:write required");
            }
            let bytes = match to_bytes(body, MAX_XML_BODY).await {
                Ok(b) => b,
                Err(e) => return s3_error(StatusCode::BAD_REQUEST, "MalformedXML", &e.to_string()),
            };
            let xml_str = String::from_utf8_lossy(&bytes);
            let keys = parse_delete_objects_xml(&xml_str);
            let mut resp_xml = String::from(
                r#"<?xml version="1.0" encoding="UTF-8"?><DeleteResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">"#,
            );
            for k in keys {
                let backing_key = BlobStore::backing_key(&principal.tenant_uid, &app, &bucket, &k);
                let del_res = state
                    .blob_store
                    .send_signed(reqwest::Method::DELETE, Some(&backing_key), &[], &[], None)
                    .await;
                if del_res.is_ok() {
                    resp_xml.push_str("<Deleted><Key>");
                    resp_xml.push_str(&xml_escape(&k));
                    resp_xml.push_str("</Key></Deleted>");
                } else {
                    resp_xml.push_str("<Error><Key>");
                    resp_xml.push_str(&xml_escape(&k));
                    resp_xml.push_str(
                        "</Key><Code>InternalError</Code><Message>delete failed</Message></Error>",
                    );
                }
            }
            resp_xml.push_str("</DeleteResult>");
            xml_response(StatusCode::OK, resp_xml)
        }
        _ => s3_error(
            StatusCode::METHOD_NOT_ALLOWED,
            "MethodNotAllowed",
            "unsupported bucket operation",
        ),
    }
}

async fn handle_object(
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Path((vbucket, key)): Path<(String, String)>,
    Query(query): Query<Vec<(String, String)>>,
    body: Body,
) -> Response {
    let start = Instant::now();
    let principal = match authenticate_s3(&state, &method, &uri, &headers, &query).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    let (app, bucket) = match resolve_virtual_bucket(&state, &principal, &vbucket).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let clean_key = key.trim_start_matches('/').to_owned();
    let backing_key = BlobStore::backing_key(&principal.tenant_uid, &app, &bucket, &clean_key);

    match method {
        Method::GET => {
            if !has_capability(&principal.capabilities, Capability::BlobRead) {
                return s3_error(StatusCode::FORBIDDEN, "AccessDenied", "blob:read required");
            }
            let mut extra = Vec::new();
            if let Some(r) = headers.get(RANGE).and_then(|v| v.to_str().ok()) {
                extra.push(("range", r.to_owned()));
            }
            if let Some(inm) = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
                extra.push(("if-none-match", inm.to_owned()));
            }
            let resp = match state
                .blob_store
                .send_signed(reqwest::Method::GET, Some(&backing_key), &[], &extra, None)
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    return s3_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "InternalError",
                        &e.to_string(),
                    )
                }
            };
            if resp.status() == reqwest::StatusCode::NOT_FOUND {
                return s3_error(StatusCode::NOT_FOUND, "NoSuchKey", "key not found");
            }
            if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
                return StatusCode::NOT_MODIFIED.into_response();
            }
            let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::OK);
            let mut out = HeaderMap::new();
            copy_header(resp.headers(), &mut out, CONTENT_TYPE);
            copy_header(resp.headers(), &mut out, CONTENT_LENGTH);
            copy_header(resp.headers(), &mut out, CONTENT_RANGE);
            copy_header(resp.headers(), &mut out, ETAG);
            copy_header(resp.headers(), &mut out, LAST_MODIFIED);
            copy_header(resp.headers(), &mut out, ACCEPT_RANGES);
            (status, out, Body::from_stream(resp.bytes_stream())).into_response()
        }
        Method::HEAD => {
            if !has_capability(&principal.capabilities, Capability::BlobRead) {
                return s3_error(StatusCode::FORBIDDEN, "AccessDenied", "blob:read required");
            }
            let resp = match state
                .blob_store
                .send_signed(reqwest::Method::HEAD, Some(&backing_key), &[], &[], None)
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    return s3_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "InternalError",
                        &e.to_string(),
                    )
                }
            };
            if resp.status() == reqwest::StatusCode::NOT_FOUND {
                return s3_error(StatusCode::NOT_FOUND, "NoSuchKey", "key not found");
            }
            let mut out = HeaderMap::new();
            copy_header(resp.headers(), &mut out, CONTENT_TYPE);
            copy_header(resp.headers(), &mut out, CONTENT_LENGTH);
            copy_header(resp.headers(), &mut out, ETAG);
            copy_header(resp.headers(), &mut out, LAST_MODIFIED);
            (StatusCode::OK, out, Body::empty()).into_response()
        }
        Method::PUT => {
            if !has_capability(&principal.capabilities, Capability::BlobWrite) {
                return s3_error(StatusCode::FORBIDDEN, "AccessDenied", "blob:write required");
            }
            let mut fwd_query = Vec::new();
            let action = if let (Some(pn), Some(uid)) =
                (find_q(&query, "partNumber"), find_q(&query, "uploadId"))
            {
                fwd_query.push(("partNumber".to_owned(), pn.to_owned()));
                fwd_query.push(("uploadId".to_owned(), uid.to_owned()));
                "upload_part"
            } else {
                "put"
            };

            let mut extra = Vec::new();
            if let Some(ct) = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()) {
                extra.push(("content-type", ct.to_owned()));
            }

            let req_body = if is_aws_chunked(&headers) {
                let raw = match to_bytes(body, MAX_CHUNKED_BODY).await {
                    Ok(b) => b,
                    Err(e) => {
                        return s3_error(StatusCode::BAD_REQUEST, "IncompleteBody", &e.to_string())
                    }
                };
                let decoded = match decode_aws_chunked(&raw) {
                    Ok(d) => d,
                    Err(e) => {
                        return s3_error(StatusCode::BAD_REQUEST, "InvalidDigest", &e.to_string())
                    }
                };
                extra.push(("content-length", decoded.len().to_string()));
                reqwest::Body::from(decoded)
            } else {
                if let Some(cl) = headers.get(CONTENT_LENGTH).and_then(|v| v.to_str().ok()) {
                    extra.push(("content-length", cl.to_owned()));
                }
                reqwest::Body::wrap_stream(body.into_data_stream())
            };

            let resp = match state
                .blob_store
                .send_signed(
                    reqwest::Method::PUT,
                    Some(&backing_key),
                    &fwd_query,
                    &extra,
                    Some(req_body),
                )
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    return s3_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "InternalError",
                        &e.to_string(),
                    )
                }
            };
            if !resp.status().is_success() {
                let msg = resp.text().await.unwrap_or_default();
                return s3_error(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", &msg);
            }
            let mut out = HeaderMap::new();
            copy_header(resp.headers(), &mut out, ETAG);

            audit_s3(
                &state,
                &principal,
                &app,
                action,
                &format!("{bucket}/{clean_key}"),
                200,
                start,
            );
            (StatusCode::OK, out, Body::empty()).into_response()
        }
        Method::POST if has_q(&query, "uploads") => {
            if !has_capability(&principal.capabilities, Capability::BlobWrite) {
                return s3_error(StatusCode::FORBIDDEN, "AccessDenied", "blob:write required");
            }
            let mut extra = Vec::new();
            if let Some(ct) = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()) {
                extra.push(("content-type", ct.to_owned()));
            }
            let resp = match state
                .blob_store
                .send_signed(
                    reqwest::Method::POST,
                    Some(&backing_key),
                    &[("uploads".to_owned(), String::new())],
                    &extra,
                    None,
                )
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    return s3_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "InternalError",
                        &e.to_string(),
                    )
                }
            };
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return s3_error(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", &text);
            }
            let upload_id = extract_xml_tag(&text, "UploadId").unwrap_or_default();
            let xml = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><InitiateMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Bucket>{}</Bucket><Key>{}</Key><UploadId>{}</UploadId></InitiateMultipartUploadResult>"#,
                xml_escape(&vbucket),
                xml_escape(&clean_key),
                xml_escape(&upload_id)
            );
            audit_s3(
                &state,
                &principal,
                &app,
                "create_multipart",
                &format!("{bucket}/{clean_key}"),
                200,
                start,
            );
            xml_response(StatusCode::OK, xml)
        }
        Method::POST if find_q(&query, "uploadId").is_some() => {
            if !has_capability(&principal.capabilities, Capability::BlobWrite) {
                return s3_error(StatusCode::FORBIDDEN, "AccessDenied", "blob:write required");
            }
            let upload_id = find_q(&query, "uploadId").unwrap().to_owned();
            let bytes = match to_bytes(body, MAX_XML_BODY).await {
                Ok(b) => b,
                Err(e) => return s3_error(StatusCode::BAD_REQUEST, "MalformedXML", &e.to_string()),
            };
            let extra = vec![
                ("content-type", "application/xml".to_owned()),
                ("content-length", bytes.len().to_string()),
            ];
            let resp = match state
                .blob_store
                .send_signed(
                    reqwest::Method::POST,
                    Some(&backing_key),
                    &[("uploadId".to_owned(), upload_id)],
                    &extra,
                    Some(reqwest::Body::from(bytes)),
                )
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    return s3_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "InternalError",
                        &e.to_string(),
                    )
                }
            };
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return s3_error(StatusCode::BAD_REQUEST, "InvalidPart", &text);
            }
            let etag = extract_xml_tag(&text, "ETag").unwrap_or_default();
            let xml = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><CompleteMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Location>/{}/{}</Location><Bucket>{}</Bucket><Key>{}</Key><ETag>{}</ETag></CompleteMultipartUploadResult>"#,
                xml_escape(&vbucket),
                xml_escape(&clean_key),
                xml_escape(&vbucket),
                xml_escape(&clean_key),
                xml_escape(&etag)
            );
            audit_s3(
                &state,
                &principal,
                &app,
                "complete_multipart",
                &format!("{bucket}/{clean_key}"),
                200,
                start,
            );
            xml_response(StatusCode::OK, xml)
        }
        Method::DELETE => {
            if !has_capability(&principal.capabilities, Capability::BlobWrite) {
                return s3_error(StatusCode::FORBIDDEN, "AccessDenied", "blob:write required");
            }
            let (fwd_query, action) = match find_q(&query, "uploadId") {
                Some(uid) => (
                    vec![("uploadId".to_owned(), uid.to_owned())],
                    "abort_multipart",
                ),
                None => (vec![], "delete"),
            };
            let resp = match state
                .blob_store
                .send_signed(
                    reqwest::Method::DELETE,
                    Some(&backing_key),
                    &fwd_query,
                    &[],
                    None,
                )
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    return s3_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "InternalError",
                        &e.to_string(),
                    )
                }
            };
            if !resp.status().is_success() && resp.status() != reqwest::StatusCode::NOT_FOUND {
                let msg = resp.text().await.unwrap_or_default();
                return s3_error(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", &msg);
            }
            audit_s3(
                &state,
                &principal,
                &app,
                action,
                &format!("{bucket}/{clean_key}"),
                204,
                start,
            );
            StatusCode::NO_CONTENT.into_response()
        }
        _ => s3_error(
            StatusCode::METHOD_NOT_ALLOWED,
            "MethodNotAllowed",
            "unsupported object operation",
        ),
    }
}

async fn resolve_virtual_bucket(
    state: &AppState,
    principal: &S3Principal,
    vbucket: &str,
) -> Result<(AppSlug, BucketName), Response> {
    let (app, bucket) = parse_s3_virtual_bucket(vbucket).map_err(|_| {
        s3_error(
            StatusCode::NOT_FOUND,
            "NoSuchBucket",
            "invalid virtual bucket name",
        )
    })?;
    if !principal.app_scopes.allows(&app) {
        return Err(s3_error(
            StatusCode::FORBIDDEN,
            "AccessDenied",
            "token is not scoped for target app",
        ));
    }
    let _ = resolve_tenant(&state.control_pool, &principal.tenant_id.to_string())
        .await
        .map_err(|_| s3_error(StatusCode::FORBIDDEN, "AccessDenied", "tenant unavailable"))?;
    verify_bucket_exists(&state.control_pool, principal.tenant_id, &app, &bucket)
        .await
        .map_err(|_| {
            s3_error(
                StatusCode::NOT_FOUND,
                "NoSuchBucket",
                "bucket does not exist",
            )
        })?;
    Ok((app, bucket))
}

fn audit_s3(
    state: &AppState,
    principal: &S3Principal,
    app: &AppSlug,
    action: &str,
    resource: &str,
    status_code: i32,
    start: Instant,
) {
    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(principal.tenant_id),
        user_id: principal.user_id,
        agent_id: Some(principal.agent_id.clone()),
        token_id: Some(principal.token_id),
        app_slug: Some(app.as_str().to_owned()),
        surface: "blob_s3",
        action: action.to_owned(),
        resource: resource.to_owned(),
        status_code,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({}),
    });
}

fn s3_error(status: StatusCode, code: &str, message: &str) -> Response {
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Error><Code>{}</Code><Message>{}</Message></Error>"#,
        xml_escape(code),
        xml_escape(message)
    );
    xml_response(status, xml)
}

fn xml_response(status: StatusCode, xml: String) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/xml"));
    (status, headers, xml).into_response()
}

fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn find_q<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn has_q(params: &[(String, String)], key: &str) -> bool {
    params.iter().any(|(k, _)| k == key)
}

fn parse_delete_objects_xml(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut in_key = false;
    let mut keys = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) if e.name().as_ref() == b"Key" => in_key = true,
            Ok(Event::End(e)) if e.name().as_ref() == b"Key" => in_key = false,
            Ok(Event::Text(e)) if in_key => {
                if let Ok(t) = e.unescape() {
                    keys.push(t.into_owned());
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    keys
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut active = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) if e.name().as_ref() == tag.as_bytes() => active = true,
            Ok(Event::End(e)) if e.name().as_ref() == tag.as_bytes() => active = false,
            Ok(Event::Text(e)) if active => {
                return e.unescape().ok().map(|s| s.into_owned());
            }
            Ok(Event::Eof) | Err(_) => return None,
            _ => {}
        }
    }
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
