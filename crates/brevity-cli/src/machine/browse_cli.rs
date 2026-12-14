use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use reqwest::Client;
use serde_json::{json, Value};

pub struct BrowseActionOpts<'a> {
    pub base_url: &'a str,
    pub token: &'a str,
    pub machine: &'a str,
    pub tenant: Option<&'a str>,
    pub wait: u64,
    pub browser: Option<&'a str>,
    pub action: &'a str,
    pub params: Value,
    pub timeout_secs: u32,
}

pub async fn run_browse_action(opts: BrowseActionOpts<'_>) -> Result<Value> {
    let base = opts.base_url.trim_end_matches('/');
    let mut qs = Vec::new();
    if let Some(t) = opts.tenant {
        let enc = utf8_percent_encode(t, NON_ALPHANUMERIC).to_string();
        qs.push(format!("tenant={enc}"));
    }
    if opts.wait > 0 {
        qs.push(format!("wait={}", opts.wait));
    }
    let url = if qs.is_empty() {
        format!("{base}/v1/machines/{}/browser/action", opts.machine)
    } else {
        format!(
            "{base}/v1/machines/{}/browser/action?{}",
            opts.machine,
            qs.join("&")
        )
    };

    let mut body = json!({
        "action": opts.action,
        "params": opts.params,
        "timeout_secs": opts.timeout_secs,
    });
    if let Some(b) = opts.browser {
        if !b.trim().is_empty() {
            body["browser"] = Value::String(b.trim().to_owned());
        }
    }

    let client = Client::builder()
        .timeout(Duration::from_secs(u64::from(opts.timeout_secs) + 15))
        .build()?;
    let resp = client
        .post(url)
        .bearer_auth(opts.token)
        .json(&body)
        .send()
        .await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(anyhow!("server returned {status}: {text}"));
    }
    let parsed: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
    Ok(parsed)
}

pub fn save_browse_screenshot(resp: &Value, output: PathBuf) -> Result<Value> {
    let result = resp.get("result").unwrap_or(resp);
    let b64 = result
        .get("data_base64")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("screenshot response missing data_base64"))?;
    let bytes = B64.decode(b64.as_bytes())?;
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(&output, &bytes)?;
    Ok(json!({
        "browser_id": resp.get("browser_id").cloned().unwrap_or(Value::Null),
        "tab_id": result.get("tab_id").cloned().unwrap_or(Value::Null),
        "format": result.get("format").cloned().unwrap_or(Value::String("png".to_owned())),
        "width": result.get("width").cloned().unwrap_or(json!(0)),
        "height": result.get("height").cloned().unwrap_or(json!(0)),
        "path": output.display().to_string(),
        "bytes": bytes.len(),
    }))
}
