use std::io::Write;

use anyhow::{anyhow, Result};
use futures_util::{SinkExt, StreamExt};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

pub struct ExecCliOpts<'a> {
    pub base_url: &'a str,
    pub token: &'a str,
    pub machine: &'a str,
    pub tenant: Option<&'a str>,
    pub wait: u64,
    pub cwd: Option<&'a str>,
    pub timeout_secs: Option<u64>,
    pub shell: bool,
    pub env_pairs: &'a [String],
    pub cmd: &'a [String],
}

pub async fn run_exec_cli(opts: ExecCliOpts<'_>) -> Result<i32> {
    if opts.cmd.is_empty() {
        return Err(anyhow!("provide a command after --"));
    }
    let mut env_map = serde_json::Map::new();
    for pair in opts.env_pairs {
        let (k, v) = pair
            .split_once('=')
            .ok_or_else(|| anyhow!("invalid --env '{pair}': expected KEY=VALUE"))?;
        env_map.insert(k.to_owned(), Value::String(v.to_owned()));
    }

    let mut qs = vec!["stream=true".to_owned()];
    if let Some(t) = opts.tenant {
        qs.push(format!("tenant={}", encode_q(t)));
    }
    if opts.wait > 0 {
        qs.push(format!("wait={}", opts.wait));
    }
    let url = format!(
        "{}/v1/machines/{}/exec?{}",
        opts.base_url.trim_end_matches('/'),
        opts.machine,
        qs.join("&")
    );

    let client = reqwest::Client::new();
    let resp = client
        .post(&url)
        .bearer_auth(opts.token)
        .json(&json!({
            "cmd": opts.cmd,
            "shell": opts.shell,
            "cwd": opts.cwd.unwrap_or(""),
            "env": env_map,
            "timeout_secs": opts.timeout_secs.unwrap_or(0),
        }))
        .send()
        .await?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(anyhow!("server returned {status}: {text}"));
    }

    let mut exit_code = 0;
    let mut buf = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk?;
        buf.extend_from_slice(&bytes);
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line = buf.drain(..=pos).collect::<Vec<u8>>();
            let text = String::from_utf8_lossy(&line);
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                match val["type"].as_str() {
                    Some("stdout") => {
                        if let Some(data) = val["data"].as_str() {
                            let mut out = std::io::stdout().lock();
                            let _ = out.write_all(data.as_bytes());
                            let _ = out.flush();
                        }
                    }
                    Some("stderr") => {
                        if let Some(data) = val["data"].as_str() {
                            let mut err = std::io::stderr().lock();
                            let _ = err.write_all(data.as_bytes());
                            let _ = err.flush();
                        }
                    }
                    Some("exit") => {
                        exit_code = val["exit_code"].as_i64().unwrap_or(0) as i32;
                    }
                    Some("error") => {
                        let msg = val["message"].as_str().unwrap_or("exec error");
                        return Err(anyhow!("{msg}"));
                    }
                    _ => {}
                }
            }
        }
    }

    Ok(exit_code)
}

pub async fn run_shell_cli(
    base_url: &str,
    token: &str,
    machine: &str,
    tenant: Option<&str>,
    wait: u64,
    cwd: Option<&str>,
    cmd: &[String],
) -> Result<i32> {
    let (cols, rows) = terminal_size();
    let mut qs = vec![format!("cols={cols}"), format!("rows={rows}")];
    if let Some(t) = tenant {
        qs.push(format!("tenant={}", encode_q(t)));
    }
    if wait > 0 {
        qs.push(format!("wait={wait}"));
    }
    if let Some(c) = cwd {
        qs.push(format!("cwd={}", encode_q(c)));
    }
    for arg in cmd {
        qs.push(format!("cmd={}", encode_q(arg)));
    }

    let ws_base = to_ws_url(base_url)?;
    let ws_url = format!("{ws_base}/v1/machines/{machine}/pty?{}", qs.join("&"));
    let mut req = ws_url.into_client_request()?;
    req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}"))?,
    );

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let (ws_stream, _) = tokio_tungstenite::connect_async(req).await?;
    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let _raw_guard = RawModeGuard::enter();

    let mut stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut stdin_buf = [0u8; 4096];
    let mut exit_code = 0;

    #[cfg(unix)]
    let mut sigwinch =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::window_change())?;

    loop {
        #[cfg(unix)]
        tokio::select! {
            read_res = stdin.read(&mut stdin_buf) => {
                match read_res {
                    Ok(0) => break,
                    Ok(n) => {
                        if ws_tx.send(Message::Binary(stdin_buf[..n].to_vec().into())).await.is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            _ = sigwinch.recv() => {
                let (c, r) = terminal_size();
                let msg = json!({ "type": "resize", "cols": c, "rows": r }).to_string();
                let _ = ws_tx.send(Message::Text(msg.into())).await;
            }
            ws_msg = ws_rx.next() => {
                match ws_msg {
                    Some(Ok(Message::Binary(data))) => {
                        let _ = stdout.write_all(&data).await;
                        let _ = stdout.flush().await;
                    }
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(val) = serde_json::from_str::<Value>(&text) {
                            if val["type"].as_str() == Some("exit") {
                                exit_code = val["code"].as_i64().unwrap_or(0) as i32;
                                break;
                            }
                            if val["type"].as_str() == Some("error") {
                                let msg = val["message"].as_str().unwrap_or("pty error");
                                return Err(anyhow!("{msg}"));
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(err)) => return Err(anyhow!("pty stream error: {err}")),
                    _ => {}
                }
            }
        }
        #[cfg(not(unix))]
        tokio::select! {
            read_res = stdin.read(&mut stdin_buf) => {
                match read_res {
                    Ok(0) => break,
                    Ok(n) => {
                        if ws_tx.send(Message::Binary(stdin_buf[..n].to_vec().into())).await.is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            ws_msg = ws_rx.next() => {
                match ws_msg {
                    Some(Ok(Message::Binary(data))) => {
                        let _ = stdout.write_all(&data).await;
                        let _ = stdout.flush().await;
                    }
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(val) = serde_json::from_str::<Value>(&text) {
                            if val["type"].as_str() == Some("exit") {
                                exit_code = val["code"].as_i64().unwrap_or(0) as i32;
                                break;
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(err)) => return Err(anyhow!("pty stream error: {err}")),
                    _ => {}
                }
            }
        }
    }

    Ok(exit_code)
}

pub fn to_ws_url(base_url: &str) -> Result<String> {
    let trimmed = base_url.trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://") {
        Ok(format!("wss://{rest}"))
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        Ok(format!("ws://{rest}"))
    } else {
        Err(anyhow!("unsupported BREVITY_URL scheme: {base_url}"))
    }
}

fn encode_q(raw: &str) -> String {
    utf8_percent_encode(raw, NON_ALPHANUMERIC).to_string()
}

#[cfg(unix)]
fn terminal_size() -> (u32, u32) {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) };
    if rc == 0 && ws.ws_col > 0 && ws.ws_row > 0 {
        (ws.ws_col as u32, ws.ws_row as u32)
    } else {
        (80, 24)
    }
}

#[cfg(not(unix))]
fn terminal_size() -> (u32, u32) {
    (80, 24)
}

#[cfg(unix)]
struct RawModeGuard {
    orig: Option<libc::termios>,
}

#[cfg(unix)]
impl RawModeGuard {
    fn enter() -> Self {
        unsafe {
            if libc::isatty(libc::STDIN_FILENO) != 1 {
                return Self { orig: None };
            }
            let mut orig: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut orig) != 0 {
                return Self { orig: None };
            }
            let mut raw = orig;
            libc::cfmakeraw(&mut raw);
            if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) != 0 {
                return Self { orig: None };
            }
            Self { orig: Some(orig) }
        }
    }
}

#[cfg(unix)]
impl Drop for RawModeGuard {
    fn drop(&mut self) {
        if let Some(orig) = self.orig {
            unsafe {
                let _ = libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &orig);
            }
        }
    }
}

#[cfg(not(unix))]
struct RawModeGuard;

#[cfg(not(unix))]
impl RawModeGuard {
    fn enter() -> Self {
        Self
    }
}
