use std::io::{Read, Write};
use std::path::PathBuf;

use anyhow::{anyhow, Result};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use reqwest::Client;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::machine::client_exec::to_ws_url;
use crate::machine::client_tunnel::bridge_stream_to_ws;

pub struct VncProxyHandle {
    pub local_addr: String,
    pub task: JoinHandle<()>,
}

pub async fn start_vnc_proxy(
    base_url: &str,
    token: &str,
    machine: &str,
    tenant: Option<&str>,
    wait: u64,
    view_only: bool,
    local_spec: &str,
) -> Result<VncProxyHandle> {
    let ws_base = to_ws_url(base_url)?;
    let mut qs = Vec::new();
    if let Some(t) = tenant {
        qs.push(format!("tenant={}", encode_q(t)));
    }
    if wait > 0 {
        qs.push(format!("wait={wait}"));
    }
    if view_only {
        qs.push("view_only=true".to_owned());
    }
    let ws_url = if qs.is_empty() {
        format!("{ws_base}/v1/machines/{machine}/screen/vnc")
    } else {
        format!(
            "{ws_base}/v1/machines/{machine}/screen/vnc?{}",
            qs.join("&")
        )
    };

    let bind_addr = normalize_tcp_bind(local_spec)?;
    let listener = TcpListener::bind(&bind_addr).await?;
    let bound = listener.local_addr()?;
    let tok = token.to_owned();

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

    Ok(VncProxyHandle {
        local_addr: bound.to_string(),
        task,
    })
}

pub async fn run_screen_info(
    base_url: &str,
    token: &str,
    machine: &str,
    tenant: Option<&str>,
    wait: u64,
) -> Result<Value> {
    let url = build_url(
        base_url,
        &format!("/v1/machines/{machine}/screen/info"),
        tenant,
        wait,
        &[],
    );
    let resp = Client::new().get(url).bearer_auth(token).send().await?;
    parse_json_response(resp).await
}

pub struct ScreenShotCliOpts<'a> {
    pub base_url: &'a str,
    pub token: &'a str,
    pub machine: &'a str,
    pub tenant: Option<&'a str>,
    pub wait: u64,
    pub format: &'a str,
    pub quality: u32,
    pub max_width: u32,
    pub output: Option<PathBuf>,
}

pub async fn run_screen_shot(opts: ScreenShotCliOpts<'_>) -> Result<Option<Value>> {
    let mut extra = vec![
        ("format".to_owned(), opts.format.to_owned()),
        ("quality".to_owned(), opts.quality.to_string()),
    ];
    if opts.max_width > 0 {
        extra.push(("max_width".to_owned(), opts.max_width.to_string()));
    }
    let url = build_url(
        opts.base_url,
        &format!("/v1/machines/{}/screen/screenshot", opts.machine),
        opts.tenant,
        opts.wait,
        &extra,
    );
    let resp = Client::new()
        .get(url)
        .bearer_auth(opts.token)
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(anyhow!("screenshot failed ({status}): {text}"));
    }
    let headers = resp.headers().clone();
    let bytes = resp.bytes().await?;
    if let Some(out_path) = opts.output {
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(&out_path, &bytes)?;
        let header_str = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned)
        };
        let header_u32 = |name: &str| header_str(name).and_then(|s| s.parse::<u32>().ok());
        Ok(Some(json!({
            "output": out_path.display().to_string(),
            "bytes": bytes.len(),
            "content_type": header_str("content-type"),
            "screen_width": header_u32("x-screen-width"),
            "screen_height": header_u32("x-screen-height"),
            "image_width": header_u32("x-image-width"),
            "image_height": header_u32("x-image-height"),
        })))
    } else {
        std::io::stdout().write_all(&bytes)?;
        Ok(None)
    }
}

pub async fn run_screen_input(
    base_url: &str,
    token: &str,
    machine: &str,
    tenant: Option<&str>,
    wait: u64,
    body: Value,
) -> Result<Value> {
    let url = build_url(
        base_url,
        &format!("/v1/machines/{machine}/screen/input"),
        tenant,
        wait,
        &[],
    );
    let resp = Client::new()
        .post(url)
        .bearer_auth(token)
        .json(&body)
        .send()
        .await?;
    parse_json_response(resp).await
}

pub async fn run_clipboard_get(
    base_url: &str,
    token: &str,
    machine: &str,
    tenant: Option<&str>,
    wait: u64,
) -> Result<Value> {
    let url = build_url(
        base_url,
        &format!("/v1/machines/{machine}/clipboard"),
        tenant,
        wait,
        &[],
    );
    let resp = Client::new().get(url).bearer_auth(token).send().await?;
    parse_json_response(resp).await
}

pub async fn run_clipboard_set(
    base_url: &str,
    token: &str,
    machine: &str,
    tenant: Option<&str>,
    wait: u64,
    text: Option<String>,
) -> Result<Value> {
    let content = match text {
        Some(t) if t != "-" => t,
        _ => {
            let mut buf = String::new();
            std::io::stdin().read_to_string(&mut buf)?;
            buf
        }
    };
    let url = build_url(
        base_url,
        &format!("/v1/machines/{machine}/clipboard"),
        tenant,
        wait,
        &[],
    );
    let resp = Client::new()
        .put(url)
        .bearer_auth(token)
        .json(&json!({ "text": content }))
        .send()
        .await?;
    parse_json_response(resp).await
}

pub fn expand_key_args(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in args {
        for part in raw.split(['+', ',']) {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_owned());
            }
        }
    }
    out
}

fn build_url(
    base_url: &str,
    path: &str,
    tenant: Option<&str>,
    wait: u64,
    extra: &[(String, String)],
) -> String {
    let mut qs = Vec::new();
    if let Some(t) = tenant {
        qs.push(format!("tenant={}", encode_q(t)));
    }
    if wait > 0 {
        qs.push(format!("wait={wait}"));
    }
    for (k, v) in extra {
        qs.push(format!("{}={}", encode_q(k), encode_q(v)));
    }
    if qs.is_empty() {
        format!("{}{}", base_url.trim_end_matches('/'), path)
    } else {
        format!(
            "{}{}?{}",
            base_url.trim_end_matches('/'),
            path,
            qs.join("&")
        )
    }
}

async fn parse_json_response(resp: reqwest::Response) -> Result<Value> {
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(anyhow!("request failed ({status}): {text}"));
    }
    serde_json::from_str(&text).map_err(|e| anyhow!("invalid json response: {e}: {text}"))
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
