use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::Command;

use anyhow::{anyhow, Context, Result};
use clap::Subcommand;
use reqwest::{Method, Url};
use serde_json::{json, Value};

use crate::client::ApiClient;

#[derive(Debug, Subcommand)]
pub enum RepoAction {
    Ls {
        app: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
    },
    Url {
        app: String,
        repo: String,
        #[arg(long)]
        tenant: Option<String>,
    },
    Clone {
        app: String,
        repo: String,
        dest: Option<PathBuf>,
        #[arg(short, long)]
        branch: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
    },
    CredentialHelper {
        action: Option<String>,
    },
    AuthSetup,
}

pub async fn run_repo_action(
    action: RepoAction,
    api_url: String,
    token: Option<String>,
    default_tenant: Option<String>,
) -> Result<()> {
    match action {
        RepoAction::Ls { app, tenant } => {
            let effective_tenant = tenant.or(default_tenant);
            let client = ApiClient::with_tenant(api_url.clone(), token, effective_tenant.clone())?;
            let base = api_url.trim_end_matches('/');
            if let Some(app_slug) = app {
                let endpoint = match effective_tenant.as_deref() {
                    Some(t) if !client.is_agent() => format!("/v1/apps/{app_slug}/repos?tenant={t}"),
                    _ => format!("/v1/apps/{app_slug}/repos"),
                };
                let resp = client.request(Method::GET, &endpoint, None, true).await?;
                let items = resp.as_array().cloned().unwrap_or_default();
                let out: Vec<Value> = items
                    .into_iter()
                    .map(|mut item| {
                        let clone_path = item["clone_path"].as_str().unwrap_or("").to_owned();
                        item["app"] = json!(app_slug);
                        item["clone_url"] = json!(format!("{base}{clone_path}"));
                        item
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&out)?);
            } else {
                let apps_val = client.request(Method::GET, "/v1/apps", None, true).await?;
                let apps = apps_val.as_array().cloned().unwrap_or_default();
                let mut out = Vec::new();
                for app_entry in apps {
                    let Some(slug) = app_entry["slug"].as_str() else {
                        continue;
                    };
                    let endpoint = format!("/v1/apps/{slug}/repos");
                    let repos_val = client.request(Method::GET, &endpoint, None, true).await?;
                    for mut item in repos_val.as_array().cloned().unwrap_or_default() {
                        let clone_path = item["clone_path"].as_str().unwrap_or("").to_owned();
                        item["app"] = json!(slug);
                        item["clone_url"] = json!(format!("{base}{clone_path}"));
                        out.push(item);
                    }
                }
                println!("{}", serde_json::to_string_pretty(&out)?);
            }
        }
        RepoAction::Url { app, repo, tenant } => {
            let clone_url =
                resolve_clone_url(&api_url, token, tenant.or(default_tenant), &app, &repo).await?;
            println!("{clone_url}");
        }
        RepoAction::Clone {
            app,
            repo,
            dest,
            branch,
            tenant,
        } => {
            let clone_url =
                resolve_clone_url(&api_url, token, tenant.or(default_tenant), &app, &repo).await?;
            let target_dir = dest.unwrap_or_else(|| PathBuf::from(&repo));
            let helper = helper_command_value();

            let mut cmd = Command::new("git");
            cmd.arg("-c")
                .arg("credential.helper=")
                .arg("-c")
                .arg(format!("credential.helper={helper}"))
                .arg("-c")
                .arg("credential.useHttpPath=true")
                .arg("clone");
            if let Some(ref b) = branch {
                cmd.arg("-b").arg(b);
            }
            cmd.arg(&clone_url).arg(&target_dir);

            let status = cmd.status().context("failed to execute git clone")?;
            if !status.success() {
                return Err(anyhow!("git clone failed with status {status}"));
            }

            configure_local_repo_helper(&target_dir, &helper)?;
        }
        RepoAction::CredentialHelper { action } => {
            if action.as_deref() != Some("get") {
                return Ok(());
            }
            let stdin = io::stdin();
            let mut input = String::new();
            for line in stdin.lock().lines() {
                let line = line?;
                if line.is_empty() {
                    break;
                }
                input.push_str(&line);
                input.push('\n');
            }
            if let Some(reply) =
                build_credential_reply(&input, &api_url, token.as_deref())?
            {
                let mut stdout = io::stdout().lock();
                stdout.write_all(reply.as_bytes())?;
                stdout.flush()?;
            }
        }
        RepoAction::AuthSetup => {
            let origin = api_origin(&api_url)?;
            let helper = helper_command_value();
            let helper_key = format!("credential.{origin}.helper");
            let path_key = format!("credential.{origin}.useHttpPath");

            let st1 = Command::new("git")
                .args(["config", "--global", &helper_key, &helper])
                .status()
                .context("failed to configure git credential helper")?;
            if !st1.success() {
                return Err(anyhow!("git config {helper_key} failed"));
            }
            let st2 = Command::new("git")
                .args(["config", "--global", &path_key, "true"])
                .status()
                .context("failed to configure git credential.useHttpPath")?;
            if !st2.success() {
                return Err(anyhow!("git config {path_key} failed"));
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "origin": origin,
                    "helper": helper,
                    "use_http_path": true,
                }))?
            );
        }
    }
    Ok(())
}

async fn resolve_clone_url(
    api_url: &str,
    token: Option<String>,
    tenant: Option<String>,
    app: &str,
    repo: &str,
) -> Result<String> {
    let base = api_url.trim_end_matches('/');
    let client = ApiClient::with_tenant(api_url.to_owned(), token, tenant)?;
    let resp = client
        .request(Method::GET, &format!("/v1/apps/{app}/repos"), None, true)
        .await?;
    let repos = resp
        .as_array()
        .ok_or_else(|| anyhow!("unexpected repo list response"))?;
    let entry = repos
        .iter()
        .find(|item| item["name"].as_str() == Some(repo))
        .ok_or_else(|| anyhow!("repo '{repo}' not found in app '{app}'"))?;
    let clone_path = entry["clone_path"]
        .as_str()
        .ok_or_else(|| anyhow!("missing clone_path in repo response"))?;
    Ok(format!("{base}{clone_path}"))
}

fn configure_local_repo_helper(target_dir: &PathBuf, helper: &str) -> Result<()> {
    let st_unset = Command::new("git")
        .arg("-C")
        .arg(target_dir)
        .args(["config", "--local", "credential.helper", ""])
        .status()
        .context("failed to reset repo credential.helper")?;
    if !st_unset.success() {
        return Err(anyhow!("failed to set empty local credential.helper"));
    }
    let st_set = Command::new("git")
        .arg("-C")
        .arg(target_dir)
        .args(["config", "--local", "--add", "credential.helper", helper])
        .status()
        .context("failed to set repo credential.helper")?;
    if !st_set.success() {
        return Err(anyhow!("failed to add local credential.helper"));
    }
    let st_path = Command::new("git")
        .arg("-C")
        .arg(target_dir)
        .args(["config", "--local", "credential.useHttpPath", "true"])
        .status()
        .context("failed to set repo credential.useHttpPath")?;
    if !st_path.success() {
        return Err(anyhow!("failed to set local credential.useHttpPath"));
    }
    Ok(())
}

fn helper_command_value() -> String {
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            if dir.join("brevity").is_file() {
                return "!brevity repo credential-helper".to_owned();
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let escaped = exe.display().to_string().replace('\'', "'\\''");
        return format!("!'{escaped}' repo credential-helper");
    }
    "!brevity repo credential-helper".to_owned()
}

fn api_origin(api_url: &str) -> Result<String> {
    let parsed = Url::parse(api_url).with_context(|| format!("invalid api url '{api_url}'"))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow!("api url missing host"))?;
    match parsed.port() {
        Some(port) => Ok(format!("{}://{}:{}", parsed.scheme(), host, port)),
        None => Ok(format!("{}://{}", parsed.scheme(), host)),
    }
}

pub fn build_credential_reply(
    stdin_text: &str,
    api_url: &str,
    token: Option<&str>,
) -> Result<Option<String>> {
    let Some(tok) = token.filter(|t| !t.trim().is_empty()) else {
        return Ok(None);
    };
    let parsed = Url::parse(api_url).with_context(|| format!("invalid api url '{api_url}'"))?;
    let expected_proto = parsed.scheme();
    let expected_host = match (parsed.host_str(), parsed.port()) {
        (Some(h), Some(p)) => format!("{h}:{p}"),
        (Some(h), None) => h.to_owned(),
        _ => return Ok(None),
    };

    let mut attrs = HashMap::new();
    for line in stdin_text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            attrs.insert(k.trim(), v.trim());
        }
    }

    let proto = attrs.get("protocol").copied().unwrap_or("");
    let host = attrs.get("host").copied().unwrap_or("");
    if proto != expected_proto || !host.eq_ignore_ascii_case(&expected_host) {
        return Ok(None);
    }

    if let Some(path) = attrs.get("path").copied().filter(|p| !p.is_empty()) {
        let clean = path.trim_start_matches('/');
        if !clean.starts_with("v1/git/") {
            return Ok(None);
        }
    }

    Ok(Some(format!("username=x-access-token\npassword={tok}\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_helper_matches_host_and_git_path() {
        let matched = build_credential_reply(
            "protocol=https\nhost=api.bv.example.com\npath=v1/git/acme/agents/assistant.git\n",
            "https://api.bv.example.com",
            Some("brv_pat_secret123"),
        )
        .unwrap();
        assert_eq!(
            matched.as_deref(),
            Some("username=x-access-token\npassword=brv_pat_secret123\n")
        );

        let no_path = build_credential_reply(
            "protocol=http\nhost=127.0.0.1:8080\n",
            "http://127.0.0.1:8080",
            Some("brv_agent_tok"),
        )
        .unwrap();
        assert_eq!(
            no_path.as_deref(),
            Some("username=x-access-token\npassword=brv_agent_tok\n")
        );

        let wrong_host = build_credential_reply(
            "protocol=https\nhost=github.com\npath=malayh/brevity.git\n",
            "https://api.bv.example.com",
            Some("brv_pat_secret123"),
        )
        .unwrap();
        assert!(wrong_host.is_none());

        let wrong_path = build_credential_reply(
            "protocol=https\nhost=api.bv.example.com\npath=v1/apps/crm\n",
            "https://api.bv.example.com",
            Some("brv_pat_secret123"),
        )
        .unwrap();
        assert!(wrong_path.is_none());

        let missing_tok = build_credential_reply(
            "protocol=https\nhost=api.bv.example.com\npath=v1/git/acme/crm/app.git\n",
            "https://api.bv.example.com",
            None,
        )
        .unwrap();
        assert!(missing_tok.is_none());
    }
}
