use std::io::Write;
use std::process::{Command, Stdio};

use brevity_core::machine_config::MachinePolicy;
use brevity_proto::fs::Empty;
use brevity_proto::machine::{
    unary_response, ClipboardGetResponse, ClipboardSetRequest, RpcError, UnaryResponse,
};

const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024;

pub fn handle_clipboard_get(policy: &MachinePolicy, stream_id: u64) -> UnaryResponse {
    match get_inner(policy) {
        Ok(text) => UnaryResponse {
            stream_id,
            result: Some(unary_response::Result::ClipboardReply(
                ClipboardGetResponse { text },
            )),
        },
        Err(err) => UnaryResponse {
            stream_id,
            result: Some(unary_response::Result::Error(err)),
        },
    }
}

pub fn handle_clipboard_set(
    policy: &MachinePolicy,
    stream_id: u64,
    req: ClipboardSetRequest,
) -> UnaryResponse {
    match set_inner(policy, &req.text) {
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

fn get_inner(policy: &MachinePolicy) -> Result<String, RpcError> {
    if !policy.clipboard.enabled {
        return Err(rpc_err(
            403,
            "clipboard_disabled",
            "clipboard is disabled in machine.toml".to_owned(),
        ));
    }
    #[cfg(target_os = "macos")]
    let out = Command::new("pbpaste").output();

    #[cfg(not(target_os = "macos"))]
    let out = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        Command::new("wl-paste").arg("--no-newline").output()
    } else {
        Command::new("xclip")
            .args(["-o", "-selection", "clipboard"])
            .output()
            .or_else(|_| {
                Command::new("xsel")
                    .args(["--clipboard", "--output"])
                    .output()
            })
    };

    let output = out.map_err(|e| {
        rpc_err(
            503,
            "clipboard_unavailable",
            format!("clipboard utility unavailable: {e}"),
        )
    })?;
    if !output.status.success() {
        return Err(rpc_err(
            503,
            "clipboard_unavailable",
            "clipboard read command failed".to_owned(),
        ));
    }
    let slice = if output.stdout.len() > MAX_CLIPBOARD_BYTES {
        &output.stdout[..MAX_CLIPBOARD_BYTES]
    } else {
        &output.stdout
    };
    Ok(String::from_utf8_lossy(slice).into_owned())
}

fn set_inner(policy: &MachinePolicy, text: &str) -> Result<(), RpcError> {
    if !policy.clipboard.enabled {
        return Err(rpc_err(
            403,
            "clipboard_disabled",
            "clipboard is disabled in machine.toml".to_owned(),
        ));
    }
    if !policy.clipboard.allow_write {
        return Err(rpc_err(
            403,
            "clipboard_read_only",
            "clipboard.allow_write is false in machine.toml".to_owned(),
        ));
    }
    if text.len() > MAX_CLIPBOARD_BYTES {
        return Err(rpc_err(
            400,
            "clipboard_too_large",
            "clipboard payload exceeds 1 MiB".to_owned(),
        ));
    }

    #[cfg(target_os = "macos")]
    let spawn_res = Command::new("pbcopy").stdin(Stdio::piped()).spawn();

    #[cfg(not(target_os = "macos"))]
    let spawn_res = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        Command::new("wl-copy").stdin(Stdio::piped()).spawn()
    } else {
        Command::new("xclip")
            .args(["-i", "-selection", "clipboard"])
            .stdin(Stdio::piped())
            .spawn()
            .or_else(|_| {
                Command::new("xsel")
                    .args(["--clipboard", "--input"])
                    .stdin(Stdio::piped())
                    .spawn()
            })
    };

    let mut child = spawn_res.map_err(|e| {
        rpc_err(
            503,
            "clipboard_unavailable",
            format!("clipboard utility unavailable: {e}"),
        )
    })?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| rpc_err(500, "clipboard_write_failed", e.to_string()))?;
    }
    let status = child
        .wait()
        .map_err(|e| rpc_err(500, "clipboard_write_failed", e.to_string()))?;
    if !status.success() {
        return Err(rpc_err(
            503,
            "clipboard_unavailable",
            "clipboard write command failed".to_owned(),
        ));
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
