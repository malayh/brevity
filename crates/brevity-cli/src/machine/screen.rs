use std::process::Command;

use image::GenericImageView;

use brevity_core::machine_config::{MachinePolicy, ScreenBackend};
use brevity_proto::fs::Empty;
use brevity_proto::machine::{
    unary_response, RpcError, ScreenInfoResponse, ScreenInputRequest, ScreenShotRequest,
    ScreenShotResponse, UnaryResponse,
};

use crate::machine::rfb::{
    capture_rfb_rgba, encode_rgba_screenshot, probe_rfb_info, send_rfb_input,
};

pub async fn handle_screen_info(policy: &MachinePolicy, stream_id: u64) -> UnaryResponse {
    match screen_info_inner(policy).await {
        Ok(reply) => UnaryResponse {
            stream_id,
            result: Some(unary_response::Result::ScreenInfoReply(reply)),
        },
        Err(err) => UnaryResponse {
            stream_id,
            result: Some(unary_response::Result::Error(err)),
        },
    }
}

pub async fn handle_screen_shot(
    policy: &MachinePolicy,
    stream_id: u64,
    req: ScreenShotRequest,
) -> UnaryResponse {
    match screen_shot_inner(policy, req).await {
        Ok(reply) => UnaryResponse {
            stream_id,
            result: Some(unary_response::Result::ScreenShotReply(reply)),
        },
        Err(err) => UnaryResponse {
            stream_id,
            result: Some(unary_response::Result::Error(err)),
        },
    }
}

pub async fn handle_screen_input(
    policy: &MachinePolicy,
    stream_id: u64,
    req: ScreenInputRequest,
) -> UnaryResponse {
    match screen_input_inner(policy, req).await {
        Ok(()) => UnaryResponse {
            stream_id,
            result: Some(unary_response::Result::EmptyOk(Empty {})),
        },
        Err(err) => UnaryResponse {
            stream_id,
            result: Some(unary_response::Result::Error(err)),
        },
    }
}

async fn screen_info_inner(policy: &MachinePolicy) -> Result<ScreenInfoResponse, RpcError> {
    if !policy.screen.enabled {
        return Err(rpc_err(
            403,
            "screen_disabled",
            "screen access is disabled in machine.toml".to_owned(),
        ));
    }
    let pw = vnc_password(policy);
    if matches!(
        policy.screen.backend,
        ScreenBackend::Vnc | ScreenBackend::Auto
    ) {
        if let Ok(info) = probe_rfb_info(&policy.screen.vnc_addr, pw.as_deref()).await {
            return Ok(ScreenInfoResponse {
                width: info.width,
                height: info.height,
                backend: "vnc".to_owned(),
                control_enabled: policy.screen.allow_control,
            });
        }
        if policy.screen.backend == ScreenBackend::Vnc {
            return Err(rpc_err(
                503,
                "vnc_unavailable",
                format!("cannot reach VNC server at {}", policy.screen.vnc_addr),
            ));
        }
    }

    let (w, h, _) =
        capture_native_tool_rgba().map_err(|e| rpc_err(503, "screen_unavailable", e))?;
    Ok(ScreenInfoResponse {
        width: w,
        height: h,
        backend: "native_tools".to_owned(),
        control_enabled: policy.screen.allow_control,
    })
}

async fn screen_shot_inner(
    policy: &MachinePolicy,
    req: ScreenShotRequest,
) -> Result<ScreenShotResponse, RpcError> {
    if !policy.screen.enabled {
        return Err(rpc_err(
            403,
            "screen_disabled",
            "screen access is disabled in machine.toml".to_owned(),
        ));
    }
    let pw = vnc_password(policy);
    let (screen_w, screen_h, rgba) = match policy.screen.backend {
        ScreenBackend::Vnc => capture_rfb_rgba(&policy.screen.vnc_addr, pw.as_deref())
            .await
            .map_err(|e| rpc_err(503, "vnc_capture_failed", e))?,
        ScreenBackend::NativeTools => {
            capture_native_tool_rgba().map_err(|e| rpc_err(503, "native_capture_failed", e))?
        }
        ScreenBackend::Auto => {
            match capture_rfb_rgba(&policy.screen.vnc_addr, pw.as_deref()).await {
                Ok(v) => v,
                Err(_) => capture_native_tool_rgba()
                    .map_err(|e| rpc_err(503, "screen_capture_failed", e))?,
            }
        }
    };

    let fmt = if req.format.trim().is_empty() {
        "png"
    } else {
        req.format.trim()
    };
    let quality = if req.quality == 0 { 80 } else { req.quality };
    let (data, content_type, image_width, image_height) =
        encode_rgba_screenshot(screen_w, screen_h, rgba, fmt, quality, req.max_width)
            .map_err(|e| rpc_err(500, "encode_failed", e))?;

    Ok(ScreenShotResponse {
        data,
        content_type,
        screen_width: screen_w,
        screen_height: screen_h,
        image_width,
        image_height,
    })
}

async fn screen_input_inner(
    policy: &MachinePolicy,
    req: ScreenInputRequest,
) -> Result<(), RpcError> {
    if !policy.screen.enabled {
        return Err(rpc_err(
            403,
            "screen_disabled",
            "screen access is disabled in machine.toml".to_owned(),
        ));
    }
    if !policy.screen.allow_control {
        return Err(rpc_err(
            403,
            "screen_control_disabled",
            "screen.allow_control is false in machine.toml".to_owned(),
        ));
    }
    let pw = vnc_password(policy);
    match policy.screen.backend {
        ScreenBackend::Vnc => send_rfb_input(&policy.screen.vnc_addr, pw.as_deref(), &req)
            .await
            .map_err(|e| rpc_err(503, "vnc_input_failed", e)),
        ScreenBackend::NativeTools => {
            send_native_tool_input(&req).map_err(|e| rpc_err(503, "native_input_failed", e))
        }
        ScreenBackend::Auto => {
            match send_rfb_input(&policy.screen.vnc_addr, pw.as_deref(), &req).await {
                Ok(()) => Ok(()),
                Err(_) => {
                    send_native_tool_input(&req).map_err(|e| rpc_err(503, "screen_input_failed", e))
                }
            }
        }
    }
}

pub fn probe_screen_warnings(policy: &MachinePolicy) -> Vec<String> {
    if !policy.screen.enabled {
        return Vec::new();
    }
    let mut warnings = Vec::new();
    let vnc_ok = std::net::TcpStream::connect(&policy.screen.vnc_addr).is_ok();
    if matches!(
        policy.screen.backend,
        ScreenBackend::Vnc | ScreenBackend::Auto
    ) && !vnc_ok
    {
        warnings.push(format!(
            "screen VNC server not reachable at {} (start wayvnc, x11vnc, tigervnc, or macOS Screen Sharing)",
            policy.screen.vnc_addr
        ));
    }
    #[cfg(target_os = "macos")]
    {
        warnings.push(
            "macOS screen capture and input require Privacy -> Screen Recording and Accessibility permissions for brevity"
                .to_owned(),
        );
    }
    warnings
}

fn vnc_password(policy: &MachinePolicy) -> Option<String> {
    if policy.screen.vnc_password_env.trim().is_empty() {
        return None;
    }
    std::env::var(policy.screen.vnc_password_env.trim())
        .ok()
        .filter(|s| !s.is_empty())
}

fn capture_native_tool_rgba() -> Result<(u32, u32, Vec<u8>), String> {
    let tmp = std::env::temp_dir().join(format!("brevity_shot_{}.png", std::process::id()));
    let tmp_str = tmp.to_string_lossy().into_owned();

    #[cfg(target_os = "macos")]
    let status = Command::new("screencapture")
        .args(["-x", "-t", "png", &tmp_str])
        .status();

    #[cfg(not(target_os = "macos"))]
    let status = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        Command::new("grim").arg(&tmp_str).status()
    } else {
        Command::new("scrot")
            .args(["-o", &tmp_str])
            .status()
            .or_else(|_| {
                Command::new("import")
                    .args(["-window", "root", &tmp_str])
                    .status()
            })
    };

    let ok = status
        .map_err(|e| format!("no screenshot utility available: {e}"))?
        .success();
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        return Err("screenshot utility exited with non-zero status".to_owned());
    }
    let bytes = std::fs::read(&tmp).map_err(|e| format!("read screenshot failed: {e}"))?;
    let _ = std::fs::remove_file(&tmp);
    let dyn_img = image::load_from_memory(&bytes).map_err(|e| format!("decode png failed: {e}"))?;
    let (w, h) = dyn_img.dimensions();
    Ok((w, h, dyn_img.to_rgba8().into_raw()))
}

fn send_native_tool_input(req: &ScreenInputRequest) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        match req.action.as_str() {
            "click" => run_cmd("cliclick", &[&format!("c:{},{}", req.x, req.y)]),
            "move" => run_cmd("cliclick", &[&format!("m:{},{}", req.x, req.y)]),
            "type" => run_cmd("cliclick", &[&format!("t:{}", req.text)]),
            _ => Err("install VNC or cliclick for full macOS input actions".to_owned()),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            match req.action.as_str() {
                "type" => run_cmd("wtype", &[&req.text]),
                "click" => run_cmd("ydotool", &["click", "0xC0"]),
                _ => Err("start wayvnc for full Wayland screen input".to_owned()),
            }
        } else {
            let xs = req.x.to_string();
            let ys = req.y.to_string();
            match req.action.as_str() {
                "move" => run_cmd("xdotool", &["mousemove", &xs, &ys]),
                "click" => run_cmd("xdotool", &["mousemove", &xs, &ys, "click", "1"]),
                "type" => run_cmd("xdotool", &["type", "--", &req.text]),
                "key" => {
                    let combo = req.keys.join("+");
                    run_cmd("xdotool", &["key", &combo])
                }
                _ => Err("unsupported xdotool action".to_owned()),
            }
        }
    }
}

fn run_cmd(bin: &str, args: &[&str]) -> Result<(), String> {
    let status = Command::new(bin)
        .args(args)
        .status()
        .map_err(|e| format!("{bin} not available: {e}"))?;
    if !status.success() {
        return Err(format!("{bin} exited with non-zero status"));
    }
    Ok(())
}

fn rpc_err(status_code: u32, code: &str, message: String) -> RpcError {
    RpcError {
        status_code,
        code: code.to_owned(),
        errno: 0,
        message,
    }
}
