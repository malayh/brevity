use std::fs;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use anyhow::{anyhow, Result};
use reqwest::Method;
use serde_json::{json, Value};

use brevity_cli::machine::{browser_ext, daemon, service};
use brevity_core::auth::AppScope;
use brevity_core::ids::MachineSlug;
use brevity_core::machine_config::{MachinePolicy, MachinePreset};

use crate::client::{default_grpc_url_from_api, is_agent_token, ApiClient, CliConfig};

pub struct LoginOpts {
    pub url: Option<String>,
    pub grpc_url: Option<String>,
    pub email: Option<String>,
    pub password: Option<String>,
    pub root_key: Option<String>,
    pub tenant: Option<String>,
    pub token_name: Option<String>,
    pub cfg: CliConfig,
    pub cfg_path: PathBuf,
}

pub struct MachineSetupOpts {
    pub name: Option<String>,
    pub api_url: Option<String>,
    pub grpc_url: Option<String>,
    pub join_token: Option<String>,
    pub tenant: Option<String>,
    pub preset: Option<String>,
    pub no_service: bool,
    pub non_interactive: bool,
    pub force: bool,
    pub target_path: PathBuf,
    pub saved_cfg: CliConfig,
    pub saved_token: Option<String>,
    pub saved_tenant: Option<String>,
}

pub fn local_hostname() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
        if rc == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            if let Ok(s) = std::str::from_utf8(&buf[..end]) {
                let host = s.split('.').next().unwrap_or(s).trim();
                if !host.is_empty() {
                    return host.to_owned();
                }
            }
        }
    }
    "workstation".to_owned()
}

pub fn sanitize_machine_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            out.push(lower);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    let truncated: String = trimmed.chars().take(32).collect();
    let clean = truncated.trim_matches('-').to_owned();
    if clean.len() < 3 {
        "my-machine".to_owned()
    } else {
        clean
    }
}

fn stdin_is_tty() -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::isatty(libc::STDIN_FILENO) != 0 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

fn prompt_line(label: &str, default: Option<&str>) -> Result<String> {
    let mut err = io::stderr();
    match default {
        Some(d) if !d.is_empty() => write!(err, "{label} [{d}]: ")?,
        _ => write!(err, "{label}: ")?,
    }
    err.flush()?;
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    let trimmed = line.trim();
    if trimmed.is_empty() {
        Ok(default.unwrap_or("").to_owned())
    } else {
        Ok(trimmed.to_owned())
    }
}

fn prompt_yes_no(label: &str, default_yes: bool) -> Result<bool> {
    let hint = if default_yes { "Y/n" } else { "y/N" };
    loop {
        let ans = prompt_line(&format!("{label} ({hint})"), None)?;
        let low = ans.to_ascii_lowercase();
        if low.is_empty() {
            return Ok(default_yes);
        }
        if matches!(low.as_str(), "y" | "yes") {
            return Ok(true);
        }
        if matches!(low.as_str(), "n" | "no") {
            return Ok(false);
        }
    }
}

#[cfg(unix)]
struct EchoGuard {
    fd: libc::c_int,
    orig: libc::termios,
}

#[cfg(unix)]
impl Drop for EchoGuard {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSANOW, &self.orig);
        }
    }
}

fn prompt_secret(label: &str) -> Result<String> {
    let mut err = io::stderr();
    write!(err, "{label}: ")?;
    err.flush()?;

    #[cfg(unix)]
    let _guard = {
        let fd = libc::STDIN_FILENO;
        let mut orig: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut orig) } == 0 {
            let mut hidden = orig;
            hidden.c_lflag &= !libc::ECHO;
            unsafe {
                libc::tcsetattr(fd, libc::TCSANOW, &hidden);
            }
            Some(EchoGuard { fd, orig })
        } else {
            None
        }
    };

    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    #[cfg(unix)]
    drop(_guard);
    writeln!(err)?;
    Ok(line.trim_end_matches(&['\r', '\n'][..]).to_owned())
}

pub async fn run_login(mut opts: LoginOpts) -> Result<Value> {
    let interactive = stdin_is_tty() && opts.root_key.is_none();

    if let Some(root_key) = opts.root_key {
        let api_url = opts.url.unwrap_or_else(|| opts.cfg.url.clone());
        let grpc_url = opts
            .grpc_url
            .or_else(|| opts.cfg.grpc_url.clone())
            .unwrap_or_else(|| default_grpc_url_from_api(&api_url));
        opts.cfg.url = api_url;
        opts.cfg.grpc_url = Some(grpc_url);
        if let Some(t) = opts.tenant {
            opts.cfg.tenant = Some(t);
        }
        opts.cfg.token = Some(root_key);
        opts.cfg.save(&opts.cfg_path)?;
        return Ok(json!({
            "status": "ok",
            "url": opts.cfg.url,
            "grpc_url": opts.cfg.grpc_url,
            "tenant": opts.cfg.tenant,
            "config": opts.cfg_path.display().to_string(),
        }));
    }

    let api_url = match opts.url {
        Some(u) => u,
        None if interactive => {
            let v = prompt_line("API URL", Some(&opts.cfg.url))?;
            if v.is_empty() {
                return Err(anyhow!("API URL is required"));
            }
            v
        }
        None => opts.cfg.url.clone(),
    };

    let suggested_grpc = opts
        .grpc_url
        .clone()
        .unwrap_or_else(|| default_grpc_url_from_api(&api_url));
    let grpc_url = match opts.grpc_url {
        Some(g) => g,
        None if interactive => prompt_line("gRPC URL", Some(&suggested_grpc))?,
        None => suggested_grpc,
    };

    let email = match opts.email {
        Some(e) => e,
        None if interactive => {
            let v = prompt_line("Email", None)?;
            if v.is_empty() {
                return Err(anyhow!("email is required"));
            }
            v
        }
        None => {
            return Err(anyhow!(
                "provide --root-key or --email and --password (or run interactively in a terminal)"
            ));
        }
    };

    let password = match opts.password {
        Some(p) => p,
        None if interactive => {
            let v = prompt_secret("Password")?;
            if v.is_empty() {
                return Err(anyhow!("password is required"));
            }
            v
        }
        None => return Err(anyhow!("provide --password with --email")),
    };

    let anon = ApiClient::new(api_url.clone(), None)?;
    let login_resp = anon
        .request(
            Method::POST,
            "/v1/auth/login",
            Some(json!({ "email": email, "password": password })),
            false,
        )
        .await?;
    let session_jwt = login_resp
        .get("token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("missing token in login response"))?
        .to_owned();

    let token_name = opts
        .token_name
        .unwrap_or_else(|| format!("cli-{}", local_hostname()));
    let jwt_client = ApiClient::new(api_url.clone(), Some(session_jwt))?;
    let pat_resp = jwt_client
        .request(
            Method::POST,
            "/v1/auth/tokens",
            Some(json!({ "name": token_name })),
            true,
        )
        .await?;
    let pat_token = pat_resp
        .get("token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("missing token in user token response"))?
        .to_owned();
    let pat_id = pat_resp
        .pointer("/metadata/id")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);

    let pat_client = ApiClient::new(api_url.clone(), Some(pat_token.clone()))?;
    let me_resp = pat_client
        .request(Method::GET, "/v1/auth/me", None, true)
        .await?;
    let tenants: Vec<String> = me_resp
        .get("tenants")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    t.get("slug")
                        .and_then(|s| s.as_str())
                        .map(ToOwned::to_owned)
                })
                .collect()
        })
        .unwrap_or_default();

    let chosen_tenant = if let Some(t) = opts.tenant {
        Some(t)
    } else if tenants.len() == 1 {
        Some(tenants[0].clone())
    } else if tenants.len() > 1 && interactive {
        let mut err = io::stderr();
        writeln!(err, "Select default tenant:")?;
        for (idx, slug) in tenants.iter().enumerate() {
            writeln!(err, "  {}. {}", idx + 1, slug)?;
        }
        let raw = prompt_line("Default tenant (number or slug)", Some(&tenants[0]))?;
        if let Ok(num) = raw.parse::<usize>() {
            tenants.get(num.saturating_sub(1)).cloned().or(Some(raw))
        } else if !raw.is_empty() {
            Some(raw)
        } else {
            Some(tenants[0].clone())
        }
    } else {
        opts.cfg.tenant.clone().or_else(|| tenants.first().cloned())
    };

    opts.cfg.url = api_url;
    opts.cfg.grpc_url = Some(grpc_url);
    opts.cfg.tenant = chosen_tenant;
    opts.cfg.token = Some(pat_token);
    opts.cfg.save(&opts.cfg_path)?;

    Ok(json!({
        "status": "ok",
        "email": me_resp.pointer("/user/email").and_then(|v| v.as_str()).unwrap_or(&email),
        "url": opts.cfg.url,
        "grpc_url": opts.cfg.grpc_url,
        "tenant": opts.cfg.tenant,
        "token_id": pat_id,
        "config": opts.cfg_path.display().to_string(),
    }))
}

pub async fn run_machine_setup(opts: MachineSetupOpts) -> Result<Value> {
    let interactive = !opts.non_interactive && stdin_is_tty();

    let api_url = match opts.api_url {
        Some(u) => u,
        None if interactive => {
            let v = prompt_line("API URL", Some(&opts.saved_cfg.url))?;
            if v.is_empty() {
                return Err(anyhow!("API URL is required"));
            }
            v
        }
        None => opts.saved_cfg.url.clone(),
    };

    let suggested_grpc = opts
        .grpc_url
        .clone()
        .or_else(|| {
            if api_url == opts.saved_cfg.url {
                opts.saved_cfg.grpc_url.clone()
            } else {
                None
            }
        })
        .unwrap_or_else(|| default_grpc_url_from_api(&api_url));
    let grpc_url = match opts.grpc_url {
        Some(g) => g,
        None if interactive => prompt_line("gRPC URL", Some(&suggested_grpc))?,
        None => suggested_grpc,
    };

    let suggested_name = sanitize_machine_slug(&local_hostname());
    let name_raw = match opts.name {
        Some(n) => n,
        None if interactive => prompt_line("Machine name", Some(&suggested_name))?,
        None => suggested_name,
    };
    let slug = MachineSlug::parse(&name_raw)?;

    let join_token = if let Some(jt) = opts.join_token.filter(|s| !s.trim().is_empty()) {
        jt
    } else if !is_agent_token(opts.saved_token.as_deref())
        && opts.saved_token.as_deref().is_some_and(|t| !t.is_empty())
        && opts
            .tenant
            .as_ref()
            .or(opts.saved_tenant.as_ref())
            .is_some()
    {
        let tenant = opts
            .tenant
            .clone()
            .or_else(|| opts.saved_tenant.clone())
            .unwrap();
        let client = ApiClient::new(api_url.clone(), opts.saved_token.clone())?;
        let resp = client
            .request(
                Method::POST,
                &format!("/v1/tenants/{tenant}/machine-tokens"),
                Some(json!({
                    "name": format!("{}-setup", slug.as_str()),
                    "app_scopes": AppScope::All,
                    "forced_tags": [],
                    "ephemeral_only": false,
                    "max_uses": 1,
                    "expires_at": null,
                })),
                true,
            )
            .await?;
        resp.get("token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("missing token in machine-tokens response"))?
            .to_owned()
    } else if interactive {
        let jt = prompt_secret("Join token (brv_join_...)")?;
        if jt.is_empty() {
            return Err(anyhow!(
                "join token is required (pass --join-token or run `brevity login` first)"
            ));
        }
        jt
    } else {
        return Err(anyhow!(
            "provide --join-token brv_join_... or log in first with `brevity login`"
        ));
    };

    let preset_choice = match opts.preset {
        Some(p) => p.to_ascii_lowercase(),
        None if interactive => {
            let mut err = io::stderr();
            writeln!(err, "Access profile:")?;
            writeln!(
                err,
                "  full   - files (/), shell/PTY, loopback tunnels, browser CDP, screen, clipboard"
            )?;
            writeln!(err, "  custom - choose each surface interactively")?;
            writeln!(err, "  none   - enroll only, all surfaces disabled")?;
            prompt_line("Profile (full/custom/none)", Some("full"))?.to_ascii_lowercase()
        }
        None => "full".to_owned(),
    };

    let toml_content = match preset_choice.as_str() {
        "full" => {
            MachinePolicy::default_template(&slug, &api_url, &grpc_url, MachinePreset::Full, false)
        }
        "none" => {
            MachinePolicy::default_template(&slug, &api_url, &grpc_url, MachinePreset::None, false)
        }
        "custom" => build_custom_machine_toml(&slug, &api_url, &grpc_url, interactive)?,
        other => {
            return Err(anyhow!(
                "invalid preset '{other}' (expected full, custom, or none)"
            ))
        }
    };

    if opts.target_path.exists() && !opts.force {
        if interactive {
            let overwrite = prompt_yes_no(
                &format!("Overwrite existing {}?", opts.target_path.display()),
                true,
            )?;
            if !overwrite {
                return Err(anyhow!(
                    "aborted without overwriting {}",
                    opts.target_path.display()
                ));
            }
        } else {
            return Err(anyhow!(
                "{} already exists (pass --force to overwrite)",
                opts.target_path.display()
            ));
        }
    }

    if let Some(parent) = opts.target_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(&opts.target_path, toml_content)?;

    let summary = daemon::test_config(&opts.target_path)?;
    let policy = daemon::load_policy(&opts.target_path)?;
    let creds = daemon::enroll(&policy, &join_token, true).await?;

    let install_svc = if opts.no_service {
        false
    } else if interactive {
        prompt_yes_no("Install and start background service at startup?", true)?
    } else {
        true
    };

    let service_result = if install_svc {
        Some(service::install_service(&opts.target_path)?)
    } else {
        None
    };

    let install_ext = policy.browser.enabled
        && interactive
        && prompt_yes_no("Install Brevity browser extension manifests now?", true)?;
    let browser_ext_result = if install_ext {
        Some(browser_ext::install(None, Vec::new())?)
    } else {
        None
    };

    Ok(json!({
        "status": "ready",
        "machine": creds.slug,
        "machine_id": creds.machine_id,
        "tenant": creds.tenant_slug,
        "preset": preset_choice,
        "config": opts.target_path.display().to_string(),
        "credentials_file": policy.credentials_file.display().to_string(),
        "capabilities": summary.get("offered_capabilities"),
        "service": service_result,
        "browser_extension": browser_ext_result,
    }))
}

fn build_custom_machine_toml(
    slug: &MachineSlug,
    api_url: &str,
    grpc_url: &str,
    interactive: bool,
) -> Result<String> {
    if !interactive {
        return Err(anyhow!("preset 'custom' requires an interactive terminal"));
    }

    let fs_enabled = prompt_yes_no("Enable remote filesystem access?", true)?;
    let (fs_ro, fs_root_name, fs_root_path) = if fs_enabled {
        let ro = prompt_yes_no("Filesystem read-only?", false)?;
        let root_path = prompt_line("Filesystem root path", Some("~"))?;
        let root_name = prompt_line("Filesystem root name", Some("home"))?;
        (ro, root_name, root_path)
    } else {
        (false, String::new(), String::new())
    };

    let exec_enabled = prompt_yes_no("Enable command execution and interactive PTY shell?", true)?;
    let net_enabled = prompt_yes_no("Enable local TCP/Unix service tunnels?", true)?;
    let browser_enabled = prompt_yes_no("Enable browser control (Brevity extension / CDP)?", false)?;
    let screen_enabled = prompt_yes_no("Enable desktop screen / VNC?", false)?;
    let screen_control = if screen_enabled {
        prompt_yes_no("Allow keyboard/mouse control on screen?", false)?
    } else {
        false
    };
    let clipboard_enabled = prompt_yes_no("Enable clipboard access?", false)?;
    let clipboard_write = if clipboard_enabled {
        prompt_yes_no("Allow writing to clipboard?", false)?
    } else {
        false
    };

    let mut out =
        MachinePolicy::default_template(slug, api_url, grpc_url, MachinePreset::None, false);
    if fs_enabled {
        let name_lit = serde_json::to_string(&fs_root_name)?;
        let path_lit = serde_json::to_string(&fs_root_path)?;
        out.push_str(&format!(
            "\n[fs]\nenabled = true\nread_only = {fs_ro}\n\n[[fs.roots]]\nname = {name_lit}\npath = {path_lit}\nread_only = {fs_ro}\n"
        ));
    }
    if exec_enabled {
        out.push_str("\n[exec]\nenabled = true\nallow_pty = true\n");
    }
    if net_enabled {
        out.push_str("\n[net]\nenabled = true\nallow_arbitrary_loopback = true\n");
    }
    if browser_enabled {
        out.push_str("\n[browser]\nenabled = true\nmode = \"auto\"\n");
    }
    if screen_enabled {
        out.push_str(&format!(
            "\n[screen]\nenabled = true\nallow_control = {screen_control}\n"
        ));
    }
    if clipboard_enabled {
        out.push_str(&format!(
            "\n[clipboard]\nenabled = true\nallow_write = {clipboard_write}\n"
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::sanitize_machine_slug;

    #[test]
    fn sanitizes_hostnames_to_valid_machine_slugs() {
        assert_eq!(
            sanitize_machine_slug("Malays-MacBook-Pro.local"),
            "malays-macbook-pro-local"
        );
        assert_eq!(sanitize_machine_slug("dev_box_01"), "dev-box-01");
        assert_eq!(sanitize_machine_slug("a"), "my-machine");
    }
}
