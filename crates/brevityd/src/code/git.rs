use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, RepoName, TenantUid};
use brevity_core::manifest::RepoSpec;

use crate::config::ensure_dir_0700;

pub const GIT_PLUMBING_TIMEOUT: Duration = Duration::from_secs(15);
pub const GIT_SMART_HTTP_TIMEOUT: Duration = Duration::from_secs(300);

pub fn repo_dir(
    git_root: &Path,
    tenant_uid: &TenantUid,
    app: &AppSlug,
    repo: &RepoName,
) -> PathBuf {
    git_root
        .join(tenant_uid.as_str())
        .join(app.as_str())
        .join(format!("{}.git", repo.as_str()))
}

pub fn git_command(git_bin: &str) -> Command {
    let mut cmd = Command::new(git_bin);
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-c")
        .arg("core.hooksPath=/dev/null")
        .kill_on_drop(true);
    cmd
}

pub fn git_repo_command(git_bin: &str, repo_path: &Path) -> Command {
    let mut cmd = git_command(git_bin);
    cmd.arg("--git-dir").arg(repo_path);
    cmd
}

pub async fn resolve_head_sha(
    git_bin: &str,
    repo_path: &Path,
) -> Result<Option<String>, BrevityError> {
    let mut cmd = git_repo_command(git_bin, repo_path);
    cmd.args(["rev-parse", "--verify", "-q", "HEAD"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = tokio::time::timeout(GIT_PLUMBING_TIMEOUT, cmd.output())
        .await
        .map_err(|_| BrevityError::GatewayTimeout("git rev-parse timed out".to_owned()))?
        .map_err(|e| BrevityError::Internal(format!("failed to execute git rev-parse: {e}")))?;
    if !output.status.success() {
        return Ok(None);
    }
    let sha = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if sha.is_empty() {
        Ok(None)
    } else {
        Ok(Some(sha))
    }
}

pub async fn check_git_version(git_bin: &str) -> Result<(), String> {
    let mut cmd = git_command(git_bin);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = tokio::time::timeout(GIT_PLUMBING_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "git --version timed out".to_owned())?
        .map_err(|e| format!("failed to run {git_bin}: {e}"))?;
    if !output.status.success() {
        return Err(format!("git --version exited with {}", output.status));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (major, minor) = parse_git_version(&stdout)
        .ok_or_else(|| format!("unrecognized git version output: {}", stdout.trim()))?;
    if (major, minor) < (2, 38) {
        return Err(format!(
            "git {major}.{minor} is below minimum required 2.38"
        ));
    }
    Ok(())
}

pub fn parse_git_version(raw: &str) -> Option<(u32, u32)> {
    let token = raw.split_whitespace().nth(2)?;
    let mut parts = token.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    Some((major, minor))
}

pub async fn provision_app_repos(
    git_root: &Path,
    git_bin: &str,
    tenant_uid: &TenantUid,
    app: &AppSlug,
    repos: &[RepoSpec],
) -> Result<(), BrevityError> {
    if repos.is_empty() {
        return Ok(());
    }
    let tenant_dir = git_root.join(tenant_uid.as_str());
    ensure_dir_0700(&tenant_dir)?;
    let app_dir = tenant_dir.join(app.as_str());
    ensure_dir_0700(&app_dir)?;

    for spec in repos {
        let dir = repo_dir(git_root, tenant_uid, app, &spec.name);
        if dir.join("HEAD").is_file() {
            continue;
        }
        ensure_dir_0700(&dir)?;
        let mut cmd = git_command(git_bin);
        cmd.arg("init")
            .arg("--bare")
            .arg(format!("--initial-branch={}", spec.default_branch))
            .arg(&dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = tokio::time::timeout(GIT_PLUMBING_TIMEOUT, cmd.output())
            .await
            .map_err(|_| BrevityError::GatewayTimeout("git init timed out".to_owned()))?
            .map_err(|e| BrevityError::Internal(format!("failed to execute git init: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(BrevityError::Internal(format!(
                "git init failed for repo '{}': {}",
                spec.name,
                stderr.trim()
            )));
        }
        ensure_dir_0700(&dir)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_git_versions() {
        assert_eq!(parse_git_version("git version 2.39.5\n"), Some((2, 39)));
        assert_eq!(
            parse_git_version("git version 2.43.0 (Apple Git-146)"),
            Some((2, 43))
        );
        assert_eq!(parse_git_version("git version 2.37.1"), Some((2, 37)));
        assert_eq!(parse_git_version("not git"), None);
    }
}
