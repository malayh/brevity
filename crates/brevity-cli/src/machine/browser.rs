use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::process::{Child, Command};

use brevity_core::machine_config::{BrowserMode, MachinePolicy};
use brevity_proto::machine::{
    unary_response, BrowserEnsureRequest, BrowserEnsureResponse, RpcError, UnaryResponse,
};

#[derive(Clone, Default)]
pub struct BrowserManager {
    child: Arc<Mutex<Option<Child>>>,
}

impl BrowserManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn shutdown(&self) {
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.start_kill();
        }
    }

    pub async fn handle_ensure(
        &self,
        policy: &MachinePolicy,
        stream_id: u64,
        req: BrowserEnsureRequest,
    ) -> UnaryResponse {
        match self.ensure_inner(policy, req).await {
            Ok(reply) => UnaryResponse {
                stream_id,
                result: Some(unary_response::Result::BrowserReply(reply)),
            },
            Err(err) => UnaryResponse {
                stream_id,
                result: Some(unary_response::Result::Error(err)),
            },
        }
    }

    async fn ensure_inner(
        &self,
        policy: &MachinePolicy,
        req: BrowserEnsureRequest,
    ) -> Result<BrowserEnsureResponse, RpcError> {
        if !policy.browser.enabled {
            return Err(rpc_err(
                403,
                "browser_disabled",
                "browser CDP is disabled in machine.toml".to_owned(),
            ));
        }

        let port = policy.browser.cdp_port;
        if policy.browser.mode != BrowserMode::Launch {
            if let Some(name) = probe_cdp(port).await {
                return Ok(BrowserEnsureResponse {
                    service: "cdp".to_owned(),
                    remote_port: port as u32,
                    browser: name,
                    cdp_ready: true,
                });
            }
            if policy.browser.mode == BrowserMode::Attach {
                return Err(rpc_err(
                    503,
                    "browser_not_running",
                    format!("no CDP browser listening on 127.0.0.1:{port}"),
                ));
            }
        } else if let Some(name) = probe_cdp(port).await {
            return Ok(BrowserEnsureResponse {
                service: "cdp".to_owned(),
                remote_port: port as u32,
                browser: name,
                cdp_ready: true,
            });
        }

        let bin = resolve_browser_binary(&policy.browser.binary).ok_or_else(|| {
            rpc_err(
                503,
                "browser_not_found",
                "no Chromium, Chrome, or Brave binary found".to_owned(),
            )
        })?;
        let _ = std::fs::create_dir_all(&policy.browser.profile_dir);
        let headless = req.headless_override.unwrap_or(policy.browser.headless);

        let mut cmd = Command::new(&bin);
        cmd.arg(format!("--remote-debugging-port={port}"))
            .arg("--remote-debugging-address=127.0.0.1")
            .arg(format!(
                "--user-data-dir={}",
                policy.browser.profile_dir.display()
            ))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if headless {
            cmd.arg("--headless=new");
        }
        let spawned = cmd.spawn().map_err(|e| {
            rpc_err(
                500,
                "browser_start_failed",
                format!("failed to start browser '{}': {e}", bin.display()),
            )
        })?;
        {
            let mut guard = self.child.lock().unwrap();
            if let Some(mut prev) = guard.replace(spawned) {
                let _ = prev.start_kill();
            }
        }

        for _ in 0..25 {
            if let Some(name) = probe_cdp(port).await {
                return Ok(BrowserEnsureResponse {
                    service: "cdp".to_owned(),
                    remote_port: port as u32,
                    browser: name,
                    cdp_ready: true,
                });
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }

        Err(rpc_err(
            504,
            "browser_timeout",
            format!("started browser did not expose CDP on 127.0.0.1:{port}"),
        ))
    }
}

pub async fn probe_cdp(port: u16) -> Option<String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(600))
        .build()
        .ok()?;
    let resp = client
        .get(format!("http://127.0.0.1:{port}/json/version"))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: Value = resp.json().await.ok()?;
    Some(val["Browser"].as_str().unwrap_or("chromium-cdp").to_owned())
}

pub fn resolve_browser_binary(configured: &str) -> Option<PathBuf> {
    let trimmed = configured.trim();
    if !trimmed.is_empty() && trimmed != "auto" {
        return Some(PathBuf::from(trimmed));
    }
    #[cfg(target_os = "macos")]
    let candidates: &[&str] = &[
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
    ];
    #[cfg(not(target_os = "macos"))]
    let candidates: &[&str] = &[
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "brave-browser",
        "brave",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.is_absolute() {
            if p.exists() {
                return Some(p);
            }
        } else if let Ok(path_env) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_env) {
                let full = dir.join(c);
                if full.is_file() {
                    return Some(full);
                }
            }
        }
    }
    None
}

fn rpc_err(status_code: u32, code: &str, message: String) -> RpcError {
    RpcError {
        status_code,
        code: code.to_owned(),
        errno: 0,
        message,
    }
}
