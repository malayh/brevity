use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

#[cfg(target_os = "linux")]
pub fn install_service(config_path: &Path) -> Result<Value> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    let unit_dir = home.join(".config").join("systemd").join("user");
    fs::create_dir_all(&unit_dir)?;
    let unit_path = unit_dir.join("brevity-machine.service");
    let exe = std::env::current_exe()?;
    let cfg_abs = fs::canonicalize(config_path).unwrap_or_else(|_| config_path.to_path_buf());

    let content = format!(
        "[Unit]\nDescription=Brevity Machine Daemon\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nType=simple\nExecStart={} machine daemon --machine-config {}\nExecReload=/bin/kill -HUP $MAINPID\nRestart=always\nRestartSec=3\n\n[Install]\nWantedBy=default.target\n",
        exe.display(),
        cfg_abs.display()
    );
    fs::write(&unit_path, content)?;

    let mut warning = None;
    let reload = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .output();
    match reload {
        Ok(out) if out.status.success() => {
            let enable = Command::new("systemctl")
                .args(["--user", "enable", "--now", "brevity-machine.service"])
                .output();
            if let Ok(en) = enable {
                if !en.status.success() {
                    warning = Some(String::from_utf8_lossy(&en.stderr).trim().to_owned());
                }
            }
        }
        Ok(out) => {
            warning = Some(String::from_utf8_lossy(&out.stderr).trim().to_owned());
        }
        Err(err) => {
            warning = Some(format!("systemctl not executed: {err}"));
        }
    }

    let linger_hint = std::env::var("USER").ok().and_then(|user| {
        let out = Command::new("loginctl")
            .args(["show-user", &user, "-p", "Linger"])
            .output()
            .ok()?;
        if out.status.success() && String::from_utf8_lossy(&out.stdout).contains("Linger=no") {
            Some("run `loginctl enable-linger` to start the daemon at boot before login".to_owned())
        } else {
            None
        }
    });

    Ok(json!({
        "installed": true,
        "platform": "linux-systemd-user",
        "service_file": unit_path.display().to_string(),
        "warning": warning,
        "linger_hint": linger_hint,
    }))
}

#[cfg(target_os = "linux")]
pub fn uninstall_service() -> Result<Value> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    let unit_path = home
        .join(".config")
        .join("systemd")
        .join("user")
        .join("brevity-machine.service");
    let _ = Command::new("systemctl")
        .args(["--user", "disable", "--now", "brevity-machine.service"])
        .output();
    if unit_path.exists() {
        fs::remove_file(&unit_path)?;
    }
    let _ = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .output();
    Ok(json!({
        "uninstalled": true,
        "service_file": unit_path.display().to_string(),
    }))
}

#[cfg(target_os = "macos")]
pub fn install_service(config_path: &Path) -> Result<Value> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    let agents_dir = home.join("Library").join("LaunchAgents");
    fs::create_dir_all(&agents_dir)?;
    let plist_path = agents_dir.join("dev.brevity.machine.plist");
    let exe = std::env::current_exe()?;
    let cfg_abs = fs::canonicalize(config_path).unwrap_or_else(|_| config_path.to_path_buf());
    let log_dir = home.join(".brevity");
    fs::create_dir_all(&log_dir)?;

    let content = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>Label</key><string>dev.brevity.machine</string>\n  <key>ProgramArguments</key>\n  <array>\n    <string>{}</string>\n    <string>machine</string>\n    <string>daemon</string>\n    <string>--machine-config</string>\n    <string>{}</string>\n  </array>\n  <key>RunAtLoad</key><true/>\n  <key>KeepAlive</key><true/>\n  <key>StandardOutPath</key><string>{}</string>\n  <key>StandardErrorPath</key><string>{}</string>\n</dict>\n</plist>\n",
        exe.display(),
        cfg_abs.display(),
        log_dir.join("machine.out.log").display(),
        log_dir.join("machine.err.log").display(),
    );
    fs::write(&plist_path, content)?;

    let uid = unsafe { libc::getuid() };
    let target = format!("gui/{uid}");
    let mut warning = None;
    let _ = Command::new("launchctl")
        .args(["bootout", &target, &plist_path.display().to_string()])
        .output();
    match Command::new("launchctl")
        .args(["bootstrap", &target, &plist_path.display().to_string()])
        .output()
    {
        Ok(out) if !out.status.success() => {
            warning = Some(String::from_utf8_lossy(&out.stderr).trim().to_owned());
        }
        Err(err) => {
            warning = Some(format!("launchctl not executed: {err}"));
        }
        _ => {}
    }

    Ok(json!({
        "installed": true,
        "platform": "macos-launchagent",
        "service_file": plist_path.display().to_string(),
        "warning": warning,
    }))
}

#[cfg(target_os = "macos")]
pub fn uninstall_service() -> Result<Value> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    let plist_path = home
        .join("Library")
        .join("LaunchAgents")
        .join("dev.brevity.machine.plist");
    let uid = unsafe { libc::getuid() };
    let target = format!("gui/{uid}");
    let _ = Command::new("launchctl")
        .args(["bootout", &target, &plist_path.display().to_string()])
        .output();
    if plist_path.exists() {
        fs::remove_file(&plist_path)?;
    }
    Ok(json!({
        "uninstalled": true,
        "service_file": plist_path.display().to_string(),
    }))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn install_service(_config_path: &Path) -> Result<Value> {
    Err(anyhow!(
        "service installation is supported on Linux and macOS only"
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn uninstall_service() -> Result<Value> {
    Err(anyhow!(
        "service installation is supported on Linux and macOS only"
    ))
}
