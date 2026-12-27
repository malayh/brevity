use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use reqwest::{Method, Response, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CliConfig {
    #[serde(default = "default_url")]
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grpc_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant: Option<String>,
    pub token: Option<String>,
}

fn default_url() -> String {
    "http://127.0.0.1:8080".to_owned()
}

pub fn default_grpc_url_from_api(api_url: &str) -> String {
    let Ok(parsed) = Url::parse(api_url) else {
        return "http://127.0.0.1:50051".to_owned();
    };
    let Some(host) = parsed.host_str() else {
        return "http://127.0.0.1:50051".to_owned();
    };
    if host == "127.0.0.1" || host == "localhost" || host == "::1" {
        return format!("http://{host}:50051");
    }
    if !host.contains('.') {
        return format!("http://{host}:50051");
    }
    let scheme = parsed.scheme();
    let grpc_host = if let Some(rest) = host.strip_prefix("api.") {
        format!("grpc.{rest}")
    } else if host.starts_with("grpc.") {
        host.to_owned()
    } else {
        format!("grpc.{host}")
    };
    match parsed.port() {
        Some(port) => format!("{scheme}://{grpc_host}:{port}"),
        None => format!("{scheme}://{grpc_host}"),
    }
}

pub fn is_agent_token(token: Option<&str>) -> bool {
    token.is_some_and(|t| {
        t.starts_with("brv_")
            && !t.starts_with("brv_pat_")
            && !t.starts_with("brv_join_")
            && !t.starts_with("brv_mach_")
    })
}

impl Default for CliConfig {
    fn default() -> Self {
        Self {
            url: default_url(),
            grpc_url: None,
            tenant: None,
            token: None,
        }
    }
}

impl CliConfig {
    pub fn default_path() -> Result<PathBuf> {
        let base =
            dirs::config_dir().ok_or_else(|| anyhow!("cannot determine user config directory"))?;
        Ok(base.join("brevity").join("config.toml"))
    }

    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        toml::from_str(&raw).with_context(|| format!("invalid config {}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let encoded = toml::to_string_pretty(self)?;
        fs::write(path, encoded)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }
}

pub struct ApiClient {
    http: reqwest::Client,
    base_url: String,
    token: Option<String>,
    default_tenant: Option<String>,
}

impl ApiClient {
    pub fn new(base_url: String, token: Option<String>) -> Result<Self> {
        Self::with_tenant(base_url, token, None)
    }

    pub fn with_tenant(
        base_url: String,
        token: Option<String>,
        default_tenant: Option<String>,
    ) -> Result<Self> {
        let http = reqwest::Client::builder().build()?;
        let effective_tenant = if is_agent_token(token.as_deref()) {
            None
        } else {
            default_tenant.filter(|t| !t.trim().is_empty())
        };
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
            token,
            default_tenant: effective_tenant,
        })
    }

    pub fn is_agent(&self) -> bool {
        is_agent_token(self.token.as_deref())
    }

    fn resolve_url(&self, path: &str) -> String {
        let needs_tenant = self.default_tenant.is_some()
            && !path.starts_with("/v1/tenants")
            && !path.starts_with("/v1/auth")
            && !path.starts_with("/v1/bootstrap")
            && !path.contains("?tenant=")
            && !path.contains("&tenant=");
        if needs_tenant {
            let tenant = self.default_tenant.as_deref().unwrap_or("");
            let sep = if path.contains('?') { '&' } else { '?' };
            format!("{}{}{}tenant={}", self.base_url, path, sep, tenant)
        } else {
            format!("{}{}", self.base_url, path)
        }
    }

    pub async fn request_raw(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
        content_type: Option<&str>,
    ) -> Result<reqwest::Response> {
        let url = self.resolve_url(path);
        let token = self
            .token
            .as_deref()
            .filter(|t| !t.is_empty())
            .ok_or_else(|| {
                anyhow!("not authenticated: run `brevity login` or set BREVITY_TOKEN")
            })?;
        let mut req = self.http.request(method, &url).bearer_auth(token);
        if let Some(ct) = content_type {
            req = req.header("content-type", ct);
        }
        if let Some(b) = body {
            req = req.body(b);
        }
        let resp = req
            .send()
            .await
            .with_context(|| format!("request failed: {url}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(anyhow!("server returned {}: {}", status, text));
        }
        Ok(resp)
    }

    pub async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        auth_required: bool,
    ) -> Result<Value> {
        let url = self.resolve_url(path);
        let mut req = self.http.request(method, &url);
        if auth_required {
            let token = self
                .token
                .as_deref()
                .filter(|t| !t.is_empty())
                .ok_or_else(|| {
                    anyhow!("not authenticated: run `brevity login` or set BREVITY_TOKEN")
                })?;
            req = req.bearer_auth(token);
        }
        if let Some(body) = body {
            req = req.json(&body);
        }
        let resp = req
            .send()
            .await
            .with_context(|| format!("request failed: {url}"))?;
        parse_response(resp).await
    }
}

async fn parse_response(resp: Response) -> Result<Value> {
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(anyhow!("server returned {}: {}", status, text));
    }
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&text).with_context(|| format!("invalid json response: {text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_grpc_url_from_api_url() {
        assert_eq!(
            default_grpc_url_from_api("https://api.bv.apps.thehazarika.com"),
            "https://grpc.bv.apps.thehazarika.com"
        );
        assert_eq!(
            default_grpc_url_from_api("https://brevity.example.com"),
            "https://grpc.brevity.example.com"
        );
        assert_eq!(
            default_grpc_url_from_api("http://127.0.0.1:8080"),
            "http://127.0.0.1:50051"
        );
        assert_eq!(
            default_grpc_url_from_api("http://brevityd:8080"),
            "http://brevityd:50051"
        );
    }

    #[test]
    fn resolves_default_tenant_only_for_non_agent_tokens() {
        let pat = ApiClient::with_tenant(
            "https://api.example.com".to_owned(),
            Some("brv_pat_1234_abcd".to_owned()),
            Some("personal".to_owned()),
        )
        .unwrap();
        assert_eq!(
            pat.resolve_url("/v1/apps"),
            "https://api.example.com/v1/apps?tenant=personal"
        );
        assert_eq!(
            pat.resolve_url("/v1/machines?status=online"),
            "https://api.example.com/v1/machines?status=online&tenant=personal"
        );
        assert_eq!(
            pat.resolve_url("/v1/apps?tenant=other"),
            "https://api.example.com/v1/apps?tenant=other"
        );
        assert_eq!(
            pat.resolve_url("/v1/auth/me"),
            "https://api.example.com/v1/auth/me"
        );

        let agent = ApiClient::with_tenant(
            "https://api.example.com".to_owned(),
            Some("brv_abcd_secret".to_owned()),
            Some("personal".to_owned()),
        )
        .unwrap();
        assert_eq!(
            agent.resolve_url("/v1/apps"),
            "https://api.example.com/v1/apps"
        );
    }
}
