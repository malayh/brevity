use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::process::{Child, Command};

use brevity_core::machine_config::{BrowserMode, MachinePolicy};
use brevity_proto::machine::{
    unary_response, BrowserActionRequest, BrowserActionResponse, BrowserEnsureRequest,
    BrowserEnsureResponse, RpcError, UnaryResponse,
};

use crate::machine::browser_bridge::BrowserBridge;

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
        bridge: &BrowserBridge,
        stream_id: u64,
        req: BrowserEnsureRequest,
    ) -> UnaryResponse {
        match self.ensure_inner(policy, bridge, req).await {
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

    pub async fn handle_action(
        &self,
        policy: &MachinePolicy,
        bridge: &BrowserBridge,
        stream_id: u64,
        req: BrowserActionRequest,
    ) -> UnaryResponse {
        match self.action_inner(policy, bridge, req).await {
            Ok(reply) => UnaryResponse {
                stream_id,
                result: Some(unary_response::Result::BrowserReplyAction(reply)),
            },
            Err(err) => UnaryResponse {
                stream_id,
                result: Some(unary_response::Result::Error(err)),
            },
        }
    }

    async fn action_inner(
        &self,
        policy: &MachinePolicy,
        bridge: &BrowserBridge,
        req: BrowserActionRequest,
    ) -> Result<BrowserActionResponse, RpcError> {
        if !policy.browser.enabled {
            return Err(rpc_err(
                403,
                "browser_disabled",
                "browser access is disabled in machine.toml".to_owned(),
            ));
        }
        let action_clean = req.action.trim();
        let action_name = action_clean.strip_prefix("Brevity.").unwrap_or(action_clean);
        if action_name.is_empty() {
            return Err(rpc_err(
                400,
                "invalid_action",
                "browser action name must not be empty".to_owned(),
            ));
        }

        let selector = (!req.browser.trim().is_empty()).then_some(req.browser.as_str());
        let Some(snap) = bridge.resolve(selector, BrowserMode::Extension)? else {
            return Err(rpc_err(
                503,
                "browser_extension_not_connected",
                "no Brevity browser extension is connected".to_owned(),
            ));
        };

        let params: Value = if req.params_json.trim().is_empty() {
            serde_json::json!({})
        } else {
            serde_json::from_str(&req.params_json).map_err(|e| {
                rpc_err(
                    400,
                    "invalid_params",
                    format!("invalid browser action params JSON: {e}"),
                )
            })?
        };
        let timeout_secs = if req.timeout_secs == 0 {
            90
        } else {
            req.timeout_secs.clamp(5, 120)
        };
        let method = format!("Brevity.{action_name}");
        let res = bridge
            .call_rpc(
                &snap.id,
                "action",
                &method,
                params,
                None,
                Duration::from_secs(u64::from(timeout_secs)),
            )
            .await
            .map_err(|err| {
                if err.message.contains("paused") {
                    rpc_err(503, "browser_paused", err.message)
                } else if err.message.contains("disconnected") {
                    rpc_err(503, "browser_extension_not_connected", err.message)
                } else if err.message.contains("timed out") {
                    rpc_err(504, "browser_action_timeout", err.message)
                } else {
                    rpc_err(400, "browser_action_failed", err.message)
                }
            })?;

        Ok(BrowserActionResponse {
            result_json: res.to_string(),
            browser_id: snap.id,
        })
    }

    async fn ensure_inner(
        &self,
        policy: &MachinePolicy,
        bridge: &BrowserBridge,
        req: BrowserEnsureRequest,
    ) -> Result<BrowserEnsureResponse, RpcError> {
        if !policy.browser.enabled {
            return Err(rpc_err(
                403,
                "browser_disabled",
                "browser CDP is disabled in machine.toml".to_owned(),
            ));
        }

        let selector = (!req.browser.trim().is_empty()).then_some(req.browser.as_str());
        if let Some(snap) = bridge.resolve(selector, policy.browser.mode)? {
            return Ok(BrowserEnsureResponse {
                service: "cdp".to_owned(),
                remote_port: policy.browser.cdp_port as u32,
                browser: format!("{} (extension: {})", snap.browser, snap.label),
                cdp_ready: true,
                ws_path: format!("/devtools/browser/{}", snap.id),
                browser_id: snap.id,
                mode: "extension".to_owned(),
            });
        }

        let port = policy.browser.cdp_port;
        if policy.browser.mode != BrowserMode::Launch {
            if let Some(name) = probe_cdp(port).await {
                return Ok(BrowserEnsureResponse {
                    service: "cdp".to_owned(),
                    remote_port: port as u32,
                    browser: name,
                    cdp_ready: true,
                    ws_path: String::new(),
                    browser_id: String::new(),
                    mode: "cdp".to_owned(),
                });
            }
            if let Some((active_port, ws_path, label)) = discover_devtools_active_port(policy).await
            {
                return Ok(BrowserEnsureResponse {
                    service: "cdp".to_owned(),
                    remote_port: active_port as u32,
                    browser: label,
                    cdp_ready: true,
                    ws_path,
                    browser_id: String::new(),
                    mode: "cdp".to_owned(),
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
                ws_path: String::new(),
                browser_id: String::new(),
                mode: "cdp".to_owned(),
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
                    ws_path: String::new(),
                    browser_id: String::new(),
                    mode: "cdp".to_owned(),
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

pub async fn discover_devtools_active_port(
    policy: &MachinePolicy,
) -> Option<(u16, String, String)> {
    let mut candidates: Vec<(PathBuf, &str)> = Vec::new();
    if let Some(home) = dirs::home_dir() {
        #[cfg(target_os = "macos")]
        {
            let app_sup = home.join("Library").join("Application Support");
            candidates.push((app_sup.join("BraveSoftware/Brave-Browser"), "brave"));
            candidates.push((app_sup.join("Google/Chrome"), "chrome"));
            candidates.push((app_sup.join("Chromium"), "chromium"));
        }
        #[cfg(not(target_os = "macos"))]
        {
            let cfg = dirs::config_dir().unwrap_or_else(|| home.join(".config"));
            candidates.push((cfg.join("BraveSoftware/Brave-Browser"), "brave"));
            candidates.push((cfg.join("google-chrome"), "chrome"));
            candidates.push((cfg.join("chromium"), "chromium"));
        }
    }
    candidates.push((policy.browser.profile_dir.clone(), "chromium"));

    for (dir, label) in candidates {
        let file = dir.join("DevToolsActivePort");
        let Ok(raw) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Some((port, ws_path)) = parse_devtools_active_port(&raw) else {
            continue;
        };
        let addr = format!("127.0.0.1:{port}");
        if tokio::time::timeout(
            Duration::from_millis(300),
            tokio::net::TcpStream::connect(&addr),
        )
        .await
        .is_ok_and(|res| res.is_ok())
        {
            return Some((port, ws_path, format!("{label} (DevToolsActivePort)")));
        }
    }
    None
}

pub fn parse_devtools_active_port(raw: &str) -> Option<(u16, String)> {
    let mut lines = raw.lines().map(str::trim).filter(|l| !l.is_empty());
    let port: u16 = lines.next()?.parse().ok()?;
    let ws_path = lines.next()?.to_owned();
    if port == 0 || !ws_path.starts_with("/devtools/browser/") {
        return None;
    }
    Some((port, ws_path))
}

#[cfg(test)]
mod tests {
    use super::{parse_devtools_active_port, BrowserManager};
    use crate::machine::browser_bridge::{read_framed_json, write_framed_json, BrowserBridge, ChunkAssembler};
    use brevity_core::machine_config::MachinePolicy;
    use brevity_proto::machine::{unary_response, BrowserActionRequest};
    use serde_json::json;
    use std::path::Path;
    use tokio::net::UnixStream;

    #[test]
    fn parses_valid_devtools_active_port() {
        let parsed = parse_devtools_active_port("9222\n/devtools/browser/abc-123\n");
        assert_eq!(parsed, Some((9222, "/devtools/browser/abc-123".to_owned())));
        assert_eq!(
            parse_devtools_active_port("notaport\n/devtools/browser/x"),
            None
        );
        assert_eq!(parse_devtools_active_port("9222\n/bad/path"), None);
        assert_eq!(parse_devtools_active_port("0\n/devtools/browser/x"), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn browser_action_routes_to_extension_and_preserves_paused_error() {
        let policy = MachinePolicy::parse_toml(
            "version = 1\n[machine]\nname = \"dev-pc\"\npreset = \"full\"\n",
            Path::new("/tmp"),
            Path::new("/tmp/.brevity"),
        )
        .unwrap();
        let mgr = BrowserManager::new();
        let bridge = BrowserBridge::new();

        let no_ext = mgr
            .handle_action(
                &policy,
                &bridge,
                1,
                BrowserActionRequest {
                    browser: String::new(),
                    action: "listTabs".to_owned(),
                    params_json: "{}".to_owned(),
                    timeout_secs: 10,
                },
            )
            .await;
        match no_ext.result {
            Some(unary_response::Result::Error(err)) => {
                assert_eq!(err.status_code, 503);
                assert_eq!(err.code, "browser_extension_not_connected");
            }
            other => panic!("unexpected result: {other:?}"),
        }

        let dir = std::env::temp_dir().join(format!("brv-act-test-{}", rand::random::<u32>()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("bridge.sock");
        let listener = bridge.clone().start_listener_at(sock.clone()).unwrap();

        let stream = UnixStream::connect(&sock).await.unwrap();
        let (mut r, mut w) = stream.into_split();
        write_framed_json(
            &mut w,
            &json!({
                "t": "hello",
                "instance_id": "act12345",
                "label": "brave",
                "browser_name": "Brave 151",
                "chromium_product": "Chrome/151.0.0.0",
                "is_default": true,
                "paused": false,
                "humanize": true,
                "dedicated_window": true,
                "show_cursor": true
            }),
        )
        .await
        .unwrap();

        let mock_ext = tokio::spawn(async move {
            let mut asm = ChunkAssembler::default();
            while let Ok(Some(msg)) = read_framed_json(&mut r, &mut asm).await {
                if msg["t"].as_str() == Some("rpc_req") {
                    let req_id = msg["req_id"].as_str().unwrap().to_owned();
                    let method = msg["method"].as_str().unwrap().to_owned();
                    assert_eq!(method, "Brevity.readPage");
                    write_framed_json(
                        &mut w,
                        &json!({
                            "t": "rpc_res",
                            "req_id": req_id,
                            "result": { "tab_id": 7, "title": "Home / X" }
                        }),
                    )
                    .await
                    .unwrap();
                }
            }
        });

        for _ in 0..30 {
            if bridge.get("act12345").is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        let ok = mgr
            .handle_action(
                &policy,
                &bridge,
                2,
                BrowserActionRequest {
                    browser: "brave".to_owned(),
                    action: "readPage".to_owned(),
                    params_json: json!({ "mode": "full" }).to_string(),
                    timeout_secs: 15,
                },
            )
            .await;
        match ok.result {
            Some(unary_response::Result::BrowserReplyAction(rep)) => {
                assert_eq!(rep.browser_id, "act12345");
                let v: serde_json::Value = serde_json::from_str(&rep.result_json).unwrap();
                assert_eq!(v["title"], "Home / X");
            }
            other => panic!("unexpected result: {other:?}"),
        }

        mock_ext.abort();
        listener.abort();
        bridge.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
