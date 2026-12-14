use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::machine::browser_bridge::{bridge_socket_path, query_local_status};

pub const BREVITY_EXTENSION_ID: &str = "dmjeidhnhenkekommnaabmbhamljembi";
pub const NATIVE_HOST_NAME: &str = "dev.brevity.browser";

const EXT_FILES: &[(&str, &[u8])] = &[
    (
        "manifest.json",
        include_bytes!("../../../../extension/manifest.json"),
    ),
    (
        "background.js",
        include_bytes!("../../../../extension/background.js"),
    ),
    (
        "humanize.js",
        include_bytes!("../../../../extension/humanize.js"),
    ),
    (
        "cursor.js",
        include_bytes!("../../../../extension/cursor.js"),
    ),
    (
        "read_page.js",
        include_bytes!("../../../../extension/read_page.js"),
    ),
    (
        "popup.html",
        include_bytes!("../../../../extension/popup.html"),
    ),
    ("popup.js", include_bytes!("../../../../extension/popup.js")),
    (
        "popup.css",
        include_bytes!("../../../../extension/popup.css"),
    ),
    (
        "icon-16.png",
        include_bytes!("../../../../extension/icon-16.png"),
    ),
    (
        "icon-48.png",
        include_bytes!("../../../../extension/icon-48.png"),
    ),
    (
        "icon-128.png",
        include_bytes!("../../../../extension/icon-128.png"),
    ),
];

pub fn derive_extension_id(key_b64: &str) -> Result<String> {
    let der = B64.decode(key_b64.trim().as_bytes())?;
    let digest = Sha256::digest(&der);
    let mut out = String::with_capacity(32);
    for byte in &digest[..16] {
        out.push((b'a' + (byte >> 4)) as char);
        out.push((b'a' + (byte & 0x0f)) as char);
    }
    Ok(out)
}

pub fn default_extension_dir() -> Result<PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    Ok(home.join(".brevity").join("extension"))
}

pub fn default_wrapper_path() -> Result<PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    Ok(home.join(".brevity").join("bin").join("brevity-browser-host"))
}

pub fn candidate_native_host_dirs() -> Result<Vec<(String, PathBuf, PathBuf)>> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    let mut dirs_list = Vec::new();
    #[cfg(target_os = "macos")]
    {
        let base = home.join("Library").join("Application Support");
        for (name, rel) in [
            ("brave", "BraveSoftware/Brave-Browser"),
            ("chrome", "Google/Chrome"),
            ("chromium", "Chromium"),
            ("edge", "Microsoft Edge"),
            ("vivaldi", "Vivaldi"),
        ] {
            let parent = base.join(rel);
            dirs_list.push((
                name.to_owned(),
                parent.clone(),
                parent.join("NativeMessagingHosts"),
            ));
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let base = dirs::config_dir().unwrap_or_else(|| home.join(".config"));
        for (name, rel) in [
            ("brave", "BraveSoftware/Brave-Browser"),
            ("chrome", "google-chrome"),
            ("chrome-beta", "google-chrome-beta"),
            ("chromium", "chromium"),
            ("edge", "microsoft-edge"),
            ("vivaldi", "vivaldi"),
        ] {
            let parent = base.join(rel);
            dirs_list.push((
                name.to_owned(),
                parent.clone(),
                parent.join("NativeMessagingHosts"),
            ));
        }
    }
    Ok(dirs_list)
}

pub fn install(ext_dir_override: Option<PathBuf>, browser_dirs: Vec<PathBuf>) -> Result<Value> {
    let ext_dir = match ext_dir_override {
        Some(p) => p,
        None => default_extension_dir()?,
    };
    fs::create_dir_all(&ext_dir)?;
    for (name, bytes) in EXT_FILES {
        fs::write(ext_dir.join(name), bytes)?;
    }

    let wrapper = default_wrapper_path()?;
    if let Some(parent) = wrapper.parent() {
        fs::create_dir_all(parent)?;
    }
    let exe = std::env::current_exe()?;
    let escaped_exe = exe.display().to_string().replace('"', "\\\"");
    let wrapper_content = format!("#!/bin/sh\nexec \"{escaped_exe}\" machine browser-host\n");
    fs::write(&wrapper, wrapper_content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755))?;
    }

    let manifest = json!({
        "name": NATIVE_HOST_NAME,
        "description": "Brevity Browser Bridge",
        "path": wrapper.display().to_string(),
        "type": "stdio",
        "allowed_origins": [
            format!("chrome-extension://{BREVITY_EXTENSION_ID}/")
        ],
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;

    let targets: Vec<PathBuf> = if !browser_dirs.is_empty() {
        browser_dirs
    } else {
        candidate_native_host_dirs()?
            .into_iter()
            .filter(|(_, parent, _)| parent.exists())
            .map(|(_, _, nmh)| nmh)
            .collect()
    };

    let mut installed_manifests = Vec::new();
    for dir in targets {
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{NATIVE_HOST_NAME}.json"));
        fs::write(&path, &manifest_bytes)?;
        installed_manifests.push(path.display().to_string());
    }

    let mut warnings = Vec::new();
    if installed_manifests.is_empty() {
        warnings.push(
            "no Chromium browser config directory detected; pass --browser-dir <NativeMessagingHosts>"
                .to_owned(),
        );
    }

    Ok(json!({
        "status": "installed",
        "extension_id": BREVITY_EXTENSION_ID,
        "extension_dir": ext_dir.display().to_string(),
        "native_host": NATIVE_HOST_NAME,
        "wrapper": wrapper.display().to_string(),
        "manifests": installed_manifests,
        "warnings": warnings,
        "next_steps": [
            "Open brave://extensions (or chrome://extensions)",
            "Enable Developer mode",
            format!("Click Load unpacked and select {}", ext_dir.display()),
        ],
    }))
}

pub fn uninstall(ext_dir_override: Option<PathBuf>, browser_dirs: Vec<PathBuf>) -> Result<Value> {
    let ext_dir = match ext_dir_override {
        Some(p) => p,
        None => default_extension_dir()?,
    };
    let mut removed = Vec::new();

    if ext_dir.exists() {
        fs::remove_dir_all(&ext_dir)?;
        removed.push(ext_dir.display().to_string());
    }

    let wrapper = default_wrapper_path()?;
    if wrapper.exists() {
        fs::remove_file(&wrapper)?;
        removed.push(wrapper.display().to_string());
    }

    let target_dirs: Vec<PathBuf> = if !browser_dirs.is_empty() {
        browser_dirs
    } else {
        candidate_native_host_dirs()?
            .into_iter()
            .map(|(_, _, nmh)| nmh)
            .collect()
    };
    for dir in target_dirs {
        let path = dir.join(format!("{NATIVE_HOST_NAME}.json"));
        if path.exists() {
            fs::remove_file(&path)?;
            removed.push(path.display().to_string());
        }
    }

    Ok(json!({
        "status": "uninstalled",
        "removed": removed,
    }))
}

pub async fn status(ext_dir_override: Option<PathBuf>) -> Result<Value> {
    let ext_dir = match ext_dir_override {
        Some(p) => p,
        None => default_extension_dir()?,
    };
    let ext_installed = ext_dir.join("manifest.json").is_file();
    let wrapper = default_wrapper_path()?;
    let wrapper_installed = wrapper.is_file();

    let manifests: Vec<String> = candidate_native_host_dirs()?
        .into_iter()
        .map(|(_, _, nmh)| nmh.join(format!("{NATIVE_HOST_NAME}.json")))
        .filter(|p| p.is_file())
        .map(|p| p.display().to_string())
        .collect();

    let sock = bridge_socket_path()?;
    let (daemon_running, machine_slug, browsers) = query_bridge_info(&sock).await;

    Ok(json!({
        "extension_id": BREVITY_EXTENSION_ID,
        "extension_dir": ext_dir.display().to_string(),
        "extension_installed": ext_installed,
        "wrapper": wrapper.display().to_string(),
        "wrapper_installed": wrapper_installed,
        "manifests": manifests,
        "bridge_socket": sock.display().to_string(),
        "daemon_running": daemon_running,
        "machine_slug": machine_slug,
        "browsers": browsers,
    }))
}

async fn query_bridge_info(sock: &Path) -> (bool, Option<String>, Value) {
    #[cfg(unix)]
    {
        match query_local_status(sock).await {
            Ok(val) => {
                let slug = val
                    .get("machine_slug")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let browsers = val.get("browsers").cloned().unwrap_or_else(|| json!([]));
                (true, slug, browsers)
            }
            Err(_) => (false, None, json!([])),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = sock;
        (false, None, json!([]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_key_derives_fixed_extension_id() {
        let manifest_raw = EXT_FILES
            .iter()
            .find(|(name, _)| *name == "manifest.json")
            .unwrap()
            .1;
        let parsed: Value = serde_json::from_slice(manifest_raw).unwrap();
        let key = parsed["key"].as_str().unwrap();
        let derived = derive_extension_id(key).unwrap();
        assert_eq!(derived, BREVITY_EXTENSION_ID);
    }

    #[test]
    fn embedded_extension_files_include_humanize_assets() {
        let names: Vec<&str> = EXT_FILES.iter().map(|(name, _)| *name).collect();
        for required in [
            "manifest.json",
            "background.js",
            "humanize.js",
            "cursor.js",
            "read_page.js",
            "popup.html",
            "popup.js",
            "popup.css",
        ] {
            assert!(
                names.contains(&required),
                "missing embedded extension asset {required}"
            );
        }
    }
}
