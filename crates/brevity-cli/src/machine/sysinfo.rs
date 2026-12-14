use std::process::Command;

use serde_json::{json, Value};

use crate::machine::browser_bridge::BrowserSnapshot;

pub fn local_hostname() -> String {
    let mut buf = [0u8; 256];
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if rc == 0 {
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        if let Ok(s) = std::str::from_utf8(&buf[..end]) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    "unknown".to_owned()
}

pub fn collect_system_info() -> Value {
    collect_system_info_with_browsers(&[])
}

pub fn collect_system_info_with_browsers(browsers: &[BrowserSnapshot]) -> Value {
    let cpu_cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let memory_mb = detect_memory_mb();
    let gpus = detect_gpus();
    let browsers_json: Vec<Value> = browsers
        .iter()
        .map(|b| {
            json!({
                "id": b.id,
                "label": b.label,
                "browser": b.browser,
                "mode": b.mode,
                "is_default": b.is_default,
                "paused": b.paused,
                "attached_tabs": b.attached_tabs,
                "humanize": b.humanize,
                "dedicated_window": b.dedicated_window,
                "show_cursor": b.show_cursor,
            })
        })
        .collect();
    json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "hostname": local_hostname(),
        "cpu_cores": cpu_cores,
        "memory_mb": memory_mb,
        "gpus": gpus,
        "browsers": browsers_json,
    })
}

#[cfg(target_os = "linux")]
fn detect_memory_mb() -> Option<u64> {
    let raw = std::fs::read_to_string("/proc/meminfo").ok()?;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb / 1024);
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn detect_memory_mb() -> Option<u64> {
    let out = Command::new("sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let bytes: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
    Some(bytes / (1024 * 1024))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn detect_memory_mb() -> Option<u64> {
    None
}

fn detect_gpus() -> Vec<String> {
    let Ok(out) = Command::new("nvidia-smi")
        .args(["--query-gpu=name", "--format=csv,noheader"])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}
