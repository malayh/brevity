use std::io::Write;
use std::process::Stdio;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE, WWW_AUTHENTICATE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use bytes::Bytes;
use flate2::write::GzDecoder;
use futures_util::{stream, StreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, RepoName};

use crate::code::git::{git_command, GIT_PLUMBING_TIMEOUT, GIT_SMART_HTTP_TIMEOUT};
use crate::code::resolve_repo_context;
use crate::control::audit::{record_audit, AuditEntry, OwnedAuditEntry};
use crate::control::auth::{authenticate_bearer, Principal};
use crate::control::{ApiError, AppState};

const MAX_UPLOAD_PACK_REQ_BYTES: u64 = 16 * 1024 * 1024;
const MAX_RECEIVE_PACK_OUT_BYTES: usize = 16 * 1024 * 1024;
const STREAM_CHUNK_SIZE: usize = 64 * 1024;
const NO_CACHE_VALUE: &str = "no-cache, max-age=0, must-revalidate";

pub struct GitPrincipal(pub Principal);

pub struct GitAuthError(pub BrevityError);

impl IntoResponse for GitAuthError {
    fn into_response(self) -> Response {
        let status =
            StatusCode::from_u16(self.0.status_code()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut resp = (status, Json(self.0.body())).into_response();
        if status == StatusCode::UNAUTHORIZED {
            resp.headers_mut().insert(
                WWW_AUTHENTICATE,
                HeaderValue::from_static("Basic realm=\"Brevity\""),
            );
        }
        resp
    }
}

impl FromRequestParts<AppState> for GitPrincipal {
    type Rejection = GitAuthError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                GitAuthError(BrevityError::Unauthorized(
                    "missing authorization header".to_owned(),
                ))
            })?;

        let token = if let Some(bearer) = header.strip_prefix("Bearer ") {
            bearer.trim().to_owned()
        } else if let Some(encoded) = header.strip_prefix("Basic ") {
            let decoded = STANDARD.decode(encoded.trim()).map_err(|_| {
                GitAuthError(BrevityError::Unauthorized(
                    "invalid basic auth encoding".to_owned(),
                ))
            })?;
            let raw = String::from_utf8(decoded).map_err(|_| {
                GitAuthError(BrevityError::Unauthorized(
                    "invalid basic auth utf8".to_owned(),
                ))
            })?;
            let (user, pass) = raw.split_once(':').ok_or_else(|| {
                GitAuthError(BrevityError::Unauthorized(
                    "malformed basic auth header".to_owned(),
                ))
            })?;
            if !pass.is_empty() {
                pass.to_owned()
            } else if user.starts_with("brv_") {
                user.to_owned()
            } else {
                return Err(GitAuthError(BrevityError::Unauthorized(
                    "empty git credential".to_owned(),
                )));
            }
        } else {
            return Err(GitAuthError(BrevityError::Unauthorized(
                "expected Basic or Bearer auth".to_owned(),
            )));
        };

        if token.is_empty() {
            return Err(GitAuthError(BrevityError::Unauthorized(
                "empty auth token".to_owned(),
            )));
        }

        let principal = authenticate_bearer(state, &token)
            .await
            .map_err(GitAuthError)?;
        Ok(Self(principal))
    }
}

#[derive(Debug, Deserialize)]
pub struct InfoRefsQuery {
    pub service: Option<String>,
}

fn parse_repo_segment(raw: &str) -> Result<RepoName, BrevityError> {
    let trimmed = raw.strip_suffix(".git").unwrap_or(raw);
    RepoName::parse(trimmed)
}

fn valid_git_protocol(headers: &HeaderMap) -> Option<String> {
    let val = headers.get("git-protocol")?.to_str().ok()?.trim();
    if val.is_empty() || val.len() > 64 {
        return None;
    }
    if val
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'=' | b':' | b'-'))
    {
        Some(val.to_owned())
    } else {
        None
    }
}

fn is_gzip(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("gzip"))
}

fn apply_agent_receive_flags(cmd: &mut tokio::process::Command, principal: &Principal) {
    if principal.agent_id().is_some() {
        cmd.arg("-c")
            .arg("receive.denyNonFastForwards=true")
            .arg("-c")
            .arg("receive.denyDeletes=true");
    }
}

pub async fn info_refs(
    State(state): State<AppState>,
    GitPrincipal(principal): GitPrincipal,
    Path((tenant_ident, app_param, repo_seg)): Path<(String, String, String)>,
    Query(query): Query<InfoRefsQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let service = query.service.as_deref().ok_or_else(|| {
        BrevityError::Forbidden("smart http service query parameter is required".to_owned())
    })?;
    let (subcmd, require_write, pkt_header) = match service {
        "git-upload-pack" => ("upload-pack", false, b"001e# service=git-upload-pack\n0000".as_slice()),
        "git-receive-pack" => ("receive-pack", true, b"001f# service=git-receive-pack\n0000".as_slice()),
        _ => {
            return Err(
                BrevityError::Forbidden(format!("unsupported git service '{service}'")).into(),
            );
        }
    };

    let app_slug = AppSlug::parse(&app_param)?;
    let repo_name = parse_repo_segment(&repo_seg)?;
    let ctx = resolve_repo_context(
        &state,
        &principal,
        Some(&tenant_ident),
        &app_slug,
        &repo_name,
        require_write,
    )
    .await?;

    let mut cmd = git_command(&state.config.git_bin);
    if require_write {
        apply_agent_receive_flags(&mut cmd, &principal);
    }
    if let Some(proto) = valid_git_protocol(&headers) {
        cmd.env("GIT_PROTOCOL", proto);
    }
    cmd.arg(subcmd)
        .arg("--stateless-rpc")
        .arg("--advertise-refs")
        .arg(&ctx.repo_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = tokio::time::timeout(GIT_PLUMBING_TIMEOUT, cmd.output())
        .await
        .map_err(|_| BrevityError::GatewayTimeout("git advertise-refs timed out".to_owned()))?
        .map_err(|e| BrevityError::Internal(format!("git {subcmd} spawn failed: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(BrevityError::Internal(format!(
            "git {subcmd} --advertise-refs failed: {}",
            stderr.trim()
        ))
        .into());
    }

    let mut payload = Vec::with_capacity(pkt_header.len() + output.stdout.len());
    payload.extend_from_slice(pkt_header);
    payload.extend_from_slice(&output.stdout);

    let ct = format!("application/x-{service}-advertisement");
    Ok((
        StatusCode::OK,
        [
            (CONTENT_TYPE, HeaderValue::from_str(&ct).unwrap()),
            (CACHE_CONTROL, HeaderValue::from_static(NO_CACHE_VALUE)),
        ],
        payload,
    )
        .into_response())
}

pub async fn upload_pack(
    State(state): State<AppState>,
    GitPrincipal(principal): GitPrincipal,
    Path((tenant_ident, app_param, repo_seg)): Path<(String, String, String)>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let start = Instant::now();
    let app_slug = AppSlug::parse(&app_param)?;
    let repo_name = parse_repo_segment(&repo_seg)?;
    let ctx = resolve_repo_context(
        &state,
        &principal,
        Some(&tenant_ident),
        &app_slug,
        &repo_name,
        false,
    )
    .await?;

    let gzipped = is_gzip(&headers);
    let mut cmd = git_command(&state.config.git_bin);
    if let Some(proto) = valid_git_protocol(&headers) {
        cmd.env("GIT_PROTOCOL", proto);
    }
    cmd.arg("upload-pack")
        .arg("--stateless-rpc")
        .arg(&ctx.repo_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = cmd
        .spawn()
        .map_err(|e| BrevityError::Internal(format!("git upload-pack spawn failed: {e}")))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| BrevityError::Internal("missing upload-pack stdin".to_owned()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| BrevityError::Internal("missing upload-pack stdout".to_owned()))?;

    let bytes_in = stream_body_to_stdin(body, stdin, gzipped, MAX_UPLOAD_PACK_REQ_BYTES).await?;

    let audit_batcher = state.audit_batcher.clone();
    let tenant_id = ctx.tenant.id;
    let user_id = principal.user_id();
    let agent_id = principal.agent_id().map(ToOwned::to_owned);
    let token_id = principal.token_id();
    let app_name = ctx.app_slug.as_str().to_owned();
    let resource = ctx.repo_name.as_str().to_owned();

    let out_stream = stream::unfold(
        (stdout, Some(child), 0u64, false),
        move |(mut out, mut child_opt, mut total_out, done)| {
            let audit_batcher = audit_batcher.clone();
            let agent_id = agent_id.clone();
            let app_name = app_name.clone();
            let resource = resource.clone();
            async move {
                if done {
                    return None;
                }
                let mut buf = vec![0u8; STREAM_CHUNK_SIZE];
                match tokio::time::timeout(GIT_SMART_HTTP_TIMEOUT, out.read(&mut buf)).await {
                    Ok(Ok(0)) => {
                        if let Some(mut child) = child_opt.take() {
                            let _ = tokio::time::timeout(Duration::from_secs(10), child.wait()).await;
                        }
                        audit_batcher.enqueue(OwnedAuditEntry {
                            tenant_id: Some(tenant_id),
                            user_id,
                            agent_id,
                            token_id,
                            app_slug: Some(app_name),
                            surface: "git_http",
                            action: "git_fetch".to_owned(),
                            resource,
                            status_code: 200,
                            latency_ms: start.elapsed().as_millis() as i32,
                            meta: json!({ "bytes_in": bytes_in, "bytes_out": total_out }),
                        });
                        None
                    }
                    Ok(Ok(n)) => {
                        buf.truncate(n);
                        total_out += n as u64;
                        Some((Ok::<Bytes, std::io::Error>(Bytes::from(buf)), (out, child_opt, total_out, false)))
                    }
                    Ok(Err(err)) => {
                        let _ = child_opt.take();
                        Some((Err(err), (out, None, total_out, true)))
                    }
                    Err(_) => {
                        let _ = child_opt.take();
                        Some((
                            Err(std::io::Error::new(
                                std::io::ErrorKind::TimedOut,
                                "git upload-pack timed out",
                            )),
                            (out, None, total_out, true),
                        ))
                    }
                }
            }
        },
    );

    Ok((
        StatusCode::OK,
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static("application/x-git-upload-pack-result"),
            ),
            (CACHE_CONTROL, HeaderValue::from_static(NO_CACHE_VALUE)),
        ],
        Body::from_stream(out_stream),
    )
        .into_response())
}

pub async fn receive_pack(
    State(state): State<AppState>,
    GitPrincipal(principal): GitPrincipal,
    Path((tenant_ident, app_param, repo_seg)): Path<(String, String, String)>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let start = Instant::now();
    let app_slug = AppSlug::parse(&app_param)?;
    let repo_name = parse_repo_segment(&repo_seg)?;
    let ctx = resolve_repo_context(
        &state,
        &principal,
        Some(&tenant_ident),
        &app_slug,
        &repo_name,
        true,
    )
    .await?;

    let gzipped = is_gzip(&headers);
    let max_bytes = state.config.git_max_push_bytes;
    let agent_restricted = principal.agent_id().is_some();

    let mut cmd = git_command(&state.config.git_bin);
    apply_agent_receive_flags(&mut cmd, &principal);
    if let Some(proto) = valid_git_protocol(&headers) {
        cmd.env("GIT_PROTOCOL", proto);
    }
    cmd.arg("receive-pack")
        .arg("--stateless-rpc")
        .arg(&ctx.repo_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| BrevityError::Internal(format!("git receive-pack spawn failed: {e}")))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| BrevityError::Internal("missing receive-pack stdin".to_owned()))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| BrevityError::Internal("missing receive-pack stdout".to_owned()))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| BrevityError::Internal("missing receive-pack stderr".to_owned()))?;

    let stdin_fut = stream_body_to_stdin(body, stdin, gzipped, max_bytes);
    let stdout_fut = read_bounded(&mut stdout, MAX_RECEIVE_PACK_OUT_BYTES);
    let stderr_fut = read_bounded(&mut stderr, 64 * 1024);

    let result = tokio::time::timeout(GIT_SMART_HTTP_TIMEOUT, async {
        tokio::join!(stdin_fut, stdout_fut, stderr_fut)
    })
    .await
    .map_err(|_| BrevityError::GatewayTimeout("git receive-pack timed out".to_owned()))?;

    let (stdin_res, stdout_res, stderr_res) = result;
    let bytes_in = match stdin_res {
        Ok(n) => n,
        Err(err) => {
            let _ = child.kill().await;
            let status_code = err.status_code() as i32;
            let _ = record_audit(
                &state.control_pool,
                AuditEntry {
                    tenant_id: Some(ctx.tenant.id),
                    user_id: principal.user_id(),
                    agent_id: principal.agent_id(),
                    token_id: principal.token_id(),
                    app_slug: Some(ctx.app_slug.as_str()),
                    surface: "git_http",
                    action: "git_push",
                    resource: ctx.repo_name.as_str(),
                    status_code,
                    latency_ms: start.elapsed().as_millis() as i32,
                    meta: json!({ "error": err.to_string(), "agent_restricted": agent_restricted }),
                },
            )
            .await;
            return Err(err.into());
        }
    };

    let out_bytes = stdout_res
        .map_err(|e| BrevityError::Internal(format!("read receive-pack stdout failed: {e}")))?;
    let err_bytes = stderr_res.unwrap_or_default();
    let status = tokio::time::timeout(GIT_PLUMBING_TIMEOUT, child.wait())
        .await
        .map_err(|_| BrevityError::GatewayTimeout("git receive-pack wait timed out".to_owned()))?
        .map_err(|e| BrevityError::Internal(format!("git receive-pack wait failed: {e}")))?;

    if out_bytes.is_empty() && !status.success() {
        let stderr_text = String::from_utf8_lossy(&err_bytes);
        return Err(BrevityError::Internal(format!(
            "git receive-pack failed: {}",
            stderr_text.trim()
        ))
        .into());
    }

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(ctx.tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: Some(ctx.app_slug.as_str()),
            surface: "git_http",
            action: "git_push",
            resource: ctx.repo_name.as_str(),
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({
                "bytes_in": bytes_in,
                "bytes_out": out_bytes.len(),
                "exit_ok": status.success(),
                "agent_restricted": agent_restricted,
            }),
        },
    )
    .await?;

    Ok((
        StatusCode::OK,
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static("application/x-git-receive-pack-result"),
            ),
            (CACHE_CONTROL, HeaderValue::from_static(NO_CACHE_VALUE)),
        ],
        out_bytes,
    )
        .into_response())
}

async fn stream_body_to_stdin(
    body: Body,
    mut stdin: tokio::process::ChildStdin,
    gzipped: bool,
    max_bytes: u64,
) -> Result<u64, BrevityError> {
    let mut stream = body.into_data_stream();
    let mut total: u64 = 0;

    if gzipped {
        let mut decoder = GzDecoder::new(Vec::<u8>::new());
        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res
                .map_err(|e| BrevityError::Validation(format!("request body read failed: {e}")))?;
            decoder
                .write_all(&chunk)
                .map_err(|e| BrevityError::Validation(format!("invalid gzip git body: {e}")))?;
            let decoded = decoder.get_mut();
            if !decoded.is_empty() {
                total = total.saturating_add(decoded.len() as u64);
                if total > max_bytes {
                    return Err(BrevityError::PayloadTooLarge(format!(
                        "git payload exceeds limit of {max_bytes} bytes"
                    )));
                }
                if let Err(err) = stdin.write_all(decoded).await {
                    if err.kind() == std::io::ErrorKind::BrokenPipe {
                        break;
                    }
                    return Err(BrevityError::Internal(format!("git stdin write failed: {err}")));
                }
                decoded.clear();
            }
        }
        let trailing = decoder
            .finish()
            .map_err(|e| BrevityError::Validation(format!("truncated gzip git body: {e}")))?;
        if !trailing.is_empty() {
            total = total.saturating_add(trailing.len() as u64);
            if total > max_bytes {
                return Err(BrevityError::PayloadTooLarge(format!(
                    "git payload exceeds limit of {max_bytes} bytes"
                )));
            }
            if let Err(err) = stdin.write_all(&trailing).await {
                if err.kind() != std::io::ErrorKind::BrokenPipe {
                    return Err(BrevityError::Internal(format!("git stdin write failed: {err}")));
                }
            }
        }
    } else {
        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res
                .map_err(|e| BrevityError::Validation(format!("request body read failed: {e}")))?;
            total = total.saturating_add(chunk.len() as u64);
            if total > max_bytes {
                return Err(BrevityError::PayloadTooLarge(format!(
                    "git payload exceeds limit of {max_bytes} bytes"
                )));
            }
            if let Err(err) = stdin.write_all(&chunk).await {
                if err.kind() == std::io::ErrorKind::BrokenPipe {
                    break;
                }
                return Err(BrevityError::Internal(format!("git stdin write failed: {err}")));
            }
        }
    }

    let _ = stdin.shutdown().await;
    drop(stdin);
    Ok(total)
}

async fn read_bounded<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Vec<u8>, std::io::Error> {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        let remain = max_bytes.saturating_sub(out.len());
        if remain > 0 {
            out.extend_from_slice(&buf[..n.min(remain)]);
        }
    }
    Ok(out)
}
