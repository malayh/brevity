use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use tokio_stream::wrappers::ReceiverStream;
use tokio_stream::StreamExt;
use tonic::metadata::MetadataValue;
use tonic::{Code, Request};

use brevity_core::machine_config::MachinePolicy;
use brevity_proto::machine::machine_service_client::MachineServiceClient;
use brevity_proto::machine::{
    machine_frame, server_frame, stream_open, unary_request, unary_response, CapabilitiesUpdate,
    FsRootInfo, GracefulShutdown, Heartbeat, Hello, MachineFrame, RpcError, ServiceInfo,
    StreamClose, UnaryResponse,
};

use crate::grpc::build_grpc_endpoint;
use crate::machine::browser::BrowserManager;
use crate::machine::browser_bridge::{BrowserBridge, BrowserSnapshot};
use crate::machine::clipboard::{handle_clipboard_get, handle_clipboard_set};
use crate::machine::exec::{
    handle_exec_run, handle_exec_stream, handle_pty_stream, DaemonStreamInput, ExecRuntime,
};
use crate::machine::fs_jail::MachineFsDispatcher;
use crate::machine::net::handle_tunnel_stream;
use crate::machine::rfb::handle_vnc_stream;
use crate::machine::screen::{
    handle_screen_info, handle_screen_input, handle_screen_shot, probe_screen_warnings,
};
use crate::machine::sysinfo::{collect_system_info_with_browsers, local_hostname};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineCredentials {
    pub machine_id: String,
    pub tenant_slug: String,
    pub slug: String,
    pub credential: String,
    pub api_url: String,
    pub grpc_url: String,
}

impl MachineCredentials {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read machine credentials {}", path.display()))?;
        toml::from_str(&raw)
            .with_context(|| format!("invalid machine credentials {}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let encoded = toml::to_string_pretty(self)?;
        fs::write(path, encoded)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }
}

pub fn default_config_path() -> Result<PathBuf> {
    if let Ok(env_path) = std::env::var("BREVITY_MACHINE_CONFIG") {
        if !env_path.trim().is_empty() {
            return Ok(PathBuf::from(env_path));
        }
    }
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    Ok(home.join(".brevity").join("machine.toml"))
}

pub fn pid_file_path(config_path: &Path) -> PathBuf {
    let dir = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    dir.join("machine.pid")
}

pub fn load_policy(config_path: &Path) -> Result<MachinePolicy> {
    let raw = fs::read_to_string(config_path)
        .with_context(|| format!("failed to read {}", config_path.display()))?;
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    let cfg_dir = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    MachinePolicy::parse_toml(&raw, &home, cfg_dir).map_err(|e| anyhow!(e))
}

pub fn test_config(config_path: &Path) -> Result<Value> {
    let policy = load_policy(config_path)?;
    let mut warnings = Vec::new();
    if policy.fs.enabled {
        for root in &policy.fs.roots {
            if !root.path.exists() {
                warnings.push(format!(
                    "fs root '{}' path does not exist: {}",
                    root.name,
                    root.path.display()
                ));
            }
        }
    }
    if !policy.ephemeral && !policy.credentials_file.exists() {
        warnings.push(format!(
            "credentials file not found yet ({}); run `brevity machine join --token ...`",
            policy.credentials_file.display()
        ));
    }
    warnings.extend(probe_screen_warnings(&policy));
    Ok(json!({
        "status": "ok",
        "config": config_path.display().to_string(),
        "machine": policy.name.as_str(),
        "api_url": policy.api_url,
        "grpc_url": policy.grpc_url,
        "apps": policy.apps,
        "tags": policy.tags,
        "ephemeral": policy.ephemeral,
        "offered_capabilities": policy.offered_capabilities(),
        "fs_roots": policy.advertised_fs_roots(),
        "services": policy.advertised_services(),
        "warnings": warnings,
    }))
}

pub async fn enroll(
    policy: &MachinePolicy,
    join_token: &str,
    save_to_disk: bool,
) -> Result<MachineCredentials> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()?;
    let url = format!("{}/v1/machines/enroll", policy.api_url);
    let body = json!({
        "slug": policy.name.as_str(),
        "ephemeral": policy.ephemeral,
        "ephemeral_grace_secs": policy.ephemeral_grace_secs,
        "hostname": local_hostname(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "agent_version": env!("CARGO_PKG_VERSION"),
        "tags": policy.tags.iter().map(|t| t.as_str()).collect::<Vec<_>>(),
        "app_scopes": policy.apps,
    });
    let resp = http
        .post(&url)
        .bearer_auth(join_token.trim())
        .json(&body)
        .send()
        .await
        .with_context(|| format!("enroll request failed: {url}"))?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(anyhow!("enroll failed ({status}): {text}"));
    }
    let val: Value = serde_json::from_str(&text)?;
    let creds = MachineCredentials {
        machine_id: val["machine_id"]
            .as_str()
            .ok_or_else(|| anyhow!("missing machine_id"))?
            .to_owned(),
        tenant_slug: val["tenant_slug"]
            .as_str()
            .ok_or_else(|| anyhow!("missing tenant_slug"))?
            .to_owned(),
        slug: val["slug"]
            .as_str()
            .ok_or_else(|| anyhow!("missing slug"))?
            .to_owned(),
        credential: val["credential"]
            .as_str()
            .ok_or_else(|| anyhow!("missing credential"))?
            .to_owned(),
        api_url: policy.api_url.clone(),
        grpc_url: policy.grpc_url.clone(),
    };
    if save_to_disk {
        creds.save(&policy.credentials_file)?;
    }
    Ok(creds)
}

#[cfg(unix)]
pub fn reload_daemon(config_path: &Path) -> Result<Value> {
    let summary = test_config(config_path)?;
    let pid_path = pid_file_path(config_path);
    let pid_raw = fs::read_to_string(&pid_path)
        .with_context(|| format!("daemon pid file not found at {}", pid_path.display()))?;
    let pid: i32 = pid_raw
        .trim()
        .parse()
        .with_context(|| format!("invalid pid in {}", pid_path.display()))?;
    let rc = unsafe { libc::kill(pid, libc::SIGHUP) };
    if rc != 0 {
        return Err(anyhow!(
            "failed to send SIGHUP to pid {pid}: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(json!({
        "reloaded": true,
        "pid": pid,
        "machine": summary["machine"],
        "offered_capabilities": summary["offered_capabilities"],
    }))
}

#[cfg(not(unix))]
pub fn reload_daemon(_config_path: &Path) -> Result<Value> {
    Err(anyhow!("SIGHUP reload is supported on Unix platforms only"))
}

struct PidGuard {
    path: PathBuf,
}

impl PidGuard {
    fn create(path: PathBuf) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(&path, format!("{}\n", std::process::id()))?;
        Ok(Self { path })
    }
}

impl Drop for PidGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub async fn run_daemon(
    config_path: PathBuf,
    join_token: Option<String>,
    mut ready_tx: Option<oneshot::Sender<String>>,
) -> Result<()> {
    let initial_policy = load_policy(&config_path)?;
    let creds = if !initial_policy.ephemeral && initial_policy.credentials_file.exists() {
        MachineCredentials::load(&initial_policy.credentials_file)?
    } else if let Some(tok) = join_token.filter(|s| !s.trim().is_empty()) {
        enroll(&initial_policy, &tok, !initial_policy.ephemeral).await?
    } else {
        return Err(anyhow!(
            "machine not enrolled: run `brevity machine join --token brv_join_...` or set BREVITY_JOIN_TOKEN"
        ));
    };

    let _pid_guard = PidGuard::create(pid_file_path(&config_path))?;
    let policy_lock = Arc::new(RwLock::new(initial_policy));
    let browser_bridge = BrowserBridge::new();
    browser_bridge.set_machine_slug(creds.slug.clone());
    #[cfg(unix)]
    let bridge_listener = browser_bridge.clone().start_listener()?;
    let mut backoff_secs: u64 = 1;

    #[cfg(unix)]
    let mut sighup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;
    #[cfg(unix)]
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;

    let exit_res = loop {
        let grpc_url = {
            let p = policy_lock.read().unwrap();
            p.grpc_url.clone()
        };
        let connect_res = connect_once(
            &grpc_url,
            &creds,
            &config_path,
            &policy_lock,
            &browser_bridge,
            &mut ready_tx,
            #[cfg(unix)]
            &mut sighup,
            #[cfg(unix)]
            &mut sigterm,
        )
        .await;

        match connect_res {
            Ok(SessionExit::Shutdown) => break Ok(()),
            Ok(SessionExit::Revoked(reason)) => {
                break Err(anyhow!("machine revoked: {reason}"));
            }
            Ok(SessionExit::Disconnected { saw_welcome }) => {
                if saw_welcome {
                    backoff_secs = 1;
                }
            }
            Err(err) => {
                if let Some(status) = err.downcast_ref::<tonic::Status>() {
                    if status.code() == Code::Unauthenticated {
                        break Err(anyhow!(
                            "machine authentication rejected: {}",
                            status.message()
                        ));
                    }
                }
                eprintln!("brevity machine reconnect error: {err}");
            }
        }

        let jitter_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| (d.subsec_millis() % 500) as u64)
            .unwrap_or(100);
        let sleep_dur = Duration::from_secs(backoff_secs) + Duration::from_millis(jitter_ms);
        backoff_secs = (backoff_secs * 2).min(30);

        #[cfg(unix)]
        {
            tokio::select! {
                _ = tokio::time::sleep(sleep_dur) => {}
                _ = tokio::signal::ctrl_c() => break Ok(()),
                _ = sigterm.recv() => break Ok(()),
                _ = sighup.recv() => {
                    try_reload_policy(&config_path, &policy_lock, &browser_bridge.snapshots());
                }
            }
        }
        #[cfg(not(unix))]
        {
            tokio::select! {
                _ = tokio::time::sleep(sleep_dur) => {}
                _ = tokio::signal::ctrl_c() => break Ok(()),
            }
        }
    };

    #[cfg(unix)]
    bridge_listener.abort();
    browser_bridge.shutdown();
    exit_res
}

enum SessionExit {
    Shutdown,
    Revoked(String),
    Disconnected { saw_welcome: bool },
}

async fn connect_once(
    grpc_url: &str,
    creds: &MachineCredentials,
    config_path: &Path,
    policy_lock: &Arc<RwLock<MachinePolicy>>,
    browser_bridge: &BrowserBridge,
    ready_tx: &mut Option<oneshot::Sender<String>>,
    #[cfg(unix)] sighup: &mut tokio::signal::unix::Signal,
    #[cfg(unix)] sigterm: &mut tokio::signal::unix::Signal,
) -> Result<SessionExit> {
    let endpoint = build_grpc_endpoint(grpc_url)?;
    let channel = endpoint.connect().await?;
    let mut client = MachineServiceClient::new(channel).max_decoding_message_size(16 * 1024 * 1024);

    let (tx, rx) = mpsc::channel::<MachineFrame>(128);
    let hello = build_hello(&policy_lock.read().unwrap(), &browser_bridge.snapshots());
    tx.send(MachineFrame {
        body: Some(machine_frame::Body::Hello(hello)),
    })
    .await?;

    let mut req = Request::new(ReceiverStream::new(rx));
    let auth_val = MetadataValue::try_from(format!("Bearer {}", creds.credential))?;
    req.metadata_mut().insert("authorization", auth_val);

    let mut inbound = client.session(req).await?.into_inner();
    let mut saw_welcome = false;
    let exec_runtime = ExecRuntime::new();
    let fs_dispatcher = MachineFsDispatcher::new();
    let browser_mgr = BrowserManager::new();
    let mut bridge_changes = browser_bridge.subscribe_changes();
    let active_streams: Arc<Mutex<HashMap<u64, mpsc::Sender<DaemonStreamInput>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let active_cancels: Arc<Mutex<HashMap<u64, oneshot::Sender<()>>>> =
        Arc::new(Mutex::new(HashMap::new()));

    let result = loop {
        #[cfg(unix)]
        let event = tokio::select! {
            msg = inbound.next() => LoopEvent::Inbound(Box::new(msg)),
            Ok(()) = bridge_changes.changed() => LoopEvent::BridgeChanged,
            _ = sighup.recv() => LoopEvent::Reload,
            _ = sigterm.recv() => LoopEvent::Shutdown,
            _ = tokio::signal::ctrl_c() => LoopEvent::Shutdown,
        };
        #[cfg(not(unix))]
        let event = tokio::select! {
            msg = inbound.next() => LoopEvent::Inbound(Box::new(msg)),
            Ok(()) = bridge_changes.changed() => LoopEvent::BridgeChanged,
            _ = tokio::signal::ctrl_c() => LoopEvent::Shutdown,
        };

        match event {
            LoopEvent::Shutdown => {
                let remove_if_ephemeral = policy_lock.read().unwrap().ephemeral;
                let _ = tx
                    .send(MachineFrame {
                        body: Some(machine_frame::Body::GracefulShutdown(GracefulShutdown {
                            remove_if_ephemeral,
                        })),
                    })
                    .await;
                tokio::time::sleep(Duration::from_millis(150)).await;
                break Ok(SessionExit::Shutdown);
            }
            LoopEvent::BridgeChanged => {
                let update = build_capabilities_update(
                    &policy_lock.read().unwrap(),
                    &browser_bridge.snapshots(),
                );
                let _ = tx
                    .send(MachineFrame {
                        body: Some(machine_frame::Body::CapabilitiesUpdate(update)),
                    })
                    .await;
            }
            LoopEvent::Reload => {
                if let Some(update) =
                    try_reload_policy(config_path, policy_lock, &browser_bridge.snapshots())
                {
                    let _ = tx
                        .send(MachineFrame {
                            body: Some(machine_frame::Body::CapabilitiesUpdate(update)),
                        })
                        .await;
                }
            }
            LoopEvent::Inbound(boxed) => match *boxed {
                None => {
                    break Ok(SessionExit::Disconnected { saw_welcome });
                }
                Some(Err(status)) => {
                    if status.code() == Code::Unauthenticated {
                        break Err(status.into());
                    }
                    break Ok(SessionExit::Disconnected { saw_welcome });
                }
                Some(Ok(frame)) => {
                    let Some(body) = frame.body else {
                        continue;
                    };
                    match body {
                        server_frame::Body::Welcome(w) => {
                            saw_welcome = true;
                            browser_bridge.set_machine_slug(w.slug.clone());
                            eprintln!(
                                "brevity machine connected: slug={} id={}",
                                w.slug, w.machine_id
                            );
                            if let Some(tx_ready) = ready_tx.take() {
                                let _ = tx_ready.send(w.slug);
                            }
                        }
                        server_frame::Body::Ping(_) => {
                            let sys_json =
                                collect_system_info_with_browsers(&browser_bridge.snapshots())
                                    .to_string();
                            if tx
                                .send(MachineFrame {
                                    body: Some(machine_frame::Body::Heartbeat(Heartbeat {
                                        system_info_json: sys_json,
                                    })),
                                })
                                .await
                                .is_err()
                            {
                                break Ok(SessionExit::Disconnected { saw_welcome });
                            }
                        }
                        server_frame::Body::Revoked(rev) => {
                            break Ok(SessionExit::Revoked(rev.reason));
                        }
                        server_frame::Body::UnaryRequest(req) => {
                            let stream_id = req.stream_id;
                            let policy_snapshot = policy_lock.read().unwrap().clone();
                            let tx_reply = tx.clone();
                            let runtime = exec_runtime.clone();
                            let fs_disp = fs_dispatcher.clone();
                            let browser = browser_mgr.clone();
                            let bridge_clone = browser_bridge.clone();
                            let cancels = active_cancels.clone();
                            let (cancel_tx, cancel_rx) = oneshot::channel();
                            cancels.lock().unwrap().insert(stream_id, cancel_tx);

                            tokio::spawn(async move {
                                let actor = req.actor;
                                let resp = match req.payload {
                                    Some(unary_request::Payload::ExecRun(exec_req)) => {
                                        handle_exec_run(
                                            runtime,
                                            policy_snapshot,
                                            stream_id,
                                            exec_req,
                                            cancel_rx,
                                        )
                                        .await
                                    }
                                    Some(unary_request::Payload::BrowserEnsure(br_req)) => {
                                        browser
                                            .handle_ensure(
                                                &policy_snapshot,
                                                &bridge_clone,
                                                stream_id,
                                                br_req,
                                            )
                                            .await
                                    }
                                    Some(unary_request::Payload::BrowserAction(act_req)) => {
                                        browser
                                            .handle_action(
                                                &policy_snapshot,
                                                &bridge_clone,
                                                stream_id,
                                                act_req,
                                            )
                                            .await
                                    }
                                    Some(unary_request::Payload::ScreenInfo(_)) => {
                                        handle_screen_info(&policy_snapshot, stream_id).await
                                    }
                                    Some(unary_request::Payload::ScreenShot(shot_req)) => {
                                        handle_screen_shot(&policy_snapshot, stream_id, shot_req)
                                            .await
                                    }
                                    Some(unary_request::Payload::ScreenInput(in_req)) => {
                                        handle_screen_input(&policy_snapshot, stream_id, in_req)
                                            .await
                                    }
                                    Some(unary_request::Payload::ClipboardGet(_)) => {
                                        tokio::task::spawn_blocking(move || {
                                            handle_clipboard_get(&policy_snapshot, stream_id)
                                        })
                                        .await
                                        .unwrap_or_else(
                                            |e| UnaryResponse {
                                                stream_id,
                                                result: Some(unary_response::Result::Error(
                                                    RpcError {
                                                        status_code: 500,
                                                        code: "clipboard_panic".to_owned(),
                                                        errno: 0,
                                                        message: format!(
                                                            "clipboard task failed: {e}"
                                                        ),
                                                    },
                                                )),
                                            },
                                        )
                                    }
                                    Some(unary_request::Payload::ClipboardSet(cb_req)) => {
                                        tokio::task::spawn_blocking(move || {
                                            handle_clipboard_set(
                                                &policy_snapshot,
                                                stream_id,
                                                cb_req,
                                            )
                                        })
                                        .await
                                        .unwrap_or_else(
                                            |e| UnaryResponse {
                                                stream_id,
                                                result: Some(unary_response::Result::Error(
                                                    RpcError {
                                                        status_code: 500,
                                                        code: "clipboard_panic".to_owned(),
                                                        errno: 0,
                                                        message: format!(
                                                            "clipboard task failed: {e}"
                                                        ),
                                                    },
                                                )),
                                            },
                                        )
                                    }
                                    Some(unary_request::Payload::FsOp(fs_req)) => {
                                        tokio::task::spawn_blocking(move || {
                                            fs_disp.handle(
                                                &policy_snapshot,
                                                actor.as_ref(),
                                                stream_id,
                                                fs_req,
                                            )
                                        })
                                        .await
                                        .unwrap_or_else(
                                            |e| UnaryResponse {
                                                stream_id,
                                                result: Some(unary_response::Result::Error(
                                                    RpcError {
                                                        status_code: 500,
                                                        code: "fs_panic".to_owned(),
                                                        errno: libc::EIO,
                                                        message: format!("fs task failed: {e}"),
                                                    },
                                                )),
                                            },
                                        )
                                    }
                                    _ => UnaryResponse {
                                        stream_id,
                                        result: Some(unary_response::Result::Error(RpcError {
                                            status_code: 501,
                                            code: "not_implemented".to_owned(),
                                            errno: 0,
                                            message: "operation not enabled in this daemon build"
                                                .to_owned(),
                                        })),
                                    },
                                };
                                cancels.lock().unwrap().remove(&stream_id);
                                let _ = tx_reply
                                    .send(MachineFrame {
                                        body: Some(machine_frame::Body::UnaryResponse(resp)),
                                    })
                                    .await;
                            });
                        }
                        server_frame::Body::StreamOpen(open) => {
                            let stream_id = open.stream_id;
                            let policy_snapshot = policy_lock.read().unwrap().clone();
                            let tx_out = tx.clone();
                            let runtime = exec_runtime.clone();
                            let bridge_clone = browser_bridge.clone();
                            let streams_map = active_streams.clone();
                            let (in_tx, in_rx) = mpsc::channel::<DaemonStreamInput>(64);
                            streams_map.lock().unwrap().insert(stream_id, in_tx);

                            tokio::spawn(async move {
                                match open.target {
                                    Some(stream_open::Target::ExecStream(es)) => {
                                        handle_exec_stream(
                                            runtime,
                                            policy_snapshot,
                                            stream_id,
                                            es,
                                            in_rx,
                                            tx_out,
                                        )
                                        .await;
                                    }
                                    Some(stream_open::Target::Pty(pty)) => {
                                        handle_pty_stream(
                                            runtime,
                                            policy_snapshot,
                                            stream_id,
                                            pty,
                                            in_rx,
                                            tx_out,
                                        )
                                        .await;
                                    }
                                    Some(stream_open::Target::Tunnel(tun)) => {
                                        handle_tunnel_stream(
                                            policy_snapshot,
                                            bridge_clone,
                                            stream_id,
                                            open.initial_window_bytes,
                                            tun,
                                            in_rx,
                                            tx_out,
                                        )
                                        .await;
                                    }
                                    Some(stream_open::Target::Vnc(vnc)) => {
                                        handle_vnc_stream(
                                            policy_snapshot,
                                            stream_id,
                                            open.initial_window_bytes,
                                            vnc,
                                            in_rx,
                                            tx_out,
                                        )
                                        .await;
                                    }
                                    _ => {
                                        let _ = tx_out
                                            .send(MachineFrame {
                                                body: Some(machine_frame::Body::StreamClose(
                                                    StreamClose {
                                                        stream_id,
                                                        error: Some(RpcError {
                                                            status_code: 501,
                                                            code: "not_implemented".to_owned(),
                                                            errno: 0,
                                                            message:
                                                                "stream target not enabled in this daemon build"
                                                                    .to_owned(),
                                                        }),
                                                    },
                                                )),
                                            })
                                            .await;
                                    }
                                }
                                streams_map.lock().unwrap().remove(&stream_id);
                            });
                        }
                        server_frame::Body::StreamData(d) => {
                            let target = active_streams.lock().unwrap().get(&d.stream_id).cloned();
                            if let Some(in_tx) = target {
                                if d.credit_grant > 0 {
                                    let _ =
                                        in_tx.send(DaemonStreamInput::Credit(d.credit_grant)).await;
                                }
                                if !d.data.is_empty() {
                                    let _ = in_tx.send(DaemonStreamInput::Data(d.data)).await;
                                }
                            }
                        }
                        server_frame::Body::StreamResize(r) => {
                            let target = active_streams.lock().unwrap().get(&r.stream_id).cloned();
                            if let Some(in_tx) = target {
                                let _ = in_tx.try_send(DaemonStreamInput::Resize {
                                    cols: r.cols,
                                    rows: r.rows,
                                });
                            }
                        }
                        server_frame::Body::StreamSignal(s) => {
                            let target = active_streams.lock().unwrap().get(&s.stream_id).cloned();
                            if let Some(in_tx) = target {
                                let _ = in_tx.try_send(DaemonStreamInput::Signal(s.signal));
                            }
                        }
                        server_frame::Body::StreamClose(c) => {
                            if let Some(cancel_tx) =
                                active_cancels.lock().unwrap().remove(&c.stream_id)
                            {
                                let _ = cancel_tx.send(());
                            }
                            if let Some(in_tx) = active_streams.lock().unwrap().remove(&c.stream_id)
                            {
                                let _ = in_tx.try_send(DaemonStreamInput::Close);
                            }
                        }
                    }
                }
            },
        }
    };

    for (_, cancel_tx) in active_cancels.lock().unwrap().drain() {
        let _ = cancel_tx.send(());
    }
    for (_, in_tx) in active_streams.lock().unwrap().drain() {
        let _ = in_tx.try_send(DaemonStreamInput::Close);
    }
    fs_dispatcher.clear_all();
    browser_mgr.shutdown();
    result
}

enum LoopEvent {
    Inbound(Box<Option<std::result::Result<brevity_proto::machine::ServerFrame, tonic::Status>>>),
    BridgeChanged,
    Reload,
    Shutdown,
}

fn try_reload_policy(
    config_path: &Path,
    policy_lock: &Arc<RwLock<MachinePolicy>>,
    browsers: &[BrowserSnapshot],
) -> Option<CapabilitiesUpdate> {
    match load_policy(config_path) {
        Ok(updated) => {
            let msg = build_capabilities_update(&updated, browsers);
            *policy_lock.write().unwrap() = updated;
            eprintln!("brevity machine reloaded {}", config_path.display());
            Some(msg)
        }
        Err(err) => {
            eprintln!("brevity machine reload rejected (keeping previous policy): {err}");
            None
        }
    }
}

fn build_hello(policy: &MachinePolicy, browsers: &[BrowserSnapshot]) -> Hello {
    Hello {
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        hostname: local_hostname(),
        agent_version: env!("CARGO_PKG_VERSION").to_owned(),
        tags: policy.tags.iter().map(|t| t.as_str().to_owned()).collect(),
        apps_json: serde_json::to_string(&policy.apps).unwrap_or_else(|_| "{}".to_owned()),
        offered_capabilities: policy.offered_capabilities(),
        fs_roots: policy
            .advertised_fs_roots()
            .into_iter()
            .map(|r| FsRootInfo {
                name: r.name,
                read_only: r.read_only,
            })
            .collect(),
        services: policy
            .advertised_services()
            .into_iter()
            .map(|s| ServiceInfo {
                name: s.name,
                protocol: s.protocol,
                builtin: s.builtin,
            })
            .collect(),
        system_info_json: collect_system_info_with_browsers(browsers).to_string(),
    }
}

fn build_capabilities_update(
    policy: &MachinePolicy,
    browsers: &[BrowserSnapshot],
) -> CapabilitiesUpdate {
    CapabilitiesUpdate {
        tags: policy.tags.iter().map(|t| t.as_str().to_owned()).collect(),
        apps_json: serde_json::to_string(&policy.apps).unwrap_or_else(|_| "{}".to_owned()),
        offered_capabilities: policy.offered_capabilities(),
        fs_roots: policy
            .advertised_fs_roots()
            .into_iter()
            .map(|r| FsRootInfo {
                name: r.name,
                read_only: r.read_only,
            })
            .collect(),
        services: policy
            .advertised_services()
            .into_iter()
            .map(|s| ServiceInfo {
                name: s.name,
                protocol: s.protocol,
                builtin: s.builtin,
            })
            .collect(),
        system_info_json: collect_system_info_with_browsers(browsers).to_string(),
    }
}
