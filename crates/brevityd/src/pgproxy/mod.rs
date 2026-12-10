use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use hmac::{Hmac, Mac};
use pbkdf2::pbkdf2_hmac;
use rand::rngs::OsRng;
use rand::RngCore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio_rustls::TlsAcceptor;
use uuid::Uuid;

use brevity_core::auth::{has_capability, AppScope, Capability};
use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, TenantUid};

use crate::config::Config;
use crate::control::audit::OwnedAuditEntry;
use crate::control::auth::{resolve_bearer_token, CachedToken};
use crate::control::tenants::resolve_tenant;
use crate::control::AppState;
use crate::db::quote_ident;
use crate::db::roles::{resolve_effective_role, DbAccessLevel};

type HmacSha256 = Hmac<Sha256>;

const PG_PROTOCOL_V3: u32 = 196_608;
const PG_SSL_REQUEST: u32 = 80_877_103;
const PG_CANCEL_REQUEST: u32 = 80_877_102;

static CRYPTO_INIT: OnceLock<()> = OnceLock::new();

type SessionMap = HashMap<Uuid, Vec<(u64, oneshot::Sender<()>)>>;

#[derive(Clone, Default)]
pub struct ActivePgSessions {
    inner: Arc<Mutex<SessionMap>>,
    next_id: Arc<std::sync::atomic::AtomicU64>,
}

impl ActivePgSessions {
    pub fn register(&self, token_id: Uuid) -> (u64, oneshot::Receiver<()>) {
        let id = self
            .next_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        let mut map = self.inner.lock().unwrap();
        map.entry(token_id).or_default().push((id, tx));
        (id, rx)
    }

    pub fn unregister(&self, token_id: Uuid, session_id: u64) {
        let mut map = self.inner.lock().unwrap();
        if let Some(list) = map.get_mut(&token_id) {
            list.retain(|(id, _)| *id != session_id);
            if list.is_empty() {
                map.remove(&token_id);
            }
        }
    }

    pub fn revoke_token(&self, token_id: Uuid) {
        let entries = {
            let mut map = self.inner.lock().unwrap();
            map.remove(&token_id).unwrap_or_default()
        };
        for (_, tx) in entries {
            let _ = tx.send(());
        }
    }
}

pub fn build_tls_acceptor(config: &Config) -> Result<TlsAcceptor, BrevityError> {
    CRYPTO_INIT.get_or_init(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });

    let (certs, key) = match (&config.tls_cert_path, &config.tls_key_path) {
        (Some(cert_path), Some(key_path)) => {
            let cert_file = File::open(cert_path).map_err(|e| {
                BrevityError::Internal(format!("open tls cert {}: {e}", cert_path.display()))
            })?;
            let certs: Vec<CertificateDer<'static>> =
                rustls_pemfile::certs(&mut BufReader::new(cert_file))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| BrevityError::Internal(format!("parse tls cert: {e}")))?;
            let key_file = File::open(key_path).map_err(|e| {
                BrevityError::Internal(format!("open tls key {}: {e}", key_path.display()))
            })?;
            let key: PrivateKeyDer<'static> =
                rustls_pemfile::private_key(&mut BufReader::new(key_file))
                    .map_err(|e| BrevityError::Internal(format!("parse tls key: {e}")))?
                    .ok_or_else(|| {
                        BrevityError::Internal("no private key in tls key file".to_owned())
                    })?;
            (certs, key)
        }
        _ => {
            tracing::warn!(
                "BREVITY_TLS_CERT/BREVITY_TLS_KEY unset; generating self-signed dev TLS cert for PG wire proxy"
            );
            let cert = rcgen::generate_simple_self_signed(vec![
                "localhost".to_owned(),
                "127.0.0.1".to_owned(),
            ])
            .map_err(|e| BrevityError::Internal(format!("self-signed cert gen failed: {e}")))?;
            let cert_der = CertificateDer::from(cert.cert.der().to_vec());
            let key_der = PrivateKeyDer::try_from(cert.key_pair.serialize_der())
                .map_err(|e| BrevityError::Internal(format!("key der error: {e}")))?;
            (vec![cert_der], key_der)
        }
    };

    let tls_cfg = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| BrevityError::Internal(format!("rustls server config error: {e}")))?;

    Ok(TlsAcceptor::from(Arc::new(tls_cfg)))
}

pub async fn serve(
    listener: TcpListener,
    state: AppState,
    acceptor: TlsAcceptor,
) -> Result<(), BrevityError> {
    let upstream_addr = upstream_host_port(&state.config.pg_admin_url)?;
    loop {
        let (stream, _) = listener
            .accept()
            .await
            .map_err(|e| BrevityError::Internal(format!("pgproxy accept failed: {e}")))?;
        let state = state.clone();
        let acceptor = acceptor.clone();
        let upstream_addr = upstream_addr.clone();
        tokio::spawn(async move {
            if let Err(err) = handle_connection(stream, state, acceptor, &upstream_addr).await {
                tracing::debug!("pgproxy connection ended: {err}");
            }
        });
    }
}

fn upstream_host_port(dsn: &str) -> Result<String, BrevityError> {
    let parsed = reqwest::Url::parse(dsn)
        .map_err(|e| BrevityError::Internal(format!("invalid pg admin url: {e}")))?;
    let host = parsed.host_str().unwrap_or("127.0.0.1");
    let port = parsed.port().unwrap_or(5432);
    Ok(format!("{host}:{port}"))
}

async fn handle_connection(
    mut stream: TcpStream,
    state: AppState,
    acceptor: TlsAcceptor,
    upstream_addr: &str,
) -> Result<(), BrevityError> {
    let start = Instant::now();
    let mut header = [0u8; 8];
    stream
        .read_exact(&mut header)
        .await
        .map_err(|e| BrevityError::Internal(format!("read startup header: {e}")))?;
    let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
    let code = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);

    if code == PG_CANCEL_REQUEST && len == 16 {
        let mut rest = [0u8; 8];
        stream
            .read_exact(&mut rest)
            .await
            .map_err(|e| BrevityError::Internal(format!("read cancel payload: {e}")))?;
        let mut upstream = TcpStream::connect(upstream_addr)
            .await
            .map_err(|e| BrevityError::Internal(format!("upstream cancel connect: {e}")))?;
        let mut pkt = [0u8; 16];
        pkt[..8].copy_from_slice(&header);
        pkt[8..].copy_from_slice(&rest);
        upstream
            .write_all(&pkt)
            .await
            .map_err(|e| BrevityError::Internal(format!("upstream cancel write: {e}")))?;
        let _ = upstream.flush().await;
        return Ok(());
    }

    if code != PG_SSL_REQUEST || len != 8 {
        let _ = send_pg_error(
            &mut stream,
            "28000",
            "TLS required for Brevity Postgres proxy",
        )
        .await;
        return Ok(());
    }

    stream
        .write_all(b"S")
        .await
        .map_err(|e| BrevityError::Internal(format!("write ssl ack: {e}")))?;
    let mut client = acceptor
        .accept(stream)
        .await
        .map_err(|e| BrevityError::Internal(format!("tls handshake failed: {e}")))?;

    let params = match read_startup_message(&mut client).await {
        Ok(p) => p,
        Err(e) => {
            let _ = send_pg_error(&mut client, "08P01", &e.to_string()).await;
            return Err(e);
        }
    };

    send_auth_cleartext(&mut client).await?;
    let raw_token = match read_password_message(&mut client).await {
        Ok(p) => p,
        Err(e) => {
            let _ = send_pg_error(&mut client, "28P01", &e.to_string()).await;
            return Err(e);
        }
    };

    let tok = match validate_pg_token(&state, &raw_token).await {
        Ok(t) => t,
        Err(e) => {
            let _ = send_pg_error(&mut client, "28P01", &e.to_string()).await;
            return Err(e);
        }
    };

    let requested_db = params
        .get("database")
        .map(String::as_str)
        .unwrap_or("brevity");
    let (tenant, search_path) = match resolve_pg_target(&state, &tok, requested_db).await {
        Ok(v) => v,
        Err(e) => {
            let _ = send_pg_error(&mut client, "3D000", &e.to_string()).await;
            return Err(e);
        }
    };

    let level = if has_capability(&tok.capabilities, Capability::DbWrite) {
        DbAccessLevel::Write
    } else {
        DbAccessLevel::Read
    };
    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let effective = match resolve_effective_role(
        &state,
        tenant.id,
        &tenant_uid,
        &tok.app_scopes,
        level,
    )
    .await
    {
        Ok(r) => r,
        Err(e) => {
            let _ = send_pg_error(&mut client, "28000", &e.to_string()).await;
            return Err(e);
        }
    };

    let mut upstream = TcpStream::connect(upstream_addr)
        .await
        .map_err(|e| BrevityError::Internal(format!("upstream connect failed: {e}")))?;

    let app_name = format!(
        "brevity:{}:{}",
        tok.user_id.map(|u| u.to_string()).unwrap_or_default(),
        tok.agent_id
    );
    let options = format!("-c search_path={search_path} -c statement_timeout=30000");
    send_upstream_startup(
        &mut upstream,
        &effective.role_name,
        &effective.db_name,
        &app_name,
        &options,
    )
    .await?;

    if let Err(e) = authenticate_upstream(
        &mut upstream,
        &mut client,
        &effective.role_name,
        &effective.password,
    )
    .await
    {
        let _ = send_pg_error(&mut client, "28P01", &e.to_string()).await;
        return Err(e);
    }

    let (session_id, revoke_rx) = state.active_pg_sessions.register(tok.id);
    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: tok.user_id,
        agent_id: Some(tok.agent_id.clone()),
        token_id: Some(tok.id),
        app_slug: None,
        surface: "pg_wire",
        action: "connect".to_owned(),
        resource: requested_db.to_owned(),
        status_code: 200,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({ "role": effective.role_name, "search_path": search_path }),
    });

    tokio::select! {
        _ = tokio::io::copy_bidirectional(&mut client, &mut upstream) => {}
        _ = revoke_rx => {
            let _ = send_pg_error(&mut client, "57P01", "token revoked").await;
        }
    }

    state.active_pg_sessions.unregister(tok.id, session_id);
    Ok(())
}

async fn validate_pg_token(state: &AppState, raw_token: &str) -> Result<CachedToken, BrevityError> {
    if !raw_token.starts_with("brv_") {
        return Err(BrevityError::Unauthorized(
            "expected brv_ capability token as password".to_owned(),
        ));
    }
    let tok = resolve_bearer_token(state, raw_token).await?;
    if !has_capability(&tok.capabilities, Capability::DirectPg) {
        return Err(BrevityError::Forbidden(
            "direct:pg capability required".to_owned(),
        ));
    }
    if !has_capability(&tok.capabilities, Capability::DbRead) {
        return Err(BrevityError::Forbidden(
            "db:read or db:write capability required".to_owned(),
        ));
    }
    Ok(tok)
}

async fn resolve_pg_target(
    state: &AppState,
    tok: &CachedToken,
    requested_db: &str,
) -> Result<(crate::control::tenants::TenantView, String), BrevityError> {
    let tenant = resolve_tenant(&state.control_pool, &tok.tenant_id.to_string()).await?;
    if requested_db == "brevity" || requested_db == tenant.slug || requested_db == tenant.pg_db_name
    {
        let mut schemas = match &tok.app_scopes {
            AppScope::List { apps } => apps
                .iter()
                .map(|a| quote_ident(a.as_str()))
                .collect::<Vec<_>>(),
            AppScope::All => {
                let slugs: Vec<String> = sqlx::query_scalar(
                    "SELECT slug FROM apps WHERE tenant_id = $1 ORDER BY slug ASC",
                )
                .bind(tenant.id)
                .fetch_all(&state.control_pool)
                .await
                .map_err(|e| BrevityError::Internal(format!("list apps failed: {e}")))?;
                slugs.into_iter().map(|s| quote_ident(&s)).collect()
            }
        };
        schemas.push("public".to_owned());
        return Ok((tenant, schemas.join(",")));
    }

    let app_slug = AppSlug::parse(requested_db)?;
    if !tok.app_scopes.allows(&app_slug) {
        return Err(BrevityError::Forbidden(format!(
            "token is not scoped for app '{}'",
            app_slug
        )));
    }
    Ok((tenant, format!("{},public", quote_ident(app_slug.as_str()))))
}

async fn read_startup_message<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<HashMap<String, String>, BrevityError> {
    let mut header = [0u8; 8];
    stream
        .read_exact(&mut header)
        .await
        .map_err(|e| BrevityError::Internal(format!("read startup msg: {e}")))?;
    let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let proto = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
    if proto != PG_PROTOCOL_V3 || !(8..=16_384).contains(&len) {
        return Err(BrevityError::Validation(
            "invalid postgres startup message".to_owned(),
        ));
    }
    let mut body = vec![0u8; len - 8];
    stream
        .read_exact(&mut body)
        .await
        .map_err(|e| BrevityError::Internal(format!("read startup body: {e}")))?;

    let mut params = HashMap::new();
    let mut parts = body.split(|&b| b == 0);
    while let Some(k) = parts.next() {
        if k.is_empty() {
            break;
        }
        let Some(v) = parts.next() else {
            break;
        };
        params.insert(
            String::from_utf8_lossy(k).into_owned(),
            String::from_utf8_lossy(v).into_owned(),
        );
    }
    Ok(params)
}

async fn send_auth_cleartext<S: AsyncWrite + Unpin>(stream: &mut S) -> Result<(), BrevityError> {
    let mut buf = Vec::with_capacity(9);
    buf.push(b'R');
    buf.extend_from_slice(&8u32.to_be_bytes());
    buf.extend_from_slice(&3u32.to_be_bytes());
    stream
        .write_all(&buf)
        .await
        .map_err(|e| BrevityError::Internal(format!("write auth cleartext: {e}")))?;
    stream
        .flush()
        .await
        .map_err(|e| BrevityError::Internal(format!("flush auth cleartext: {e}")))
}

async fn read_password_message<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<String, BrevityError> {
    let mut tag = [0u8; 1];
    stream
        .read_exact(&mut tag)
        .await
        .map_err(|e| BrevityError::Unauthorized(format!("read password tag: {e}")))?;
    if tag[0] != b'p' {
        return Err(BrevityError::Unauthorized(
            "expected password message".to_owned(),
        ));
    }
    let mut len_buf = [0u8; 4];
    stream
        .read_exact(&mut len_buf)
        .await
        .map_err(|e| BrevityError::Unauthorized(format!("read password len: {e}")))?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if !(5..=4096).contains(&len) {
        return Err(BrevityError::Unauthorized(
            "invalid password length".to_owned(),
        ));
    }
    let mut payload = vec![0u8; len - 4];
    stream
        .read_exact(&mut payload)
        .await
        .map_err(|e| BrevityError::Unauthorized(format!("read password payload: {e}")))?;
    if payload.last() == Some(&0) {
        payload.pop();
    }
    String::from_utf8(payload)
        .map_err(|_| BrevityError::Unauthorized("non-utf8 password".to_owned()))
}

async fn send_pg_error<S: AsyncWrite + Unpin>(
    stream: &mut S,
    sqlstate: &str,
    message: &str,
) -> Result<(), BrevityError> {
    let mut payload = Vec::new();
    payload.push(b'S');
    payload.extend_from_slice(b"FATAL\0");
    payload.push(b'C');
    payload.extend_from_slice(sqlstate.as_bytes());
    payload.push(0);
    payload.push(b'M');
    payload.extend_from_slice(message.as_bytes());
    payload.push(0);
    payload.push(0);

    let len = (payload.len() + 4) as u32;
    let mut frame = Vec::with_capacity(1 + 4 + payload.len());
    frame.push(b'E');
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(&payload);
    stream
        .write_all(&frame)
        .await
        .map_err(|e| BrevityError::Internal(format!("write pg error: {e}")))?;
    let _ = stream.flush().await;
    Ok(())
}

async fn send_upstream_startup<S: AsyncWrite + Unpin>(
    stream: &mut S,
    user: &str,
    database: &str,
    application_name: &str,
    options: &str,
) -> Result<(), BrevityError> {
    let mut body = Vec::new();
    body.extend_from_slice(&PG_PROTOCOL_V3.to_be_bytes());
    for (k, v) in [
        ("user", user),
        ("database", database),
        ("application_name", application_name),
        ("options", options),
    ] {
        body.extend_from_slice(k.as_bytes());
        body.push(0);
        body.extend_from_slice(v.as_bytes());
        body.push(0);
    }
    body.push(0);

    let len = (body.len() + 4) as u32;
    let mut frame = Vec::with_capacity(4 + body.len());
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(&body);
    stream
        .write_all(&frame)
        .await
        .map_err(|e| BrevityError::Internal(format!("write upstream startup: {e}")))?;
    stream
        .flush()
        .await
        .map_err(|e| BrevityError::Internal(format!("flush upstream startup: {e}")))
}

async fn read_backend_msg<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<(u8, Vec<u8>), BrevityError> {
    let mut header = [0u8; 5];
    stream
        .read_exact(&mut header)
        .await
        .map_err(|e| BrevityError::Internal(format!("read upstream msg header: {e}")))?;
    let tag = header[0];
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    if !(4..=1_048_576).contains(&len) {
        return Err(BrevityError::Internal(
            "invalid upstream message length".to_owned(),
        ));
    }
    let mut payload = vec![0u8; len - 4];
    stream
        .read_exact(&mut payload)
        .await
        .map_err(|e| BrevityError::Internal(format!("read upstream msg payload: {e}")))?;
    Ok((tag, payload))
}

async fn write_pg_msg<S: AsyncWrite + Unpin>(
    stream: &mut S,
    tag: u8,
    payload: &[u8],
) -> Result<(), BrevityError> {
    let len = (payload.len() + 4) as u32;
    let mut frame = Vec::with_capacity(5 + payload.len());
    frame.push(tag);
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(payload);
    stream
        .write_all(&frame)
        .await
        .map_err(|e| BrevityError::Internal(format!("write pg msg: {e}")))?;
    stream
        .flush()
        .await
        .map_err(|e| BrevityError::Internal(format!("flush pg msg: {e}")))
}

async fn authenticate_upstream<U: AsyncRead + AsyncWrite + Unpin, C: AsyncWrite + Unpin>(
    upstream: &mut U,
    client: &mut C,
    user: &str,
    password: &str,
) -> Result<(), BrevityError> {
    let mut scram_state: Option<ScramClientState> = None;

    loop {
        let (tag, payload) = read_backend_msg(upstream).await?;
        match tag {
            b'R' => {
                if payload.len() < 4 {
                    return Err(BrevityError::Internal("malformed auth message".to_owned()));
                }
                let auth_code =
                    u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
                match auth_code {
                    0 => {
                        write_pg_msg(client, b'R', &payload).await?;
                        break;
                    }
                    3 => {
                        let mut pw = password.as_bytes().to_vec();
                        pw.push(0);
                        write_pg_msg(upstream, b'p', &pw).await?;
                    }
                    10 => {
                        let mechs = String::from_utf8_lossy(&payload[4..]);
                        if !mechs.split('\0').any(|m| m == "SCRAM-SHA-256") {
                            return Err(BrevityError::Internal(
                                "upstream does not offer SCRAM-SHA-256".to_owned(),
                            ));
                        }
                        let mut nonce_bytes = [0u8; 18];
                        OsRng.fill_bytes(&mut nonce_bytes);
                        let client_nonce = STANDARD.encode(nonce_bytes);
                        let bare = format!("n={user},r={client_nonce}");
                        let client_first = format!("n,,{bare}");

                        let mut sasl_init = Vec::new();
                        sasl_init.extend_from_slice(b"SCRAM-SHA-256\0");
                        sasl_init.extend_from_slice(&(client_first.len() as u32).to_be_bytes());
                        sasl_init.extend_from_slice(client_first.as_bytes());
                        write_pg_msg(upstream, b'p', &sasl_init).await?;

                        scram_state = Some(ScramClientState {
                            client_nonce,
                            client_first_bare: bare,
                            expected_server_sig: None,
                        });
                    }
                    11 => {
                        let state = scram_state.as_mut().ok_or_else(|| {
                            BrevityError::Internal("unexpected SASLContinue".to_owned())
                        })?;
                        let server_first =
                            String::from_utf8(payload[4..].to_vec()).map_err(|_| {
                                BrevityError::Internal("invalid utf8 in SASLContinue".to_owned())
                            })?;
                        let (client_final, expected_sig) =
                            scram_client_final(state, &server_first, password)?;
                        state.expected_server_sig = Some(expected_sig);
                        write_pg_msg(upstream, b'p', client_final.as_bytes()).await?;
                    }
                    12 => {
                        let state = scram_state.as_ref().ok_or_else(|| {
                            BrevityError::Internal("unexpected SASLFinal".to_owned())
                        })?;
                        let server_final =
                            String::from_utf8(payload[4..].to_vec()).map_err(|_| {
                                BrevityError::Internal("invalid utf8 in SASLFinal".to_owned())
                            })?;
                        let expected = state.expected_server_sig.as_deref().ok_or_else(|| {
                            BrevityError::Internal("missing expected server signature".to_owned())
                        })?;
                        let expected_field = format!("v={expected}");
                        if !server_final.split(',').any(|part| part == expected_field) {
                            return Err(BrevityError::Internal(
                                "SCRAM server signature mismatch".to_owned(),
                            ));
                        }
                    }
                    other => {
                        return Err(BrevityError::Internal(format!(
                            "unsupported upstream auth method {other}"
                        )));
                    }
                }
            }
            b'E' => {
                write_pg_msg(client, tag, &payload).await?;
                return Err(BrevityError::Unauthorized(
                    "upstream authentication rejected".to_owned(),
                ));
            }
            other => {
                write_pg_msg(client, other, &payload).await?;
            }
        }
    }

    loop {
        let (tag, payload) = read_backend_msg(upstream).await?;
        write_pg_msg(client, tag, &payload).await?;
        if tag == b'Z' {
            return Ok(());
        }
        if tag == b'E' {
            return Err(BrevityError::Internal("upstream startup error".to_owned()));
        }
    }
}

struct ScramClientState {
    client_nonce: String,
    client_first_bare: String,
    expected_server_sig: Option<String>,
}

fn scram_client_final(
    state: &ScramClientState,
    server_first: &str,
    password: &str,
) -> Result<(String, String), BrevityError> {
    let mut r_val = None;
    let mut s_val = None;
    let mut i_val = None;
    for part in server_first.split(',') {
        if let Some(v) = part.strip_prefix("r=") {
            r_val = Some(v);
        } else if let Some(v) = part.strip_prefix("s=") {
            s_val = Some(v);
        } else if let Some(v) = part.strip_prefix("i=") {
            i_val = Some(v);
        }
    }
    let full_nonce = r_val.ok_or_else(|| BrevityError::Internal("scram missing r=".to_owned()))?;
    if !full_nonce.starts_with(&state.client_nonce) {
        return Err(BrevityError::Internal(
            "scram server nonce mismatch".to_owned(),
        ));
    }
    let salt_b64 = s_val.ok_or_else(|| BrevityError::Internal("scram missing s=".to_owned()))?;
    let salt = STANDARD
        .decode(salt_b64)
        .map_err(|_| BrevityError::Internal("scram invalid salt".to_owned()))?;
    let iterations: u32 = i_val
        .ok_or_else(|| BrevityError::Internal("scram missing i=".to_owned()))?
        .parse()
        .map_err(|_| BrevityError::Internal("scram invalid iterations".to_owned()))?;

    let mut salted_password = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, iterations, &mut salted_password);

    let client_key = hmac_sha256(&salted_password, b"Client Key")?;
    let stored_key: [u8; 32] = Sha256::digest(client_key).into();
    let client_final_without_proof = format!("c=biws,r={full_nonce}");
    let auth_message = format!(
        "{},{},{}",
        state.client_first_bare, server_first, client_final_without_proof
    );
    let client_sig = hmac_sha256(&stored_key, auth_message.as_bytes())?;
    let mut proof = [0u8; 32];
    for i in 0..32 {
        proof[i] = client_key[i] ^ client_sig[i];
    }

    let server_key = hmac_sha256(&salted_password, b"Server Key")?;
    let server_sig = hmac_sha256(&server_key, auth_message.as_bytes())?;

    let client_final = format!("{client_final_without_proof},p={}", STANDARD.encode(proof));
    Ok((client_final, STANDARD.encode(server_sig)))
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<[u8; 32], BrevityError> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key)
        .map_err(|e| BrevityError::Internal(format!("scram hmac init: {e}")))?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().into())
}
