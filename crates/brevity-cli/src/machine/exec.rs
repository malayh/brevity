use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

use brevity_core::machine_config::{MachinePolicy, MachinePreset};
use brevity_proto::machine::{
    machine_frame, unary_response, EnvVar, ExecRunRequest, ExecRunResponse, ExecStreamOpen,
    MachineFrame, PtyOpen, RpcError, StreamClose, StreamData, StreamExit, StreamOpened,
    UnaryResponse,
};

const MAX_UNARY_CAPTURE: usize = 4 * 1024 * 1024;
const STREAM_CHUNK_SIZE: usize = 32 * 1024;

#[derive(Debug)]
pub enum DaemonStreamInput {
    Data(Vec<u8>),
    Credit(u32),
    Resize { cols: u32, rows: u32 },
    Signal(String),
    Close,
}

#[derive(Clone, Default)]
pub struct ExecRuntime {
    active: Arc<AtomicUsize>,
}

struct ActiveGuard {
    active: Arc<AtomicUsize>,
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

impl ExecRuntime {
    pub fn new() -> Self {
        Self::default()
    }

    fn try_acquire(&self, max: usize) -> Result<ActiveGuard, RpcError> {
        let mut cur = self.active.load(Ordering::Acquire);
        loop {
            if cur >= max {
                return Err(rpc_err(
                    429,
                    "too_many_execs",
                    format!("max concurrent exec limit ({max}) reached"),
                ));
            }
            match self
                .active
                .compare_exchange(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => {
                    return Ok(ActiveGuard {
                        active: self.active.clone(),
                    });
                }
                Err(next) => cur = next,
            }
        }
    }
}

pub async fn handle_exec_run(
    runtime: ExecRuntime,
    policy: MachinePolicy,
    stream_id: u64,
    req: ExecRunRequest,
    cancel_rx: oneshot::Receiver<()>,
) -> UnaryResponse {
    match run_exec_inner(runtime, policy, req, cancel_rx).await {
        Ok(reply) => UnaryResponse {
            stream_id,
            result: Some(unary_response::Result::ExecReply(reply)),
        },
        Err(err) => UnaryResponse {
            stream_id,
            result: Some(unary_response::Result::Error(err)),
        },
    }
}

async fn run_exec_inner(
    runtime: ExecRuntime,
    policy: MachinePolicy,
    req: ExecRunRequest,
    mut cancel_rx: oneshot::Receiver<()>,
) -> Result<ExecRunResponse, RpcError> {
    let _guard = runtime.try_acquire(policy.exec.max_concurrent)?;
    let (program, args, cwd) = validate_and_prepare(&policy, &req.cmd, req.shell, &req.cwd, false)?;
    let timeout_secs = effective_timeout(&policy, req.timeout_secs);

    let mut cmd = build_tokio_command(&policy, &program, &args, &cwd, &req.env);
    cmd.stdin(if req.stdin.is_empty() {
        Stdio::null()
    } else {
        Stdio::piped()
    });
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let start = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|e| rpc_err(500, "exec_spawn_failed", format!("spawn failed: {e}")))?;
    let pid = child.id();

    if !req.stdin.is_empty() {
        if let Some(mut stdin) = child.stdin.take() {
            let input = req.stdin;
            tokio::spawn(async move {
                let _ = stdin.write_all(&input).await;
                let _ = stdin.shutdown().await;
            });
        }
    }

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_task = tokio::spawn(async move {
        match stdout_pipe {
            Some(p) => read_capped(p, MAX_UNARY_CAPTURE).await,
            None => Vec::new(),
        }
    });
    let stderr_task = tokio::spawn(async move {
        match stderr_pipe {
            Some(p) => read_capped(p, MAX_UNARY_CAPTURE).await,
            None => Vec::new(),
        }
    });

    let mut timed_out = false;
    let status = tokio::select! {
        res = child.wait() => res.ok(),
        _ = tokio::time::sleep(Duration::from_secs(timeout_secs)) => {
            timed_out = true;
            if let Some(p) = pid {
                terminate_process_group(p).await;
            }
            let _ = child.kill().await;
            child.wait().await.ok()
        }
        _ = &mut cancel_rx => {
            if let Some(p) = pid {
                terminate_process_group(p).await;
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(rpc_err(499, "exec_cancelled", "execution cancelled".to_owned()));
        }
    };

    let stdout = stdout_task.await.unwrap_or_default();
    let stderr = stderr_task.await.unwrap_or_default();
    let exit_code = status
        .and_then(|s| s.code())
        .unwrap_or(if timed_out { 124 } else { -1 });

    Ok(ExecRunResponse {
        exit_code,
        stdout,
        stderr,
        timed_out,
        duration_ms: start.elapsed().as_millis() as u64,
    })
}

pub async fn handle_exec_stream(
    runtime: ExecRuntime,
    policy: MachinePolicy,
    stream_id: u64,
    req: ExecStreamOpen,
    mut rx: mpsc::Receiver<DaemonStreamInput>,
    tx: mpsc::Sender<MachineFrame>,
) {
    let guard = match runtime.try_acquire(policy.exec.max_concurrent) {
        Ok(g) => g,
        Err(err) => {
            send_stream_close(&tx, stream_id, Some(err)).await;
            return;
        }
    };
    let (program, args, cwd) =
        match validate_and_prepare(&policy, &req.cmd, req.shell, &req.cwd, false) {
            Ok(v) => v,
            Err(err) => {
                send_stream_close(&tx, stream_id, Some(err)).await;
                return;
            }
        };
    let timeout_secs = effective_timeout(&policy, req.timeout_secs);
    let mut cmd = build_tokio_command(&policy, &program, &args, &cwd, &req.env);
    cmd.stdin(Stdio::piped());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            send_stream_close(
                &tx,
                stream_id,
                Some(rpc_err(
                    500,
                    "exec_spawn_failed",
                    format!("spawn failed: {e}"),
                )),
            )
            .await;
            return;
        }
    };
    let pid = child.id();

    let _ = tx
        .send(MachineFrame {
            body: Some(machine_frame::Body::StreamOpened(StreamOpened {
                stream_id,
                meta_json: "{}".to_owned(),
            })),
        })
        .await;

    let mut stdin_pipe = child.stdin.take();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let tx_out = tx.clone();
    let out_task = tokio::spawn(async move {
        if let Some(mut reader) = stdout_pipe {
            forward_tagged_stream(&mut reader, 1, stream_id, &tx_out).await;
        }
    });
    let tx_err = tx.clone();
    let err_task = tokio::spawn(async move {
        if let Some(mut reader) = stderr_pipe {
            forward_tagged_stream(&mut reader, 2, stream_id, &tx_err).await;
        }
    });

    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
    let mut timed_out = false;
    let mut cancelled = false;
    let exit_status = loop {
        tokio::select! {
            status = child.wait() => {
                break status.ok();
            }
            _ = tokio::time::sleep_until(deadline) => {
                timed_out = true;
                if let Some(p) = pid {
                    terminate_process_group(p).await;
                }
                let _ = child.kill().await;
                break child.wait().await.ok();
            }
            maybe_in = rx.recv() => {
                match maybe_in {
                    Some(DaemonStreamInput::Data(bytes)) => {
                        if let Some(ref mut sin) = stdin_pipe {
                            let _ = sin.write_all(&bytes).await;
                        }
                    }
                    Some(DaemonStreamInput::Signal(sig)) => {
                        if let Some(p) = pid {
                            send_signal_to_group(p, &sig);
                        }
                    }
                    Some(DaemonStreamInput::Close) | None => {
                        cancelled = true;
                        if let Some(p) = pid {
                            terminate_process_group(p).await;
                        }
                        let _ = child.kill().await;
                        break child.wait().await.ok();
                    }
                    Some(DaemonStreamInput::Resize { .. })
                    | Some(DaemonStreamInput::Credit(_)) => {}
                }
            }
        }
    };
    drop(stdin_pipe);
    let _ = out_task.await;
    let _ = err_task.await;
    drop(guard);

    if !cancelled {
        let exit_code =
            exit_status
                .and_then(|s| s.code())
                .unwrap_or(if timed_out { 124 } else { -1 });
        let signal_label = if timed_out { "TIMEOUT" } else { "" }.to_owned();
        let _ = tx
            .send(MachineFrame {
                body: Some(machine_frame::Body::StreamExit(StreamExit {
                    stream_id,
                    exit_code,
                    signal: signal_label,
                })),
            })
            .await;
    }
    send_stream_close(&tx, stream_id, None).await;
}

pub async fn handle_pty_stream(
    runtime: ExecRuntime,
    policy: MachinePolicy,
    stream_id: u64,
    req: PtyOpen,
    mut rx: mpsc::Receiver<DaemonStreamInput>,
    tx: mpsc::Sender<MachineFrame>,
) {
    let guard = match runtime.try_acquire(policy.exec.max_concurrent) {
        Ok(g) => g,
        Err(err) => {
            send_stream_close(&tx, stream_id, Some(err)).await;
            return;
        }
    };
    let (program, args, cwd) = match validate_and_prepare(&policy, &req.cmd, false, &req.cwd, true)
    {
        Ok(v) => v,
        Err(err) => {
            send_stream_close(&tx, stream_id, Some(err)).await;
            return;
        }
    };

    let cols = req.cols.clamp(20, 500) as u16;
    let rows = req.rows.clamp(5, 200) as u16;
    let pty_system = native_pty_system();
    let pair = match pty_system.openpty(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }) {
        Ok(p) => p,
        Err(e) => {
            send_stream_close(
                &tx,
                stream_id,
                Some(rpc_err(
                    500,
                    "pty_open_failed",
                    format!("openpty failed: {e}"),
                )),
            )
            .await;
            return;
        }
    };

    let mut cmd_builder = CommandBuilder::new(&program);
    for a in &args {
        cmd_builder.arg(a);
    }
    cmd_builder.cwd(&cwd);
    for key in &policy.exec.denied_env {
        cmd_builder.env_remove(key);
    }
    for kv in &req.env {
        if !is_denied_env(&policy.exec.denied_env, &kv.key) {
            cmd_builder.env(&kv.key, &kv.value);
        }
    }

    let mut child = match pair.slave.spawn_command(cmd_builder) {
        Ok(c) => c,
        Err(e) => {
            send_stream_close(
                &tx,
                stream_id,
                Some(rpc_err(
                    500,
                    "pty_spawn_failed",
                    format!("pty spawn failed: {e}"),
                )),
            )
            .await;
            return;
        }
    };
    let pid = child.process_id();
    drop(pair.slave);

    let mut reader = match pair.master.try_clone_reader() {
        Ok(r) => r,
        Err(e) => {
            let _ = child.kill();
            send_stream_close(
                &tx,
                stream_id,
                Some(rpc_err(
                    500,
                    "pty_reader_failed",
                    format!("pty reader failed: {e}"),
                )),
            )
            .await;
            return;
        }
    };
    let mut writer = match pair.master.take_writer() {
        Ok(w) => w,
        Err(e) => {
            let _ = child.kill();
            send_stream_close(
                &tx,
                stream_id,
                Some(rpc_err(
                    500,
                    "pty_writer_failed",
                    format!("pty writer failed: {e}"),
                )),
            )
            .await;
            return;
        }
    };

    let _ = tx
        .send(MachineFrame {
            body: Some(machine_frame::Body::StreamOpened(StreamOpened {
                stream_id,
                meta_json: "{}".to_owned(),
            })),
        })
        .await;

    let tx_read = tx.clone();
    let read_thread = std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx_read
                        .blocking_send(MachineFrame {
                            body: Some(machine_frame::Body::StreamData(StreamData {
                                stream_id,
                                data: buf[..n].to_vec(),
                                credit_grant: 0,
                            })),
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    let (exit_tx, mut exit_rx) = oneshot::channel::<i32>();
    std::thread::spawn(move || {
        let code = match child.wait() {
            Ok(status) => status.exit_code() as i32,
            Err(_) => -1,
        };
        let _ = exit_tx.send(code);
    });

    let mut exit_code: Option<i32> = None;
    loop {
        tokio::select! {
            res = &mut exit_rx => {
                exit_code = Some(res.unwrap_or(-1));
                break;
            }
            maybe_in = rx.recv() => {
                match maybe_in {
                    Some(DaemonStreamInput::Data(bytes)) => {
                        if writer.write_all(&bytes).is_err() {
                            break;
                        }
                        let _ = writer.flush();
                    }
                    Some(DaemonStreamInput::Resize { cols, rows }) => {
                        let _ = pair.master.resize(PtySize {
                            rows: rows.clamp(5, 200) as u16,
                            cols: cols.clamp(20, 500) as u16,
                            pixel_width: 0,
                            pixel_height: 0,
                        });
                    }
                    Some(DaemonStreamInput::Signal(sig)) => {
                        if matches!(sig.to_ascii_uppercase().as_str(), "SIGINT" | "INT") {
                            let _ = writer.write_all(&[0x03]);
                            let _ = writer.flush();
                        } else if let Some(p) = pid {
                            send_signal_to_group(p, &sig);
                        }
                    }
                    Some(DaemonStreamInput::Close) | None => {
                        if let Some(p) = pid {
                            terminate_process_group(p).await;
                        }
                        break;
                    }
                    Some(DaemonStreamInput::Credit(_)) => {}
                }
            }
        }
    }

    drop(writer);
    drop(pair.master);
    let _ = tokio::time::timeout(
        Duration::from_millis(200),
        tokio::task::spawn_blocking(move || {
            let _ = read_thread.join();
        }),
    )
    .await;
    drop(guard);

    if let Some(code) = exit_code {
        let _ = tx
            .send(MachineFrame {
                body: Some(machine_frame::Body::StreamExit(StreamExit {
                    stream_id,
                    exit_code: code,
                    signal: String::new(),
                })),
            })
            .await;
    }
    send_stream_close(&tx, stream_id, None).await;
}

fn validate_and_prepare(
    policy: &MachinePolicy,
    cmd: &[String],
    shell: bool,
    cwd_raw: &str,
    require_pty: bool,
) -> Result<(String, Vec<String>, PathBuf), RpcError> {
    if !policy.exec.enabled {
        return Err(rpc_err(
            403,
            "exec_disabled",
            "exec is disabled in machine.toml".to_owned(),
        ));
    }
    if require_pty && !policy.exec.allow_pty {
        return Err(rpc_err(
            403,
            "pty_disabled",
            "pty is disabled in machine.toml".to_owned(),
        ));
    }

    let (program, args) = if cmd.is_empty() {
        if require_pty {
            (policy.exec.shell.clone(), Vec::new())
        } else {
            return Err(rpc_err(
                400,
                "invalid_cmd",
                "cmd must not be empty".to_owned(),
            ));
        }
    } else if shell {
        (
            policy.exec.shell.clone(),
            vec!["-c".to_owned(), cmd.join(" ")],
        )
    } else {
        (cmd[0].clone(), cmd[1..].to_vec())
    };

    if !policy.exec.allowed_prefixes.is_empty() {
        let check_target = if shell {
            cmd.first()
                .and_then(|s| s.split_whitespace().next())
                .unwrap_or("")
        } else {
            program.as_str()
        };
        let allowed = policy
            .exec
            .allowed_prefixes
            .iter()
            .any(|p| check_target == p || check_target.starts_with(p));
        if !allowed {
            return Err(rpc_err(
                403,
                "cmd_not_allowed",
                format!("command '{check_target}' is not in exec.allowed_prefixes"),
            ));
        }
    }

    let cwd = resolve_cwd(policy, cwd_raw)?;
    Ok((program, args, cwd))
}

fn resolve_cwd(policy: &MachinePolicy, raw: &str) -> Result<PathBuf, RpcError> {
    let trimmed = raw.trim();
    let candidate = if trimmed.is_empty() {
        policy.exec.default_cwd.clone()
    } else {
        let p = Path::new(trimmed);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            let mut root_match = None;
            if policy.fs.enabled {
                let first = trimmed.split('/').next().unwrap_or("");
                if let Some(root) = policy.fs.roots.iter().find(|r| r.name == first) {
                    let rest = trimmed
                        .strip_prefix(first)
                        .unwrap_or("")
                        .trim_start_matches('/');
                    root_match = Some(if rest.is_empty() {
                        root.path.clone()
                    } else {
                        root.path.join(rest)
                    });
                }
            }
            root_match.unwrap_or_else(|| policy.exec.default_cwd.join(p))
        }
    };

    let canonical = std::fs::canonicalize(&candidate).map_err(|e| {
        rpc_err(
            400,
            "invalid_cwd",
            format!("cwd '{}' is invalid: {e}", candidate.display()),
        )
    })?;
    if !canonical.is_dir() {
        return Err(rpc_err(
            400,
            "invalid_cwd",
            format!("cwd '{}' is not a directory", canonical.display()),
        ));
    }

    if policy.preset != MachinePreset::Full {
        let mut allowed_bases = Vec::new();
        if let Ok(dc) = std::fs::canonicalize(&policy.exec.default_cwd) {
            allowed_bases.push(dc);
        }
        if policy.fs.enabled {
            for r in &policy.fs.roots {
                if let Ok(rc) = std::fs::canonicalize(&r.path) {
                    allowed_bases.push(rc);
                }
            }
        }
        if !allowed_bases.is_empty()
            && !allowed_bases.iter().any(|base| canonical.starts_with(base))
        {
            return Err(rpc_err(
                403,
                "cwd_forbidden",
                format!(
                    "cwd '{}' is outside allowed directories",
                    canonical.display()
                ),
            ));
        }
    }

    Ok(canonical)
}

fn build_tokio_command(
    policy: &MachinePolicy,
    program: &str,
    args: &[String],
    cwd: &Path,
    env: &[EnvVar],
) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args);
    cmd.current_dir(cwd);
    for key in &policy.exec.denied_env {
        cmd.env_remove(key);
    }
    for kv in env {
        if !is_denied_env(&policy.exec.denied_env, &kv.key) {
            cmd.env(&kv.key, &kv.value);
        }
    }
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd
}

fn is_denied_env(denied: &[String], key: &str) -> bool {
    denied.iter().any(|d| d == key)
}

fn effective_timeout(policy: &MachinePolicy, requested: u64) -> u64 {
    if requested == 0 {
        policy.exec.timeout_secs
    } else {
        requested.min(policy.exec.timeout_secs)
    }
}

async fn read_capped<R: AsyncRead + Unpin>(mut reader: R, limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                if out.len() < limit {
                    let take = (limit - out.len()).min(n);
                    out.extend_from_slice(&buf[..take]);
                }
            }
            Err(_) => break,
        }
    }
    out
}

async fn forward_tagged_stream<R: AsyncRead + Unpin>(
    reader: &mut R,
    tag: u8,
    stream_id: u64,
    tx: &mpsc::Sender<MachineFrame>,
) {
    let mut buf = vec![0u8; STREAM_CHUNK_SIZE];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                let mut framed = Vec::with_capacity(n + 1);
                framed.push(tag);
                framed.extend_from_slice(&buf[..n]);
                if tx
                    .send(MachineFrame {
                        body: Some(machine_frame::Body::StreamData(StreamData {
                            stream_id,
                            data: framed,
                            credit_grant: 0,
                        })),
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

#[cfg(unix)]
fn send_signal_to_group(pid: u32, sig_name: &str) {
    let sig = match sig_name.to_ascii_uppercase().as_str() {
        "SIGINT" | "INT" => libc::SIGINT,
        "SIGTERM" | "TERM" => libc::SIGTERM,
        "SIGKILL" | "KILL" => libc::SIGKILL,
        "SIGHUP" | "HUP" => libc::SIGHUP,
        _ => libc::SIGINT,
    };
    unsafe {
        let _ = libc::kill(-(pid as i32), sig);
    }
}

#[cfg(not(unix))]
fn send_signal_to_group(_pid: u32, _sig_name: &str) {}

#[cfg(unix)]
async fn terminate_process_group(pid: u32) {
    let pgid = -(pid as i32);
    unsafe {
        let _ = libc::kill(pgid, libc::SIGTERM);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    unsafe {
        if libc::kill(pgid, 0) == 0 {
            let _ = libc::kill(pgid, libc::SIGKILL);
        }
    }
}

#[cfg(not(unix))]
async fn terminate_process_group(_pid: u32) {}

async fn send_stream_close(
    tx: &mpsc::Sender<MachineFrame>,
    stream_id: u64,
    error: Option<RpcError>,
) {
    let _ = tx
        .send(MachineFrame {
            body: Some(machine_frame::Body::StreamClose(StreamClose {
                stream_id,
                error,
            })),
        })
        .await;
}

fn rpc_err(status_code: u32, code: &str, message: String) -> RpcError {
    RpcError {
        status_code,
        code: code.to_owned(),
        errno: 0,
        message,
    }
}
