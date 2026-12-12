use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::auth::AppScope;
use crate::error::BrevityError;
use crate::ids::{AppSlug, MachineSlug, MachineTag, ServiceName};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachinePreset {
    #[default]
    None,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserMode {
    #[default]
    Auto,
    Extension,
    Attach,
    Launch,
    AttachOrLaunch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenBackend {
    #[default]
    Vnc,
    NativeTools,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceProtocol {
    #[default]
    Tcp,
    Unix,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsRootConfig {
    pub name: String,
    pub path: PathBuf,
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetServiceConfig {
    pub name: String,
    pub target: String,
    pub protocol: ServiceProtocol,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachinePolicy {
    pub name: MachineSlug,
    pub api_url: String,
    pub grpc_url: String,
    pub credentials_file: PathBuf,
    pub apps: AppScope,
    pub tags: Vec<MachineTag>,
    pub ephemeral: bool,
    pub ephemeral_grace_secs: i32,
    pub preset: MachinePreset,
    pub fs: ResolvedFsPolicy,
    pub exec: ResolvedExecPolicy,
    pub net: ResolvedNetPolicy,
    pub browser: ResolvedBrowserPolicy,
    pub screen: ResolvedScreenPolicy,
    pub clipboard: ResolvedClipboardPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedFsPolicy {
    pub enabled: bool,
    pub read_only: bool,
    pub roots: Vec<FsRootConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedExecPolicy {
    pub enabled: bool,
    pub shell: String,
    pub default_cwd: PathBuf,
    pub timeout_secs: u64,
    pub max_concurrent: usize,
    pub allow_pty: bool,
    pub allowed_prefixes: Vec<String>,
    pub denied_env: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedNetPolicy {
    pub enabled: bool,
    pub allow_arbitrary_loopback: bool,
    pub allowed_ports: Vec<u16>,
    pub services: Vec<NetServiceConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedBrowserPolicy {
    pub enabled: bool,
    pub mode: BrowserMode,
    pub cdp_port: u16,
    pub binary: String,
    pub profile_dir: PathBuf,
    pub headless: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedScreenPolicy {
    pub enabled: bool,
    pub allow_control: bool,
    pub backend: ScreenBackend,
    pub vnc_addr: String,
    pub vnc_password_env: String,
    pub screenshot_fallback: String,
    pub input_fallback: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedClipboardPolicy {
    pub enabled: bool,
    pub allow_write: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvertisedFsRoot {
    pub name: String,
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvertisedService {
    pub name: String,
    pub protocol: String,
    pub builtin: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMachineFile {
    version: u32,
    machine: RawMachineSection,
    fs: Option<RawFsSection>,
    exec: Option<RawExecSection>,
    net: Option<RawNetSection>,
    browser: Option<RawBrowserSection>,
    screen: Option<RawScreenSection>,
    clipboard: Option<RawClipboardSection>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMachineSection {
    name: String,
    #[serde(default = "default_api_url")]
    api_url: String,
    #[serde(default = "default_grpc_url")]
    grpc_url: String,
    credentials_file: Option<String>,
    #[serde(default = "default_apps")]
    apps: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    ephemeral: bool,
    #[serde(default = "default_grace_secs")]
    ephemeral_grace_secs: i32,
    #[serde(default)]
    preset: MachinePreset,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFsSection {
    enabled: Option<bool>,
    read_only: Option<bool>,
    #[serde(default)]
    roots: Vec<RawFsRoot>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFsRoot {
    name: String,
    path: String,
    #[serde(default)]
    read_only: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExecSection {
    enabled: Option<bool>,
    shell: Option<String>,
    default_cwd: Option<String>,
    timeout_secs: Option<u64>,
    max_concurrent: Option<usize>,
    allow_pty: Option<bool>,
    allowed_prefixes: Option<Vec<String>>,
    denied_env: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNetSection {
    enabled: Option<bool>,
    allow_arbitrary_loopback: Option<bool>,
    allowed_ports: Option<Vec<u16>>,
    #[serde(default)]
    services: Vec<RawNetService>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNetService {
    name: String,
    target: String,
    #[serde(default)]
    protocol: ServiceProtocol,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBrowserSection {
    enabled: Option<bool>,
    mode: Option<BrowserMode>,
    cdp_port: Option<u16>,
    binary: Option<String>,
    profile_dir: Option<String>,
    headless: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawScreenSection {
    enabled: Option<bool>,
    allow_control: Option<bool>,
    backend: Option<ScreenBackend>,
    vnc_addr: Option<String>,
    vnc_password_env: Option<String>,
    screenshot_fallback: Option<String>,
    input_fallback: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawClipboardSection {
    enabled: Option<bool>,
    allow_write: Option<bool>,
}

fn default_api_url() -> String {
    "http://127.0.0.1:8080".to_owned()
}

fn default_grpc_url() -> String {
    "http://127.0.0.1:50051".to_owned()
}

fn default_apps() -> Vec<String> {
    vec!["*".to_owned()]
}

fn default_grace_secs() -> i32 {
    60
}

fn default_denied_env() -> Vec<String> {
    vec![
        "AWS_SECRET_ACCESS_KEY".to_owned(),
        "BREVITY_ROOT_KEY".to_owned(),
        "BREVITY_MASTER_KEY".to_owned(),
    ]
}

pub fn expand_tilde(raw: &str, home: &Path) -> PathBuf {
    if raw == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

impl MachinePolicy {
    pub fn parse_toml(raw: &str, home: &Path, config_dir: &Path) -> Result<Self, BrevityError> {
        let parsed: RawMachineFile = toml::from_str(raw)
            .map_err(|e| BrevityError::Validation(format!("invalid machine.toml: {e}")))?;
        if parsed.version != 1 {
            return Err(BrevityError::Validation(format!(
                "unsupported machine.toml version {}, expected 1",
                parsed.version
            )));
        }
        let m = parsed.machine;
        let name = MachineSlug::parse(m.name.trim())?;
        let api_url = m.api_url.trim().trim_end_matches('/').to_owned();
        if !(api_url.starts_with("http://") || api_url.starts_with("https://")) {
            return Err(BrevityError::Validation(format!(
                "invalid machine.api_url '{api_url}'"
            )));
        }
        let grpc_url = m.grpc_url.trim().trim_end_matches('/').to_owned();
        if !(grpc_url.starts_with("http://") || grpc_url.starts_with("https://")) {
            return Err(BrevityError::Validation(format!(
                "invalid machine.grpc_url '{grpc_url}'"
            )));
        }
        if !(0..=3600).contains(&m.ephemeral_grace_secs) {
            return Err(BrevityError::Validation(
                "machine.ephemeral_grace_secs must be between 0 and 3600".to_owned(),
            ));
        }

        let apps = parse_apps_list(&m.apps)?;
        let tags = parse_tags_list(&m.tags)?;
        let credentials_file = match m.credentials_file.as_deref().map(str::trim) {
            Some(s) if !s.is_empty() => expand_tilde(s, home),
            _ => config_dir.join("machine-credentials.toml"),
        };

        let is_full = m.preset == MachinePreset::Full;

        let fs = resolve_fs(parsed.fs, is_full, home)?;
        let exec = resolve_exec(parsed.exec, is_full, home)?;
        let net = resolve_net(parsed.net, is_full)?;
        let browser = resolve_browser(parsed.browser, is_full, home)?;
        let screen = resolve_screen(parsed.screen, is_full)?;
        let clipboard = resolve_clipboard(parsed.clipboard, is_full);

        Ok(Self {
            name,
            api_url,
            grpc_url,
            credentials_file,
            apps,
            tags,
            ephemeral: m.ephemeral,
            ephemeral_grace_secs: m.ephemeral_grace_secs,
            preset: m.preset,
            fs,
            exec,
            net,
            browser,
            screen,
            clipboard,
        })
    }

    pub fn offered_capabilities(&self) -> Vec<String> {
        let mut caps = vec!["machine:read".to_owned()];
        if self.fs.enabled {
            caps.push("machine:fs:read".to_owned());
            let any_rw = !self.fs.read_only && self.fs.roots.iter().any(|r| !r.read_only);
            if any_rw {
                caps.push("machine:fs:write".to_owned());
            }
        }
        if self.exec.enabled {
            caps.push("machine:exec".to_owned());
        }
        if self.net.enabled || self.browser.enabled {
            caps.push("machine:tunnel".to_owned());
        }
        if self.screen.enabled {
            caps.push("machine:screen:read".to_owned());
            if self.screen.allow_control {
                caps.push("machine:screen:control".to_owned());
            }
        }
        if self.clipboard.enabled {
            caps.push("machine:clipboard".to_owned());
        }
        caps
    }

    pub fn advertised_fs_roots(&self) -> Vec<AdvertisedFsRoot> {
        if !self.fs.enabled {
            return Vec::new();
        }
        self.fs
            .roots
            .iter()
            .map(|r| AdvertisedFsRoot {
                name: r.name.clone(),
                read_only: self.fs.read_only || r.read_only,
            })
            .collect()
    }

    pub fn advertised_services(&self) -> Vec<AdvertisedService> {
        let mut out = Vec::new();
        if self.net.enabled {
            for svc in &self.net.services {
                out.push(AdvertisedService {
                    name: svc.name.clone(),
                    protocol: match svc.protocol {
                        ServiceProtocol::Tcp => "tcp".to_owned(),
                        ServiceProtocol::Unix => "unix".to_owned(),
                    },
                    builtin: false,
                });
            }
        }
        if self.browser.enabled {
            out.push(AdvertisedService {
                name: "cdp".to_owned(),
                protocol: "tcp".to_owned(),
                builtin: true,
            });
        }
        if self.screen.enabled {
            out.push(AdvertisedService {
                name: "vnc".to_owned(),
                protocol: "tcp".to_owned(),
                builtin: true,
            });
        }
        out
    }

    pub fn default_template(
        name: &MachineSlug,
        api_url: &str,
        grpc_url: &str,
        preset: MachinePreset,
        ephemeral: bool,
    ) -> String {
        let preset_str = match preset {
            MachinePreset::None => "none",
            MachinePreset::Full => "full",
        };
        format!(
            "version = 1\n\n[machine]\nname = \"{name}\"\napi_url = \"{api_url}\"\ngrpc_url = \"{grpc_url}\"\napps = [\"*\"]\ntags = []\nephemeral = {ephemeral}\nephemeral_grace_secs = 60\npreset = \"{preset_str}\"\n"
        )
    }
}

fn parse_apps_list(raw: &[String]) -> Result<AppScope, BrevityError> {
    if raw.is_empty() {
        return Err(BrevityError::Validation(
            "machine.apps must not be empty".to_owned(),
        ));
    }
    let has_star = raw.iter().any(|s| s.trim() == "*");
    if has_star {
        if raw.len() > 1 {
            return Err(BrevityError::Validation(
                "machine.apps cannot mix '*' with explicit app slugs".to_owned(),
            ));
        }
        return Ok(AppScope::All);
    }
    let mut apps = Vec::new();
    for item in raw {
        let slug = AppSlug::parse(item.trim())?;
        if !apps.contains(&slug) {
            apps.push(slug);
        }
    }
    Ok(AppScope::List { apps })
}

fn parse_tags_list(raw: &[String]) -> Result<Vec<MachineTag>, BrevityError> {
    if raw.len() > 16 {
        return Err(BrevityError::Validation(
            "machine.tags allows at most 16 tags".to_owned(),
        ));
    }
    let mut tags = Vec::new();
    for item in raw {
        let tag = MachineTag::parse(item.trim())?;
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    Ok(tags)
}

fn resolve_fs(
    raw: Option<RawFsSection>,
    is_full: bool,
    home: &Path,
) -> Result<ResolvedFsPolicy, BrevityError> {
    let sec = raw.unwrap_or_default();
    let enabled = sec.enabled.unwrap_or(is_full);
    let read_only = sec.read_only.unwrap_or(false);
    let mut roots = Vec::new();
    let mut seen = HashSet::new();
    for r in sec.roots {
        let valid_name = ServiceName::parse(r.name.trim())?;
        if !seen.insert(valid_name.as_str().to_owned()) {
            return Err(BrevityError::Validation(format!(
                "duplicate fs.roots name '{}'",
                valid_name
            )));
        }
        let path_str = r.path.trim();
        if path_str.is_empty() {
            return Err(BrevityError::Validation(format!(
                "fs.roots '{}' path must not be empty",
                valid_name
            )));
        }
        roots.push(FsRootConfig {
            name: valid_name.as_str().to_owned(),
            path: expand_tilde(path_str, home),
            read_only: read_only || r.read_only,
        });
    }
    if enabled && roots.is_empty() {
        if is_full {
            roots.push(FsRootConfig {
                name: "root".to_owned(),
                path: PathBuf::from("/"),
                read_only,
            });
        } else {
            return Err(BrevityError::Validation(
                "fs.enabled = true requires at least one [[fs.roots]] entry".to_owned(),
            ));
        }
    }
    Ok(ResolvedFsPolicy {
        enabled,
        read_only,
        roots,
    })
}

fn resolve_exec(
    raw: Option<RawExecSection>,
    is_full: bool,
    home: &Path,
) -> Result<ResolvedExecPolicy, BrevityError> {
    let sec = raw.unwrap_or_default();
    let enabled = sec.enabled.unwrap_or(is_full);
    let shell = sec.shell.unwrap_or_else(|| "/bin/sh".to_owned());
    let default_cwd = match sec.default_cwd.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => expand_tilde(s, home),
        _ if is_full => PathBuf::from("/"),
        _ => home.to_path_buf(),
    };
    let timeout_secs = sec.timeout_secs.unwrap_or(300);
    if timeout_secs == 0 || timeout_secs > 3600 {
        return Err(BrevityError::Validation(
            "exec.timeout_secs must be between 1 and 3600".to_owned(),
        ));
    }
    let max_concurrent = sec.max_concurrent.unwrap_or(16);
    if max_concurrent == 0 || max_concurrent > 128 {
        return Err(BrevityError::Validation(
            "exec.max_concurrent must be between 1 and 128".to_owned(),
        ));
    }
    Ok(ResolvedExecPolicy {
        enabled,
        shell,
        default_cwd,
        timeout_secs,
        max_concurrent,
        allow_pty: sec.allow_pty.unwrap_or(enabled),
        allowed_prefixes: sec.allowed_prefixes.unwrap_or_default(),
        denied_env: sec.denied_env.unwrap_or_else(default_denied_env),
    })
}

fn resolve_net(
    raw: Option<RawNetSection>,
    is_full: bool,
) -> Result<ResolvedNetPolicy, BrevityError> {
    let sec = raw.unwrap_or_default();
    let enabled = sec.enabled.unwrap_or(is_full);
    let allow_arbitrary_loopback = sec.allow_arbitrary_loopback.unwrap_or(is_full);
    let allowed_ports = sec.allowed_ports.unwrap_or_default();
    let mut services = Vec::new();
    let mut seen = HashSet::new();
    for s in sec.services {
        let name = ServiceName::parse(s.name.trim())?;
        if name.is_reserved() {
            return Err(BrevityError::Validation(format!(
                "net.services name '{}' is reserved for built-in adapters",
                name
            )));
        }
        if !seen.insert(name.as_str().to_owned()) {
            return Err(BrevityError::Validation(format!(
                "duplicate net.services name '{}'",
                name
            )));
        }
        let target = s.target.trim().to_owned();
        match s.protocol {
            ServiceProtocol::Unix => {
                if !target.starts_with("unix://") || target.len() <= "unix://".len() {
                    return Err(BrevityError::Validation(format!(
                        "unix service '{}' target must start with unix://",
                        name
                    )));
                }
            }
            ServiceProtocol::Tcp => {
                if !target.contains(':') {
                    return Err(BrevityError::Validation(format!(
                        "tcp service '{}' target must be host:port",
                        name
                    )));
                }
            }
        }
        services.push(NetServiceConfig {
            name: name.as_str().to_owned(),
            target,
            protocol: s.protocol,
        });
    }
    Ok(ResolvedNetPolicy {
        enabled,
        allow_arbitrary_loopback,
        allowed_ports,
        services,
    })
}

fn resolve_browser(
    raw: Option<RawBrowserSection>,
    is_full: bool,
    home: &Path,
) -> Result<ResolvedBrowserPolicy, BrevityError> {
    let sec = raw.unwrap_or_default();
    let enabled = sec.enabled.unwrap_or(is_full);
    let cdp_port = sec.cdp_port.unwrap_or(9222);
    if cdp_port == 0 {
        return Err(BrevityError::Validation(
            "browser.cdp_port must be > 0".to_owned(),
        ));
    }
    let profile_dir = match sec.profile_dir.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => expand_tilde(s, home),
        _ => home.join(".brevity").join("browser-profile"),
    };
    Ok(ResolvedBrowserPolicy {
        enabled,
        mode: sec.mode.unwrap_or(BrowserMode::Auto),
        cdp_port,
        binary: sec.binary.unwrap_or_else(|| "auto".to_owned()),
        profile_dir,
        headless: sec.headless.unwrap_or(false),
    })
}

fn resolve_screen(
    raw: Option<RawScreenSection>,
    is_full: bool,
) -> Result<ResolvedScreenPolicy, BrevityError> {
    let sec = raw.unwrap_or_default();
    let enabled = sec.enabled.unwrap_or(is_full);
    let vnc_addr = sec
        .vnc_addr
        .unwrap_or_else(|| "127.0.0.1:5900".to_owned())
        .trim()
        .to_owned();
    if !vnc_addr.contains(':') {
        return Err(BrevityError::Validation(format!(
            "invalid screen.vnc_addr '{vnc_addr}'"
        )));
    }
    Ok(ResolvedScreenPolicy {
        enabled,
        allow_control: sec.allow_control.unwrap_or(is_full),
        backend: sec.backend.unwrap_or(ScreenBackend::Vnc),
        vnc_addr,
        vnc_password_env: sec
            .vnc_password_env
            .unwrap_or_else(|| "BREVITY_VNC_PASSWORD".to_owned()),
        screenshot_fallback: sec.screenshot_fallback.unwrap_or_else(|| "auto".to_owned()),
        input_fallback: sec.input_fallback.unwrap_or_else(|| "auto".to_owned()),
    })
}

fn resolve_clipboard(raw: Option<RawClipboardSection>, is_full: bool) -> ResolvedClipboardPolicy {
    let sec = raw.unwrap_or_default();
    ResolvedClipboardPolicy {
        enabled: sec.enabled.unwrap_or(is_full),
        allow_write: sec.allow_write.unwrap_or(is_full),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_deny_and_full_preset_expansion() {
        let home = Path::new("/home/alice");
        let cfg_dir = Path::new("/home/alice/.brevity");
        let minimal = r#"
version = 1
[machine]
name = "alice-pc"
"#;
        let policy = MachinePolicy::parse_toml(minimal, home, cfg_dir).unwrap();
        assert_eq!(policy.name.as_str(), "alice-pc");
        assert!(!policy.fs.enabled);
        assert!(!policy.exec.enabled);
        assert!(!policy.net.enabled);
        assert!(!policy.browser.enabled);
        assert!(!policy.screen.enabled);
        assert!(!policy.clipboard.enabled);
        assert_eq!(policy.offered_capabilities(), vec!["machine:read"]);

        let full = r#"
version = 1
[machine]
name = "gpu-box"
preset = "full"
tags = ["gpu", "linux"]
[screen]
enabled = false
"#;
        let full_policy = MachinePolicy::parse_toml(full, home, cfg_dir).unwrap();
        assert!(full_policy.fs.enabled);
        assert_eq!(full_policy.fs.roots[0].path, PathBuf::from("/"));
        assert!(full_policy.exec.enabled);
        assert!(full_policy.net.allow_arbitrary_loopback);
        assert!(!full_policy.screen.enabled);
        let caps = full_policy.offered_capabilities();
        assert!(caps.contains(&"machine:fs:write".to_owned()));
        assert!(caps.contains(&"machine:exec".to_owned()));
        assert!(caps.contains(&"machine:tunnel".to_owned()));
        assert!(!caps.contains(&"machine:screen:read".to_owned()));
    }

    #[test]
    fn rejects_invalid_config_and_expands_tilde() {
        let home = Path::new("/home/alice");
        let cfg_dir = Path::new("/home/alice/.brevity");

        let mixed_apps = r#"
version = 1
[machine]
name = "alice-pc"
apps = ["*", "crm"]
"#;
        assert!(MachinePolicy::parse_toml(mixed_apps, home, cfg_dir).is_err());

        let unknown_key = r#"
version = 1
bogus = true
[machine]
name = "alice-pc"
"#;
        assert!(MachinePolicy::parse_toml(unknown_key, home, cfg_dir).is_err());

        let reserved_svc = r#"
version = 1
[machine]
name = "alice-pc"
[net]
enabled = true
[[net.services]]
name = "cdp"
target = "127.0.0.1:9222"
"#;
        assert!(MachinePolicy::parse_toml(reserved_svc, home, cfg_dir).is_err());

        let valid = r#"
version = 1
[machine]
name = "alice-pc"
apps = ["crm"]
[fs]
enabled = true
[[fs.roots]]
name = "work"
path = "~/Code"
"#;
        let parsed = MachinePolicy::parse_toml(valid, home, cfg_dir).unwrap();
        assert_eq!(parsed.fs.roots[0].path, PathBuf::from("/home/alice/Code"));
        assert_eq!(
            parsed.credentials_file,
            PathBuf::from("/home/alice/.brevity/machine-credentials.toml")
        );
        assert_eq!(parsed.browser.mode, BrowserMode::Auto);

        let ext_only = r#"
version = 1
[machine]
name = "alice-pc"
[browser]
enabled = true
mode = "extension"
"#;
        let ext_parsed = MachinePolicy::parse_toml(ext_only, home, cfg_dir).unwrap();
        assert!(ext_parsed.browser.enabled);
        assert_eq!(ext_parsed.browser.mode, BrowserMode::Extension);
    }
}
