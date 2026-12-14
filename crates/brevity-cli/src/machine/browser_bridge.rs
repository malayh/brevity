use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use anyhow::{anyhow, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use brevity_core::machine_config::BrowserMode;
use brevity_proto::machine::RpcError;

pub const CHUNK_THRESHOLD: usize = 768 * 1024;
pub const CHUNK_B64_SIZE: usize = 512 * 1024;
const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BrowserSnapshot {
    pub id: String,
    pub label: String,
    pub browser: String,
    pub chromium_product: String,
    pub user_agent: String,
    pub mode: String,
    pub is_default: bool,
    pub paused: bool,
    pub attached_tabs: usize,
    #[serde(default)]
    pub humanize: bool,
    #[serde(default)]
    pub dedicated_window: bool,
    #[serde(default)]
    pub show_cursor: bool,
}

#[derive(Debug, Clone)]
pub struct CdpEventMsg {
    pub client_id: Option<String>,
    pub method: String,
    pub params: Value,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CdpRpcError {
    pub code: i64,
    pub message: String,
}

#[derive(Default)]
pub struct ChunkAssembler {
    pending: HashMap<String, ChunkBuffer>,
}

struct ChunkBuffer {
    total: usize,
    parts: Vec<Option<String>>,
    received: usize,
}

impl ChunkAssembler {
    pub fn push(&mut self, msg: Value) -> Result<Option<Value>> {
        if msg.get("t").and_then(|v| v.as_str()) != Some("chunk") {
            return Ok(Some(msg));
        }
        let cid = msg
            .get("cid")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("chunk missing cid"))?
            .to_owned();
        let seq = msg
            .get("seq")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| anyhow!("chunk missing seq"))? as usize;
        let total = msg
            .get("total")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| anyhow!("chunk missing total"))? as usize;
        let data = msg
            .get("data")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("chunk missing data"))?
            .to_owned();
        if total == 0 || seq >= total || total > 256 {
            return Err(anyhow!("invalid chunk bounds seq={seq} total={total}"));
        }
        let buf = self.pending.entry(cid.clone()).or_insert_with(|| ChunkBuffer {
            total,
            parts: vec![None; total],
            received: 0,
        });
        if buf.total != total {
            self.pending.remove(&cid);
            return Err(anyhow!("mismatched chunk total"));
        }
        if buf.parts[seq].is_none() {
            buf.parts[seq] = Some(data);
            buf.received += 1;
        }
        if buf.received < buf.total {
            return Ok(None);
        }
        let done = self.pending.remove(&cid).unwrap();
        let mut combined = String::new();
        for part in done.parts {
            combined.push_str(part.as_deref().unwrap_or_default());
        }
        let bytes = B64.decode(combined.as_bytes())?;
        let full: Value = serde_json::from_slice(&bytes)?;
        Ok(Some(full))
    }
}

static CHUNK_COUNTER: AtomicU64 = AtomicU64::new(1);

pub async fn write_raw_frame<W: AsyncWrite + Unpin>(writer: &mut W, payload: &[u8]) -> Result<()> {
    let len: u32 = payload
        .len()
        .try_into()
        .map_err(|_| anyhow!("frame too large"))?;
    writer.write_all(&len.to_le_bytes()).await?;
    writer.write_all(payload).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn write_framed_json<W: AsyncWrite + Unpin>(writer: &mut W, val: &Value) -> Result<()> {
    let encoded = serde_json::to_vec(val)?;
    if encoded.len() <= CHUNK_THRESHOLD {
        return write_raw_frame(writer, &encoded).await;
    }
    let b64 = B64.encode(&encoded);
    let total = b64.len().div_ceil(CHUNK_B64_SIZE);
    let cid = format!("c{}", CHUNK_COUNTER.fetch_add(1, Ordering::Relaxed));
    for (seq, slice) in b64.as_bytes().chunks(CHUNK_B64_SIZE).enumerate() {
        let data = std::str::from_utf8(slice)?;
        let env = json!({
            "t": "chunk",
            "cid": cid,
            "seq": seq,
            "total": total,
            "data": data,
        });
        let chunk_bytes = serde_json::to_vec(&env)?;
        write_raw_frame(writer, &chunk_bytes).await?;
    }
    Ok(())
}

pub async fn read_raw_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Option<Vec<u8>>> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(anyhow!("invalid bridge frame length {len}"));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    Ok(Some(buf))
}

pub async fn read_framed_json<R: AsyncRead + Unpin>(
    reader: &mut R,
    assembler: &mut ChunkAssembler,
) -> Result<Option<Value>> {
    loop {
        let Some(raw) = read_raw_frame(reader).await? else {
            return Ok(None);
        };
        let parsed: Value = serde_json::from_slice(&raw)?;
        if let Some(full) = assembler.push(parsed)? {
            return Ok(Some(full));
        }
    }
}

pub fn runtime_socket_dir() -> Result<PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    let primary = home.join(".brevity").join("run");
    let chosen = if primary.to_string_lossy().len() <= 80 {
        primary
    } else {
        #[cfg(unix)]
        let uid = unsafe { libc::getuid() };
        #[cfg(not(unix))]
        let uid = 0u32;
        std::env::temp_dir().join(format!("brevity-{uid}"))
    };
    fs::create_dir_all(&chosen)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&chosen, fs::Permissions::from_mode(0o700))?;
    }
    Ok(chosen)
}

pub fn bridge_socket_path() -> Result<PathBuf> {
    Ok(runtime_socket_dir()?.join("bridge.sock"))
}

pub fn cdp_socket_path(browser_id: &str) -> Result<PathBuf> {
    let clean: String = browser_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(12)
        .collect();
    Ok(runtime_socket_dir()?.join(format!("cdp-{clean}.sock")))
}

struct ConnectedBrowser {
    conn_seq: u64,
    snapshot: BrowserSnapshot,
    requested_label: String,
    out_tx: mpsc::Sender<Value>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<std::result::Result<Value, CdpRpcError>>>>>,
    events_tx: broadcast::Sender<CdpEventMsg>,
    cdp_socket: Option<PathBuf>,
    relay_abort: Option<tokio::task::AbortHandle>,
}

struct BridgeInner {
    browsers: RwLock<HashMap<String, ConnectedBrowser>>,
    machine_slug: RwLock<String>,
    changes_tx: watch::Sender<u64>,
    shutdown_tx: watch::Sender<bool>,
    req_seq: AtomicU64,
    conn_seq: AtomicU64,
}

#[derive(Clone)]
pub struct BrowserBridge {
    inner: Arc<BridgeInner>,
}

impl Default for BrowserBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserBridge {
    pub fn new() -> Self {
        let (changes_tx, _) = watch::channel(0u64);
        let (shutdown_tx, _) = watch::channel(false);
        Self {
            inner: Arc::new(BridgeInner {
                browsers: RwLock::new(HashMap::new()),
                machine_slug: RwLock::new(String::new()),
                changes_tx,
                shutdown_tx,
                req_seq: AtomicU64::new(1),
                conn_seq: AtomicU64::new(1),
            }),
        }
    }

    pub fn set_machine_slug(&self, slug: String) {
        *self.inner.machine_slug.write().unwrap() = slug.clone();
        let senders: Vec<(mpsc::Sender<Value>, String)> = {
            let guard = self.inner.browsers.read().unwrap();
            guard
                .values()
                .map(|b| (b.out_tx.clone(), b.snapshot.label.clone()))
                .collect()
        };
        for (tx, label) in senders {
            let msg = json!({
                "t": "welcome",
                "machine_slug": slug,
                "assigned_label": label,
            });
            let _ = tx.try_send(msg);
        }
    }

    pub fn machine_slug(&self) -> String {
        self.inner.machine_slug.read().unwrap().clone()
    }

    pub fn subscribe_changes(&self) -> watch::Receiver<u64> {
        self.inner.changes_tx.subscribe()
    }

    fn bump_changes(&self) {
        let next = self.inner.changes_tx.borrow().wrapping_add(1);
        let _ = self.inner.changes_tx.send(next);
    }

    pub fn snapshots(&self) -> Vec<BrowserSnapshot> {
        let guard = self.inner.browsers.read().unwrap();
        let mut list: Vec<BrowserSnapshot> = guard.values().map(|b| b.snapshot.clone()).collect();
        list.sort_by(|a, b| a.label.cmp(&b.label).then(a.id.cmp(&b.id)));
        list
    }

    pub fn get(&self, browser_id: &str) -> Option<BrowserSnapshot> {
        self.inner
            .browsers
            .read()
            .unwrap()
            .get(browser_id)
            .map(|b| b.snapshot.clone())
    }

    pub fn set_cdp_relay(&self, browser_id: &str, sock_path: PathBuf, abort: tokio::task::AbortHandle) {
        if let Some(entry) = self.inner.browsers.write().unwrap().get_mut(browser_id) {
            if let Some(prev) = entry.relay_abort.replace(abort) {
                prev.abort();
            }
            if let Some(old_sock) = entry.cdp_socket.replace(sock_path) {
                let _ = fs::remove_file(old_sock);
            }
        } else {
            abort.abort();
            let _ = fs::remove_file(sock_path);
        }
    }

    pub fn cdp_socket_for(&self, browser_id: &str) -> Option<PathBuf> {
        self.inner
            .browsers
            .read()
            .unwrap()
            .get(browser_id)
            .and_then(|b| b.cdp_socket.clone())
    }

    pub fn resolve(
        &self,
        selector: Option<&str>,
        mode: BrowserMode,
    ) -> std::result::Result<Option<BrowserSnapshot>, RpcError> {
        let sel = selector.map(str::trim).filter(|s| !s.is_empty());
        let list = self.snapshots();

        if let Some(wanted) = sel {
            if let Some(found) = list
                .iter()
                .find(|b| b.id == wanted || b.label.eq_ignore_ascii_case(wanted))
            {
                if found.paused {
                    return Err(rpc_err(
                        503,
                        "browser_paused",
                        format!("browser '{}' is paused in the Brevity extension", found.label),
                    ));
                }
                return Ok(Some(found.clone()));
            }
            let avail = if list.is_empty() {
                "none connected".to_owned()
            } else {
                list.iter()
                    .map(|b| b.label.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return Err(rpc_err(
                404,
                "browser_not_found",
                format!("browser '{wanted}' is not connected (connected: {avail})"),
            ));
        }

        if mode == BrowserMode::Launch {
            return Ok(None);
        }

        if list.is_empty() {
            if mode == BrowserMode::Extension {
                return Err(rpc_err(
                    503,
                    "browser_extension_not_connected",
                    "no Brevity browser extension is connected (run `brevity machine browser-ext install` and load ~/.brevity/extension)".to_owned(),
                ));
            }
            return Ok(None);
        }

        if list.len() == 1 {
            let only = &list[0];
            if only.paused {
                return Err(rpc_err(
                    503,
                    "browser_paused",
                    format!("browser '{}' is paused in the Brevity extension", only.label),
                ));
            }
            return Ok(Some(only.clone()));
        }

        let active: Vec<&BrowserSnapshot> = list.iter().filter(|b| !b.paused).collect();
        if active.is_empty() {
            return Err(rpc_err(
                503,
                "browser_paused",
                "all connected Brevity browser extensions are paused".to_owned(),
            ));
        }

        let defaults: Vec<&BrowserSnapshot> = active.iter().copied().filter(|b| b.is_default).collect();
        if defaults.len() == 1 {
            return Ok(Some(defaults[0].clone()));
        }
        if active.len() == 1 {
            return Ok(Some(active[0].clone()));
        }

        let labels = active
            .iter()
            .map(|b| b.label.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        Err(rpc_err(
            409,
            "browser_ambiguous",
            format!("multiple browsers connected ({labels}); pass --browser <label> or set a default in the Brevity extension popup"),
        ))
    }

    pub async fn call_rpc(
        &self,
        browser_id: &str,
        client_id: &str,
        method: &str,
        params: Value,
        session_id: Option<String>,
        timeout: Duration,
    ) -> std::result::Result<Value, CdpRpcError> {
        let (tx, pending_map, paused) = {
            let guard = self.inner.browsers.read().unwrap();
            let Some(entry) = guard.get(browser_id) else {
                return Err(CdpRpcError {
                    code: -32000,
                    message: "browser extension disconnected".to_owned(),
                });
            };
            (entry.out_tx.clone(), entry.pending.clone(), entry.snapshot.paused)
        };
        if paused {
            return Err(CdpRpcError {
                code: -32000,
                message: "Brevity extension is paused by user".to_owned(),
            });
        }
        let req_id = format!("r{}", self.inner.req_seq.fetch_add(1, Ordering::Relaxed));
        let (res_tx, res_rx) = oneshot::channel();
        pending_map.lock().unwrap().insert(req_id.clone(), res_tx);

        let mut payload = json!({
            "t": "rpc_req",
            "req_id": req_id,
            "client_id": client_id,
            "method": method,
            "params": params,
        });
        if let Some(sid) = session_id {
            payload["session_id"] = Value::String(sid);
        }

        if tx.send(payload).await.is_err() {
            pending_map.lock().unwrap().remove(&req_id);
            return Err(CdpRpcError {
                code: -32000,
                message: "browser extension write failed".to_owned(),
            });
        }

        match tokio::time::timeout(timeout, res_rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(CdpRpcError {
                code: -32000,
                message: "browser extension closed during request".to_owned(),
            }),
            Err(_) => {
                pending_map.lock().unwrap().remove(&req_id);
                Err(CdpRpcError {
                    code: -32000,
                    message: format!("CDP command '{method}' timed out"),
                })
            }
        }
    }

    pub async fn send_client_closed(&self, browser_id: &str, client_id: &str) {
        let tx = {
            self.inner
                .browsers
                .read()
                .unwrap()
                .get(browser_id)
                .map(|b| b.out_tx.clone())
        };
        if let Some(tx) = tx {
            let _ = tx
                .send(json!({
                    "t": "client_closed",
                    "client_id": client_id,
                }))
                .await;
        }
    }

    pub fn subscribe_events(&self, browser_id: &str) -> Option<broadcast::Receiver<CdpEventMsg>> {
        self.inner
            .browsers
            .read()
            .unwrap()
            .get(browser_id)
            .map(|b| b.events_tx.subscribe())
    }

    pub fn shutdown(&self) {
        let _ = self.inner.shutdown_tx.send(true);
        let mut guard = self.inner.browsers.write().unwrap();
        for (_, mut entry) in guard.drain() {
            if let Some(abort) = entry.relay_abort.take() {
                abort.abort();
            }
            if let Some(sock) = entry.cdp_socket.take() {
                let _ = fs::remove_file(sock);
            }
        }
    }

    #[cfg(unix)]
    pub fn start_listener(self) -> Result<tokio::task::JoinHandle<()>> {
        let path = bridge_socket_path()?;
        self.start_listener_at(path)
    }

    #[cfg(unix)]
    pub fn start_listener_at(self, sock_path: PathBuf) -> Result<tokio::task::JoinHandle<()>> {
        if let Some(parent) = sock_path.parent() {
            fs::create_dir_all(parent)?;
        }
        if sock_path.exists() {
            let _ = fs::remove_file(&sock_path);
        }
        let listener = UnixListener::bind(&sock_path)?;
        let handle = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let bridge = self.clone();
                        tokio::spawn(async move {
                            let _ = bridge.handle_unix_client(stream).await;
                        });
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        });
        Ok(handle)
    }

    #[cfg(unix)]
    async fn handle_unix_client(self, stream: UnixStream) -> Result<()> {
        let (mut reader, mut writer) = stream.into_split();
        let mut assembler = ChunkAssembler::default();
        let Some(first) = read_framed_json(&mut reader, &mut assembler).await? else {
            return Ok(());
        };
        let msg_type = first.get("t").and_then(|v| v.as_str()).unwrap_or("");

        if msg_type == "status_req" {
            let resp = json!({
                "t": "status_res",
                "machine_slug": self.machine_slug(),
                "browsers": self.snapshots(),
            });
            write_framed_json(&mut writer, &resp).await?;
            return Ok(());
        }

        if msg_type != "hello" {
            return Ok(());
        }

        let (out_tx, mut out_rx) = mpsc::channel::<Value>(256);
        let mut shutdown_rx = self.inner.shutdown_tx.subscribe();
        let write_task = tokio::spawn(async move {
            while let Some(val) = out_rx.recv().await {
                if write_framed_json(&mut writer, &val).await.is_err() {
                    break;
                }
            }
            let _ = writer.shutdown().await;
        });

        let (browser_id, conn_seq, assigned_label) = self.register_hello(&first, out_tx.clone());
        if let Ok(cdp_sock) = cdp_socket_path(&browser_id) {
            if let Ok(abort) =
                crate::machine::cdp_relay::start_cdp_relay(self.clone(), browser_id.clone(), cdp_sock.clone())
            {
                self.set_cdp_relay(&browser_id, cdp_sock, abort);
            }
        }
        let _ = out_tx
            .send(json!({
                "t": "welcome",
                "machine_slug": self.machine_slug(),
                "assigned_label": assigned_label,
            }))
            .await;

        loop {
            if *shutdown_rx.borrow() {
                break;
            }
            let next_msg = tokio::select! {
                res = read_framed_json(&mut reader, &mut assembler) => res,
                _ = shutdown_rx.changed() => break,
            };
            let Ok(Some(msg)) = next_msg else {
                break;
            };
            let kind = msg.get("t").and_then(|v| v.as_str()).unwrap_or("");
            match kind {
                "state_update" => {
                    if let Some(new_label) = self.apply_state_update(&browser_id, conn_seq, &msg) {
                        let _ = out_tx
                            .send(json!({
                                "t": "welcome",
                                "machine_slug": self.machine_slug(),
                                "assigned_label": new_label,
                            }))
                            .await;
                    }
                }
                "rpc_res" => {
                    if let Some(req_id) = msg.get("req_id").and_then(|v| v.as_str()) {
                        let waiter = {
                            self.inner
                                .browsers
                                .read()
                                .unwrap()
                                .get(&browser_id)
                                .and_then(|b| b.pending.lock().unwrap().remove(req_id))
                        };
                        if let Some(tx) = waiter {
                            if let Some(err) = msg.get("error").filter(|v| !v.is_null()) {
                                let code = err
                                    .get("code")
                                    .and_then(|v| v.as_i64())
                                    .unwrap_or(-32000);
                                let message = err
                                    .get("message")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("extension error")
                                    .to_owned();
                                let _ = tx.send(Err(CdpRpcError { code, message }));
                            } else {
                                let result = msg.get("result").cloned().unwrap_or_else(|| json!({}));
                                let _ = tx.send(Ok(result));
                            }
                        }
                    }
                }
                "cdp_event" => {
                    if let Some(method) = msg.get("method").and_then(|v| v.as_str()) {
                        let ev = CdpEventMsg {
                            client_id: msg
                                .get("client_id")
                                .and_then(|v| v.as_str())
                                .map(ToOwned::to_owned),
                            method: method.to_owned(),
                            params: msg.get("params").cloned().unwrap_or_else(|| json!({})),
                            session_id: msg
                                .get("session_id")
                                .and_then(|v| v.as_str())
                                .map(ToOwned::to_owned),
                        };
                        if let Some(b) = self.inner.browsers.read().unwrap().get(&browser_id) {
                            let _ = b.events_tx.send(ev);
                        }
                    }
                }
                _ => {}
            }
        }

        self.unregister(&browser_id, conn_seq);
        write_task.abort();
        Ok(())
    }

    fn register_hello(&self, msg: &Value, out_tx: mpsc::Sender<Value>) -> (String, u64, String) {
        let raw_id = msg
            .get("instance_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("{:08x}", rand::random::<u32>()));
        let req_label = sanitize_label(
            msg.get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("browser"),
        );
        let browser_name = msg
            .get("browser_name")
            .and_then(|v| v.as_str())
            .unwrap_or("Chromium")
            .to_owned();
        let chromium_product = msg
            .get("chromium_product")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Chrome/136.0.0.0")
            .to_owned();
        let user_agent = msg
            .get("user_agent")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned();
        let is_default = msg
            .get("is_default")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let paused = msg.get("paused").and_then(|v| v.as_bool()).unwrap_or(false);
        let humanize = msg
            .get("humanize")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let dedicated_window = msg
            .get("dedicated_window")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let show_cursor = msg
            .get("show_cursor")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let conn_seq = self.inner.conn_seq.fetch_add(1, Ordering::Relaxed);
        let assigned_label = {
            let mut guard = self.inner.browsers.write().unwrap();
            if let Some(mut old) = guard.remove(&raw_id) {
                if let Some(abort) = old.relay_abort.take() {
                    abort.abort();
                }
                if let Some(sock) = old.cdp_socket.take() {
                    let _ = fs::remove_file(sock);
                }
            }
            let assigned = deduplicate_label(&guard, &req_label, &raw_id);
            let (events_tx, _) = broadcast::channel(512);
            guard.insert(
                raw_id.clone(),
                ConnectedBrowser {
                    conn_seq,
                    snapshot: BrowserSnapshot {
                        id: raw_id.clone(),
                        label: assigned.clone(),
                        browser: browser_name,
                        chromium_product,
                        user_agent,
                        mode: "extension".to_owned(),
                        is_default,
                        paused,
                        attached_tabs: 0,
                        humanize,
                        dedicated_window,
                        show_cursor,
                    },
                    requested_label: req_label,
                    out_tx,
                    pending: Arc::new(Mutex::new(HashMap::new())),
                    events_tx,
                    cdp_socket: None,
                    relay_abort: None,
                },
            );
            assigned
        };
        self.bump_changes();
        (raw_id, conn_seq, assigned_label)
    }

    fn apply_state_update(&self, browser_id: &str, conn_seq: u64, msg: &Value) -> Option<String> {
        let mut new_assigned = None;
        let changed = {
            let mut guard = self.inner.browsers.write().unwrap();
            let current_ok = guard
                .get(browser_id)
                .is_some_and(|b| b.conn_seq == conn_seq);
            if !current_ok {
                return None;
            }
            let maybe_new_req = msg
                .get("label")
                .and_then(|v| v.as_str())
                .map(sanitize_label);
            let computed_label = if let Some(ref req_l) = maybe_new_req {
                let current_req = &guard.get(browser_id).unwrap().requested_label;
                if req_l != current_req {
                    Some(deduplicate_label(&guard, req_l, browser_id))
                } else {
                    None
                }
            } else {
                None
            };
            let entry = guard.get_mut(browser_id).unwrap();
            if let (Some(req_l), Some(assigned)) = (maybe_new_req, computed_label) {
                entry.requested_label = req_l;
                entry.snapshot.label = assigned.clone();
                new_assigned = Some(assigned);
            }
            if let Some(d) = msg.get("is_default").and_then(|v| v.as_bool()) {
                entry.snapshot.is_default = d;
            }
            if let Some(p) = msg.get("paused").and_then(|v| v.as_bool()) {
                entry.snapshot.paused = p;
            }
            if let Some(n) = msg.get("attached_tabs").and_then(|v| v.as_u64()) {
                entry.snapshot.attached_tabs = n as usize;
            }
            if let Some(h) = msg.get("humanize").and_then(|v| v.as_bool()) {
                entry.snapshot.humanize = h;
            }
            if let Some(dw) = msg.get("dedicated_window").and_then(|v| v.as_bool()) {
                entry.snapshot.dedicated_window = dw;
            }
            if let Some(sc) = msg.get("show_cursor").and_then(|v| v.as_bool()) {
                entry.snapshot.show_cursor = sc;
            }
            true
        };
        if changed {
            self.bump_changes();
        }
        new_assigned
    }

    fn unregister(&self, browser_id: &str, conn_seq: u64) {
        let removed = {
            let mut guard = self.inner.browsers.write().unwrap();
            if guard.get(browser_id).is_some_and(|b| b.conn_seq == conn_seq) {
                if let Some(mut old) = guard.remove(browser_id) {
                    if let Some(abort) = old.relay_abort.take() {
                        abort.abort();
                    }
                    if let Some(sock) = old.cdp_socket.take() {
                        let _ = fs::remove_file(sock);
                    }
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if removed {
            self.bump_changes();
        }
    }
}

#[cfg(unix)]
pub async fn query_local_status(sock_path: &Path) -> Result<Value> {
    let stream = tokio::time::timeout(Duration::from_secs(2), UnixStream::connect(sock_path))
        .await
        .map_err(|_| anyhow!("timed out connecting to {}", sock_path.display()))??;
    let (mut reader, mut writer) = stream.into_split();
    write_framed_json(&mut writer, &json!({ "t": "status_req" })).await?;
    let mut assembler = ChunkAssembler::default();
    let resp = tokio::time::timeout(
        Duration::from_secs(2),
        read_framed_json(&mut reader, &mut assembler),
    )
    .await
    .map_err(|_| anyhow!("timed out reading bridge status"))??
    .ok_or_else(|| anyhow!("bridge closed without status response"))?;
    Ok(resp)
}

fn sanitize_label(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "browser".to_owned()
    } else {
        trimmed.chars().take(48).collect()
    }
}

fn deduplicate_label(
    existing: &HashMap<String, ConnectedBrowser>,
    requested: &str,
    self_id: &str,
) -> String {
    let taken = |cand: &str| {
        existing
            .iter()
            .any(|(id, b)| id != self_id && b.snapshot.label.eq_ignore_ascii_case(cand))
    };
    if !taken(requested) {
        return requested.to_owned();
    }
    for n in 2..=999 {
        let candidate = format!("{requested}-{n}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    format!("{requested}-{self_id}")
}

fn rpc_err(status_code: u32, code: &str, message: String) -> RpcError {
    RpcError {
        status_code,
        code: code.to_owned(),
        errno: 0,
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn chunks_and_reassembles_large_payload() {
        let (mut tx, mut rx) = tokio::io::duplex(256 * 1024);
        let big = "x".repeat(2 * 1024 * 1024);
        let original = json!({ "t": "rpc_res", "req_id": "r1", "result": { "data": big } });
        let expected = original.clone();

        let writer = tokio::spawn(async move {
            write_framed_json(&mut tx, &original).await.unwrap();
        });
        let mut assembler = ChunkAssembler::default();
        let decoded = read_framed_json(&mut rx, &mut assembler)
            .await
            .unwrap()
            .unwrap();
        writer.await.unwrap();
        assert_eq!(decoded, expected);
    }

    #[test]
    fn resolves_single_default_explicit_ambiguous_and_paused() {
        let bridge = BrowserBridge::new();

        assert!(bridge.resolve(None, BrowserMode::Auto).unwrap().is_none());
        let err = bridge.resolve(None, BrowserMode::Extension).unwrap_err();
        assert_eq!(err.status_code, 503);
        assert_eq!(err.code, "browser_extension_not_connected");

        let (tx1, _rx1) = mpsc::channel(4);
        let (id1, seq1, label1) = bridge.register_hello(
            &json!({
                "t": "hello",
                "instance_id": "aaa11111",
                "label": "brave",
                "browser_name": "Brave 136",
                "chromium_product": "Chrome/136.0.0.0",
                "is_default": false,
                "paused": false
            }),
            tx1,
        );
        assert_eq!(label1, "brave");
        let picked = bridge.resolve(None, BrowserMode::Auto).unwrap().unwrap();
        assert_eq!(picked.id, id1);

        bridge.apply_state_update(&id1, seq1, &json!({ "paused": true }));
        let err = bridge.resolve(None, BrowserMode::Auto).unwrap_err();
        assert_eq!(err.status_code, 503);
        assert_eq!(err.code, "browser_paused");

        bridge.apply_state_update(&id1, seq1, &json!({ "paused": false }));

        let (tx2, _rx2) = mpsc::channel(4);
        let (id2, seq2, label2) = bridge.register_hello(
            &json!({
                "t": "hello",
                "instance_id": "bbb22222",
                "label": "brave",
                "browser_name": "Brave 136",
                "chromium_product": "Chrome/136.0.0.0",
                "is_default": false,
                "paused": false
            }),
            tx2,
        );
        assert_eq!(label2, "brave-2");

        let err = bridge.resolve(None, BrowserMode::Auto).unwrap_err();
        assert_eq!(err.status_code, 409);
        assert_eq!(err.code, "browser_ambiguous");

        let explicit = bridge
            .resolve(Some("brave-2"), BrowserMode::Auto)
            .unwrap()
            .unwrap();
        assert_eq!(explicit.id, id2);

        let missing = bridge.resolve(Some("opera"), BrowserMode::Auto).unwrap_err();
        assert_eq!(missing.status_code, 404);
        assert_eq!(missing.code, "browser_not_found");

        bridge.apply_state_update(&id2, seq2, &json!({ "is_default": true }));
        let def = bridge.resolve(None, BrowserMode::Auto).unwrap().unwrap();
        assert_eq!(def.id, id2);
    }

    #[test]
    fn decodes_legacy_and_humanize_browser_snapshots() {
        let legacy: BrowserSnapshot = serde_json::from_value(json!({
            "id": "leg12345",
            "label": "brave",
            "browser": "Brave 136",
            "chromium_product": "Chrome/136.0.0.0",
            "user_agent": "",
            "mode": "extension",
            "is_default": false,
            "paused": false,
            "attached_tabs": 0
        }))
        .unwrap();
        assert!(!legacy.humanize);
        assert!(!legacy.dedicated_window);
        assert!(!legacy.show_cursor);

        let bridge = BrowserBridge::new();
        let (tx, _rx) = mpsc::channel(4);
        let (id, seq, _) = bridge.register_hello(
            &json!({
                "t": "hello",
                "instance_id": "hum12345",
                "label": "brave",
                "browser_name": "Brave 151",
                "chromium_product": "Chrome/151.0.0.0",
                "is_default": true,
                "paused": false,
                "humanize": true,
                "dedicated_window": true,
                "show_cursor": false
            }),
            tx,
        );
        let snap = bridge.get(&id).unwrap();
        assert!(snap.humanize);
        assert!(snap.dedicated_window);
        assert!(!snap.show_cursor);

        bridge.apply_state_update(
            &id,
            seq,
            &json!({ "humanize": false, "dedicated_window": false, "show_cursor": true }),
        );
        let updated = bridge.get(&id).unwrap();
        assert!(!updated.humanize);
        assert!(!updated.dedicated_window);
        assert!(updated.show_cursor);
    }
}
