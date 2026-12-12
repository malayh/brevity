use std::net::SocketAddr;
use std::path::PathBuf;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
#[cfg(unix)]
use tokio::net::UnixStream;
use tokio::sync::mpsc;

use brevity_core::machine_config::{MachinePolicy, ServiceProtocol};
use brevity_proto::machine::{
    machine_frame, MachineFrame, RpcError, StreamClose, StreamData, StreamOpened, TunnelOpen,
};

use crate::machine::browser_bridge::BrowserBridge;
use crate::machine::exec::DaemonStreamInput;

const CHUNK_SIZE: usize = 64 * 1024;
const CREDIT_REFILL_THRESHOLD: u32 = 256 * 1024;

enum DialTarget {
    Tcp(String),
    Unix(PathBuf),
}

pub async fn handle_tunnel_stream(
    policy: MachinePolicy,
    browser_bridge: BrowserBridge,
    stream_id: u64,
    initial_window: u32,
    req: TunnelOpen,
    rx: mpsc::Receiver<DaemonStreamInput>,
    tx: mpsc::Sender<MachineFrame>,
) {
    let target = match resolve_tunnel_target(&policy, &browser_bridge, &req).await {
        Ok(t) => t,
        Err(err) => {
            send_close(&tx, stream_id, Some(err)).await;
            return;
        }
    };

    match target {
        DialTarget::Tcp(addr) => match TcpStream::connect(&addr).await {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                let _ = tx
                    .send(MachineFrame {
                        body: Some(machine_frame::Body::StreamOpened(StreamOpened {
                            stream_id,
                            meta_json: format!(r#"{{"target":"{addr}"}}"#),
                        })),
                    })
                    .await;
                let (reader, writer) = stream.into_split();
                pump_bidirectional(stream_id, initial_window, reader, writer, rx, tx).await;
            }
            Err(e) => {
                send_close(
                    &tx,
                    stream_id,
                    Some(rpc_err(
                        502,
                        "dial_failed",
                        format!("connect {addr} failed: {e}"),
                    )),
                )
                .await;
            }
        },
        DialTarget::Unix(path) => {
            #[cfg(unix)]
            match UnixStream::connect(&path).await {
                Ok(stream) => {
                    let _ = tx
                        .send(MachineFrame {
                            body: Some(machine_frame::Body::StreamOpened(StreamOpened {
                                stream_id,
                                meta_json: format!(r#"{{"target":"unix://{}"}}"#, path.display()),
                            })),
                        })
                        .await;
                    let (reader, writer) = stream.into_split();
                    pump_bidirectional(stream_id, initial_window, reader, writer, rx, tx).await;
                }
                Err(e) => {
                    send_close(
                        &tx,
                        stream_id,
                        Some(rpc_err(
                            502,
                            "dial_failed",
                            format!("connect unix://{} failed: {e}", path.display()),
                        )),
                    )
                    .await;
                }
            }
            #[cfg(not(unix))]
            {
                let _ = path;
                send_close(
                    &tx,
                    stream_id,
                    Some(rpc_err(
                        400,
                        "unsupported",
                        "unix sockets not supported on this platform".to_owned(),
                    )),
                )
                .await;
            }
        }
    }
}

async fn resolve_tunnel_target(
    policy: &MachinePolicy,
    browser_bridge: &BrowserBridge,
    req: &TunnelOpen,
) -> Result<DialTarget, RpcError> {
    let svc_name = req.service.trim();
    if !svc_name.is_empty() {
        if svc_name == "cdp" {
            if !policy.browser.enabled {
                return Err(rpc_err(
                    403,
                    "browser_disabled",
                    "browser CDP is disabled in machine.toml".to_owned(),
                ));
            }
            let selector = (!req.target.trim().is_empty()).then_some(req.target.as_str());
            if let Some(snap) = browser_bridge.resolve(selector, policy.browser.mode)? {
                let sock = browser_bridge.cdp_socket_for(&snap.id).ok_or_else(|| {
                    rpc_err(
                        503,
                        "browser_relay_unavailable",
                        format!("CDP relay socket not ready for browser '{}'", snap.label),
                    )
                })?;
                return Ok(DialTarget::Unix(sock));
            }
            let port = if crate::machine::browser::probe_cdp(policy.browser.cdp_port)
                .await
                .is_some()
            {
                policy.browser.cdp_port
            } else if let Some((active_port, _, _)) =
                crate::machine::browser::discover_devtools_active_port(policy).await
            {
                active_port
            } else {
                policy.browser.cdp_port
            };
            return Ok(DialTarget::Tcp(format!("127.0.0.1:{port}")));
        }
        if svc_name == "vnc" {
            if !policy.screen.enabled {
                return Err(rpc_err(
                    403,
                    "screen_disabled",
                    "screen VNC is disabled in machine.toml".to_owned(),
                ));
            }
            return Ok(DialTarget::Tcp(policy.screen.vnc_addr.clone()));
        }
        if !policy.net.enabled {
            return Err(rpc_err(
                403,
                "net_disabled",
                "net tunneling is disabled in machine.toml".to_owned(),
            ));
        }
        let svc = policy
            .net
            .services
            .iter()
            .find(|s| s.name == svc_name)
            .ok_or_else(|| {
                rpc_err(
                    404,
                    "service_not_found",
                    format!("service '{svc_name}' is not declared in machine.toml"),
                )
            })?;
        return match svc.protocol {
            ServiceProtocol::Tcp => Ok(DialTarget::Tcp(svc.target.clone())),
            ServiceProtocol::Unix => {
                let raw = svc.target.strip_prefix("unix://").ok_or_else(|| {
                    rpc_err(500, "invalid_service", "invalid unix target".to_owned())
                })?;
                Ok(DialTarget::Unix(PathBuf::from(raw)))
            }
        };
    }

    if !policy.net.enabled {
        return Err(rpc_err(
            403,
            "net_disabled",
            "net tunneling is disabled in machine.toml".to_owned(),
        ));
    }

    let raw_target = req.target.trim();
    if raw_target.is_empty() {
        return Err(rpc_err(
            400,
            "invalid_target",
            "provide service or target".to_owned(),
        ));
    }
    if raw_target.starts_with("unix://") {
        return Err(rpc_err(
            403,
            "target_forbidden",
            "unix sockets must be declared under [[net.services]]".to_owned(),
        ));
    }

    let (host, port) = parse_loopback_target(raw_target)?;
    if !policy.net.allow_arbitrary_loopback && !policy.net.allowed_ports.contains(&port) {
        return Err(rpc_err(
            403,
            "port_forbidden",
            format!("loopback port {port} is not allowed by machine.toml"),
        ));
    }
    Ok(DialTarget::Tcp(format!("{host}:{port}")))
}

pub fn parse_loopback_target(raw: &str) -> Result<(String, u16), RpcError> {
    if let Ok(sock) = raw.parse::<SocketAddr>() {
        if !sock.ip().is_loopback() {
            return Err(rpc_err(
                403,
                "non_loopback_forbidden",
                format!("undeclared non-loopback target '{raw}' is forbidden"),
            ));
        }
        return Ok((sock.ip().to_string(), sock.port()));
    }
    if let Some((host, port_str)) = raw.rsplit_once(':') {
        let port: u16 = port_str
            .parse()
            .map_err(|_| rpc_err(400, "invalid_target", format!("invalid port in '{raw}'")))?;
        if host.eq_ignore_ascii_case("localhost") {
            return Ok(("127.0.0.1".to_owned(), port));
        }
    }
    Err(rpc_err(
        403,
        "non_loopback_forbidden",
        format!("undeclared non-loopback target '{raw}' is forbidden"),
    ))
}

pub async fn pump_bidirectional<R, W>(
    stream_id: u64,
    initial_window: u32,
    mut reader: R,
    mut writer: W,
    mut rx: mpsc::Receiver<DaemonStreamInput>,
    tx: mpsc::Sender<MachineFrame>,
) where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let mut send_window: u64 = if initial_window == 0 {
        2 * 1024 * 1024
    } else {
        initial_window as u64
    };
    let mut unacked_recv: u32 = 0;
    let mut buf = vec![0u8; CHUNK_SIZE];

    loop {
        if send_window > 0 {
            let max_read = (send_window as usize).min(buf.len());
            tokio::select! {
                read_res = reader.read(&mut buf[..max_read]) => {
                    match read_res {
                        Ok(0) => {
                            break;
                        }
                        Ok(n) => {
                            send_window = send_window.saturating_sub(n as u64);
                            let grant = if unacked_recv >= CREDIT_REFILL_THRESHOLD {
                                let g = unacked_recv;
                                unacked_recv = 0;
                                g
                            } else {
                                0
                            };
                            if tx.send(MachineFrame {
                                body: Some(machine_frame::Body::StreamData(StreamData {
                                    stream_id,
                                    data: buf[..n].to_vec(),
                                    credit_grant: grant,
                                })),
                            }).await.is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                maybe_in = rx.recv() => {
                    match maybe_in {
                        Some(DaemonStreamInput::Data(bytes)) if !bytes.is_empty() => {
                            if writer.write_all(&bytes).await.is_err() {
                                break;
                            }
                            unacked_recv = unacked_recv.saturating_add(bytes.len() as u32);
                            if unacked_recv >= CREDIT_REFILL_THRESHOLD {
                                let g = unacked_recv;
                                unacked_recv = 0;
                                if tx.send(MachineFrame {
                                    body: Some(machine_frame::Body::StreamData(StreamData {
                                        stream_id,
                                        data: Vec::new(),
                                        credit_grant: g,
                                    })),
                                }).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Some(DaemonStreamInput::Credit(c)) => {
                            send_window = send_window.saturating_add(c as u64);
                        }
                        Some(DaemonStreamInput::Close) | None => break,
                        _ => {}
                    }
                }
            }
        } else {
            match rx.recv().await {
                Some(DaemonStreamInput::Data(bytes)) => {
                    if !bytes.is_empty() && writer.write_all(&bytes).await.is_err() {
                        break;
                    }
                    unacked_recv = unacked_recv.saturating_add(bytes.len() as u32);
                    if unacked_recv >= CREDIT_REFILL_THRESHOLD {
                        let g = unacked_recv;
                        unacked_recv = 0;
                        let _ = tx
                            .send(MachineFrame {
                                body: Some(machine_frame::Body::StreamData(StreamData {
                                    stream_id,
                                    data: Vec::new(),
                                    credit_grant: g,
                                })),
                            })
                            .await;
                    }
                }
                Some(DaemonStreamInput::Credit(c)) => {
                    send_window = send_window.saturating_add(c as u64);
                }
                Some(DaemonStreamInput::Close) | None => break,
                _ => {}
            }
        }
    }

    let _ = writer.shutdown().await;
    send_close(&tx, stream_id, None).await;
}

async fn send_close(tx: &mpsc::Sender<MachineFrame>, stream_id: u64, error: Option<RpcError>) {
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
