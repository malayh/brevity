use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{anyhow, Result};
use futures_util::{SinkExt, StreamExt};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

use crate::machine::client_exec::to_ws_url;

pub struct TunnelHandle {
    pub local_addr: String,
    pub task: JoinHandle<()>,
    unix_path: Option<PathBuf>,
}

impl TunnelHandle {
    pub fn abort(self) {
        self.task.abort();
        if let Some(p) = self.unix_path {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[derive(Debug, Clone)]
pub enum TunnelTarget {
    Service(String),
    Remote(String),
}

pub async fn start_local_tunnel(
    base_url: &str,
    token: &str,
    machine: &str,
    tenant: Option<&str>,
    wait: u64,
    target: TunnelTarget,
    local_spec: &str,
) -> Result<TunnelHandle> {
    let (service, remote) = match &target {
        TunnelTarget::Service(s) => (Some(s.as_str()), None),
        TunnelTarget::Remote(r) => (None, Some(r.as_str())),
    };
    let ws_url = build_tunnel_ws_url(base_url, machine, tenant, wait, service, remote)?;
    let tok = token.to_owned();

    if let Some(raw_unix) = local_spec.strip_prefix("unix://") {
        #[cfg(unix)]
        {
            let path = PathBuf::from(raw_unix);
            if path.exists() {
                let _ = std::fs::remove_file(&path);
            }
            let listener = UnixListener::bind(&path)?;
            let addr_label = format!("unix://{}", path.display());
            let task = tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let ws_u = ws_url.clone();
                    let t = tok.clone();
                    tokio::spawn(async move {
                        let (r, w) = stream.into_split();
                        let _ = bridge_stream_to_ws(r, w, &ws_u, &t).await;
                    });
                }
            });
            return Ok(TunnelHandle {
                local_addr: addr_label,
                task,
                unix_path: Some(path),
            });
        }
        #[cfg(not(unix))]
        {
            let _ = raw_unix;
            return Err(anyhow!(
                "unix local listener not supported on this platform"
            ));
        }
    }

    let bind_addr = normalize_tcp_bind(local_spec)?;
    let listener = TcpListener::bind(&bind_addr).await?;
    let bound = listener.local_addr()?;
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let _ = stream.set_nodelay(true);
            let ws_u = ws_url.clone();
            let t = tok.clone();
            tokio::spawn(async move {
                let (r, w) = stream.into_split();
                let _ = bridge_stream_to_ws(r, w, &ws_u, &t).await;
            });
        }
    });
    Ok(TunnelHandle {
        local_addr: bound.to_string(),
        task,
        unix_path: None,
    })
}

pub struct BrowserProxyHandle {
    pub local_port: u16,
    pub remote_port: u16,
    pub browser: String,
    pub browser_id: Option<String>,
    pub mode: String,
    pub http_url: String,
    pub ws_url: Option<String>,
    pub task: JoinHandle<()>,
}

#[allow(clippy::too_many_arguments)]
pub async fn start_browser_proxy(
    base_url: &str,
    token: &str,
    machine: &str,
    tenant: Option<&str>,
    wait: u64,
    local_port: u16,
    headless_override: Option<bool>,
    browser: Option<&str>,
) -> Result<BrowserProxyHandle> {
    let mut qs = Vec::new();
    if let Some(t) = tenant {
        qs.push(format!("tenant={}", encode_q(t)));
    }
    if wait > 0 {
        qs.push(format!("wait={wait}"));
    }
    let ensure_url = if qs.is_empty() {
        format!(
            "{}/v1/machines/{machine}/browser/ensure",
            base_url.trim_end_matches('/')
        )
    } else {
        format!(
            "{}/v1/machines/{machine}/browser/ensure?{}",
            base_url.trim_end_matches('/'),
            qs.join("&")
        )
    };

    let client = reqwest::Client::new();
    let resp = client
        .post(&ensure_url)
        .bearer_auth(token)
        .json(&json!({
            "headless_override": headless_override,
            "browser": browser,
        }))
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(anyhow!("browser ensure failed ({status}): {text}"));
    }
    let ensured: Value = resp.json().await?;
    let remote_port = ensured["remote_port"]
        .as_u64()
        .ok_or_else(|| anyhow!("missing remote_port"))? as u16;
    let browser_name = ensured["browser"].as_str().unwrap_or("chromium").to_owned();
    let browser_id = ensured["browser_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let mode = ensured["mode"].as_str().unwrap_or("cdp").to_owned();
    let ensured_ws_path = ensured["ws_path"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let ws_tunnel_url = build_tunnel_ws_url(
        base_url,
        machine,
        tenant,
        wait,
        Some("cdp"),
        browser_id.as_deref(),
    )?;
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], local_port))).await?;
    let actual_local_port = listener.local_addr()?.port();
    let tok = token.to_owned();

    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let _ = stream.set_nodelay(true);
            let ws_u = ws_tunnel_url.clone();
            let t = tok.clone();
            tokio::spawn(async move {
                if actual_local_port == remote_port {
                    let (r, w) = stream.into_split();
                    let _ = bridge_stream_to_ws(r, w, &ws_u, &t).await;
                } else {
                    let _ =
                        handle_cdp_rewrite_conn(stream, &ws_u, &t, actual_local_port, remote_port)
                            .await;
                }
            });
        }
    });

    let http_url = format!("http://127.0.0.1:{actual_local_port}");
    let ws_url = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(3))
        .build()
        .ok()
        .map(|c| (c, format!("{http_url}/json/version")));
    let resolved_ws = match ws_url {
        Some((c, u)) => match c.get(u).send().await {
            Ok(r) if r.status().is_success() => r
                .json::<Value>()
                .await
                .ok()
                .and_then(|v| v["webSocketDebuggerUrl"].as_str().map(ToOwned::to_owned)),
            _ => None,
        },
        None => None,
    }
    .or_else(|| ensured_ws_path.map(|p| format!("ws://127.0.0.1:{actual_local_port}{p}")));

    Ok(BrowserProxyHandle {
        local_port: actual_local_port,
        remote_port,
        browser: browser_name,
        browser_id,
        mode,
        http_url,
        ws_url: resolved_ws,
        task,
    })
}

async fn handle_cdp_rewrite_conn(
    mut client_stream: TcpStream,
    ws_url: &str,
    token: &str,
    local_port: u16,
    remote_port: u16,
) -> Result<()> {
    let mut head_buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = client_stream.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        head_buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_subslice(&head_buf, b"\r\n\r\n") {
            break pos + 4;
        }
        if head_buf.len() > 64 * 1024 {
            return Err(anyhow!("request headers too large"));
        }
    };

    let head_str = String::from_utf8_lossy(&head_buf[..header_end]);
    let trailing = &head_buf[header_end..];
    let is_ws = head_str.to_ascii_lowercase().contains("upgrade: websocket");
    let rewritten_head = rewrite_request_host(&head_str, remote_port);

    let mut req = ws_url.into_client_request()?;
    req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}"))?,
    );
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let (ws_stream, _) = tokio_tungstenite::connect_async(req).await?;
    let (mut ws_tx, mut ws_rx) = ws_stream.split();

    let mut first_payload = rewritten_head.into_bytes();
    first_payload.extend_from_slice(trailing);
    ws_tx.send(Message::Binary(first_payload.into())).await?;

    if is_ws {
        let (mut r, mut w) = client_stream.into_split();
        let mut rbuf = vec![0u8; 32 * 1024];
        loop {
            tokio::select! {
                n_res = r.read(&mut rbuf) => {
                    match n_res {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if ws_tx.send(Message::Binary(rbuf[..n].to_vec().into())).await.is_err() {
                                break;
                            }
                        }
                    }
                }
                ws_msg = ws_rx.next() => {
                    match ws_msg {
                        Some(Ok(Message::Binary(b))) => {
                            let wr = w.write_all(&b).await;
                            if wr.is_err() {
                                break;
                            }
                        }
                        Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                        _ => {}
                    }
                }
            }
        }
        let _ = w.shutdown().await;
        return Ok(());
    }

    let mut raw_resp = Vec::new();
    while let Some(msg) = ws_rx.next().await {
        match msg {
            Ok(Message::Binary(b)) => raw_resp.extend_from_slice(&b),
            Ok(Message::Close(_)) | Err(_) => break,
            _ => {}
        }
    }

    let final_resp = rewrite_cdp_http_response(&raw_resp, remote_port, local_port);
    let _ = client_stream.write_all(&final_resp).await;
    let _ = client_stream.shutdown().await;
    Ok(())
}

fn rewrite_request_host(raw_head: &str, remote_port: u16) -> String {
    let mut lines = Vec::new();
    let mut replaced = false;
    for line in raw_head.split("\r\n") {
        if line.is_empty() {
            continue;
        }
        if line.to_ascii_lowercase().starts_with("host:") {
            lines.push(format!("Host: 127.0.0.1:{remote_port}"));
            replaced = true;
        } else if line.to_ascii_lowercase().starts_with("connection:") {
            if raw_head.to_ascii_lowercase().contains("upgrade: websocket") {
                lines.push(line.to_owned());
            } else {
                lines.push("Connection: close".to_owned());
            }
        } else {
            lines.push(line.to_owned());
        }
    }
    if !replaced {
        lines.push(format!("Host: 127.0.0.1:{remote_port}"));
    }
    if !raw_head.to_ascii_lowercase().contains("upgrade: websocket")
        && !lines
            .iter()
            .any(|l| l.to_ascii_lowercase().starts_with("connection:"))
    {
        lines.push("Connection: close".to_owned());
    }
    format!("{}\r\n\r\n", lines.join("\r\n"))
}

fn rewrite_cdp_http_response(raw: &[u8], remote_port: u16, local_port: u16) -> Vec<u8> {
    let Some(split) = find_subslice(raw, b"\r\n\r\n") else {
        return raw.to_vec();
    };
    let head = String::from_utf8_lossy(&raw[..split]);
    let body_bytes = &raw[split + 4..];
    let body_str = String::from_utf8_lossy(body_bytes);
    let new_body = body_str
        .replace(
            &format!("127.0.0.1:{remote_port}"),
            &format!("127.0.0.1:{local_port}"),
        )
        .replace(
            &format!("localhost:{remote_port}"),
            &format!("127.0.0.1:{local_port}"),
        );
    let new_body_bytes = new_body.into_bytes();

    let mut new_head_lines = Vec::new();
    let mut has_cl = false;
    for line in head.split("\r\n") {
        if line.to_ascii_lowercase().starts_with("content-length:") {
            new_head_lines.push(format!("Content-Length: {}", new_body_bytes.len()));
            has_cl = true;
        } else {
            new_head_lines.push(line.to_owned());
        }
    }
    if !has_cl {
        new_head_lines.push(format!("Content-Length: {}", new_body_bytes.len()));
    }
    let mut out = format!("{}\r\n\r\n", new_head_lines.join("\r\n")).into_bytes();
    out.extend_from_slice(&new_body_bytes);
    out
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

pub async fn bridge_stream_to_ws<R, W>(
    mut reader: R,
    mut writer: W,
    ws_url: &str,
    token: &str,
) -> Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut req = ws_url.into_client_request()?;
    req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}"))?,
    );
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let (ws_stream, _) = tokio_tungstenite::connect_async(req).await?;
    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let mut buf = vec![0u8; 32 * 1024];

    loop {
        tokio::select! {
            read_res = reader.read(&mut buf) => {
                match read_res {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if ws_tx.send(Message::Binary(buf[..n].to_vec().into())).await.is_err() {
                            break;
                        }
                    }
                }
            }
            ws_msg = ws_rx.next() => {
                match ws_msg {
                    Some(Ok(Message::Binary(b))) => {
                        let wr = writer.write_all(&b).await;
                        if wr.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    _ => {}
                }
            }
        }
    }
    let _ = ws_tx.send(Message::Close(None)).await;
    let _ = writer.shutdown().await;
    Ok(())
}

pub fn build_tunnel_ws_url(
    base_url: &str,
    machine: &str,
    tenant: Option<&str>,
    wait: u64,
    service: Option<&str>,
    remote: Option<&str>,
) -> Result<String> {
    let ws_base = to_ws_url(base_url)?;
    let mut qs = Vec::new();
    if let Some(t) = tenant {
        qs.push(format!("tenant={}", encode_q(t)));
    }
    if wait > 0 {
        qs.push(format!("wait={wait}"));
    }
    if let Some(s) = service {
        qs.push(format!("service={}", encode_q(s)));
    }
    if let Some(r) = remote {
        qs.push(format!("target={}", encode_q(r)));
    }
    if qs.is_empty() {
        return Err(anyhow!("provide --service or --remote"));
    }
    Ok(format!(
        "{ws_base}/v1/machines/{machine}/tunnel?{}",
        qs.join("&")
    ))
}

fn normalize_tcp_bind(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if let Ok(port) = trimmed.parse::<u16>() {
        return Ok(format!("127.0.0.1:{port}"));
    }
    if let Some(port_str) = trimmed.strip_prefix(':') {
        let port: u16 = port_str
            .parse()
            .map_err(|_| anyhow!("invalid local port '{trimmed}'"))?;
        return Ok(format!("127.0.0.1:{port}"));
    }
    Ok(trimmed.to_owned())
}

fn encode_q(raw: &str) -> String {
    utf8_percent_encode(raw, NON_ALPHANUMERIC).to_string()
}
