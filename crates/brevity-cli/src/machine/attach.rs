use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, Result};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use reqwest::Client;
use serde_json::{json, Value};
use tokio::task::JoinHandle;

use crate::machine::client_tunnel::{
    start_browser_proxy, start_local_tunnel, BrowserProxyHandle, TunnelHandle, TunnelTarget,
};

pub struct AttachOpts {
    pub base_url: String,
    pub grpc_url: String,
    pub token: String,
    pub machine: String,
    pub tenant: Option<String>,
    pub wait: u64,
    pub mount: Option<PathBuf>,
    pub services: Vec<String>,
    pub lease_secs: Option<i64>,
    pub lease_surface: String,
    pub manifest_out: Option<PathBuf>,
}

struct AcquiredLease {
    base_url: String,
    token: String,
    machine: String,
    tenant: Option<String>,
    surface: String,
}

pub struct AttachSession {
    pub manifest: Value,
    tunnels: Vec<TunnelHandle>,
    browsers: Vec<BrowserProxyHandle>,
    renew_task: Option<JoinHandle<()>>,
    lease: Option<AcquiredLease>,
    #[cfg(target_os = "linux")]
    mount_handle: Option<fuse3::raw::MountHandle>,
}

impl AttachSession {
    pub async fn attach(opts: AttachOpts) -> Result<Self> {
        let http = Client::builder().timeout(Duration::from_secs(35)).build()?;

        if opts.wait > 0 {
            let ping_url = build_url(
                &opts.base_url,
                &format!("/v1/machines/{}/ping", opts.machine),
                opts.tenant.as_deref(),
                opts.wait,
            );
            let resp = http.post(&ping_url).bearer_auth(&opts.token).send().await?;
            if !resp.status().is_success() {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                return Err(anyhow!("machine ping failed ({status}): {text}"));
            }
        }

        let inspect_url = build_url(
            &opts.base_url,
            &format!("/v1/machines/{}", opts.machine),
            opts.tenant.as_deref(),
            0,
        );
        let inspect_resp = http
            .get(&inspect_url)
            .bearer_auth(&opts.token)
            .send()
            .await?;
        if !inspect_resp.status().is_success() {
            let status = inspect_resp.status();
            let text = inspect_resp.text().await.unwrap_or_default();
            return Err(anyhow!("machine inspect failed ({status}): {text}"));
        }
        let info: Value = inspect_resp.json().await?;

        let mut session = Self {
            manifest: Value::Null,
            tunnels: Vec::new(),
            browsers: Vec::new(),
            renew_task: None,
            lease: None,
            #[cfg(target_os = "linux")]
            mount_handle: None,
        };

        let mut lease_manifest = Value::Null;
        if let Some(ttl_secs) = opts.lease_secs {
            let surface = if opts.lease_surface.trim().is_empty() {
                "all".to_owned()
            } else {
                opts.lease_surface.trim().to_owned()
            };
            let lease_url = build_url(
                &opts.base_url,
                &format!("/v1/machines/{}/leases", opts.machine),
                opts.tenant.as_deref(),
                0,
            );
            let lease_resp = http
                .post(&lease_url)
                .bearer_auth(&opts.token)
                .json(&json!({
                    "surface": surface,
                    "ttl_secs": ttl_secs,
                    "reason": "brevity machine attach",
                }))
                .send()
                .await?;
            if !lease_resp.status().is_success() {
                let status = lease_resp.status();
                let text = lease_resp.text().await.unwrap_or_default();
                return Err(anyhow!("acquire lease failed ({status}): {text}"));
            }
            let lease_val: Value = lease_resp.json().await?;
            lease_manifest = json!({
                "surface": surface,
                "ttl_secs": ttl_secs,
                "expires_at": lease_val["expires_at"],
            });

            let renew_every = Duration::from_secs((ttl_secs / 2).clamp(5, 1800) as u64);
            let renew_http = http.clone();
            let renew_url = lease_url;
            let renew_tok = opts.token.clone();
            let renew_surface = surface.clone();
            session.renew_task = Some(tokio::spawn(async move {
                loop {
                    tokio::time::sleep(renew_every).await;
                    let _ = renew_http
                        .post(&renew_url)
                        .bearer_auth(&renew_tok)
                        .json(&json!({
                            "surface": renew_surface,
                            "ttl_secs": ttl_secs,
                            "reason": "brevity machine attach",
                        }))
                        .send()
                        .await;
                }
            }));
            session.lease = Some(AcquiredLease {
                base_url: opts.base_url.clone(),
                token: opts.token.clone(),
                machine: opts.machine.clone(),
                tenant: opts.tenant.clone(),
                surface,
            });
        }

        let mut mount_path_str: Option<String> = None;
        if let Some(ref mount_dir) = opts.mount {
            #[cfg(target_os = "linux")]
            {
                if let Err(err) = std::fs::create_dir_all(mount_dir) {
                    session.shutdown().await;
                    return Err(err.into());
                }
                match crate::mount::start_mount_full(
                    mount_dir,
                    &opts.grpc_url,
                    opts.token.clone(),
                    None,
                    Some(opts.machine.clone()),
                    opts.tenant.clone(),
                    Duration::from_secs(1),
                )
                .await
                {
                    Ok(handle) => {
                        session.mount_handle = Some(handle);
                        mount_path_str = Some(mount_dir.display().to_string());
                    }
                    Err(err) => {
                        session.shutdown().await;
                        return Err(err);
                    }
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = mount_dir;
                session.shutdown().await;
                return Err(anyhow!(
                    "FUSE --mount is supported on Linux only (use brevity machine fs on this OS)"
                ));
            }
        }

        let advertised = parse_advertised_services(&info);
        let selected = select_services(&opts.services, &advertised);
        let mut services_manifest: BTreeMap<String, Value> = BTreeMap::new();

        for (svc_name, svc_proto) in selected {
            if svc_name == "cdp" || svc_proto == "cdp" {
                match start_browser_proxy(
                    &opts.base_url,
                    &opts.token,
                    &opts.machine,
                    opts.tenant.as_deref(),
                    opts.wait,
                    0,
                    None,
                    None,
                )
                .await
                {
                    Ok(handle) => {
                        services_manifest.insert(
                            svc_name,
                            json!({
                                "protocol": "cdp",
                                "mode": handle.mode,
                                "browser_id": handle.browser_id,
                                "local_addr": format!("127.0.0.1:{}", handle.local_port),
                                "http_url": handle.http_url,
                                "ws_url": handle.ws_url,
                            }),
                        );
                        session.browsers.push(handle);
                    }
                    Err(err) => {
                        session.shutdown().await;
                        return Err(err);
                    }
                }
            } else {
                match start_local_tunnel(
                    &opts.base_url,
                    &opts.token,
                    &opts.machine,
                    opts.tenant.as_deref(),
                    opts.wait,
                    TunnelTarget::Service(svc_name.clone()),
                    "127.0.0.1:0",
                )
                .await
                {
                    Ok(handle) => {
                        services_manifest.insert(
                            svc_name,
                            json!({
                                "protocol": svc_proto,
                                "local_addr": handle.local_addr,
                            }),
                        );
                        session.tunnels.push(handle);
                    }
                    Err(err) => {
                        session.shutdown().await;
                        return Err(err);
                    }
                }
            }
        }

        let manifest = json!({
            "machine": opts.machine,
            "mount_path": mount_path_str,
            "services": services_manifest,
            "lease": lease_manifest,
        });

        if let Some(ref out_path) = opts.manifest_out {
            if let Some(parent) = out_path.parent() {
                if !parent.as_os_str().is_empty() {
                    if let Err(err) = std::fs::create_dir_all(parent) {
                        session.shutdown().await;
                        return Err(err.into());
                    }
                }
            }
            let encoded = serde_json::to_string_pretty(&manifest)?;
            if let Err(err) = std::fs::write(out_path, encoded) {
                session.shutdown().await;
                return Err(err.into());
            }
        }

        session.manifest = manifest;
        Ok(session)
    }

    pub async fn shutdown(mut self) {
        if let Some(task) = self.renew_task.take() {
            task.abort();
        }
        for tun in self.tunnels.drain(..) {
            tun.abort();
        }
        for br in self.browsers.drain(..) {
            br.task.abort();
        }
        #[cfg(target_os = "linux")]
        if let Some(mh) = self.mount_handle.take() {
            let _ = mh.unmount().await;
        }
        if let Some(lease) = self.lease.take() {
            if let Ok(http) = Client::builder().timeout(Duration::from_secs(5)).build() {
                let url = build_url(
                    &lease.base_url,
                    &format!("/v1/machines/{}/leases/{}", lease.machine, lease.surface),
                    lease.tenant.as_deref(),
                    0,
                );
                let _ = http.delete(url).bearer_auth(&lease.token).send().await;
            }
        }
    }
}

fn parse_advertised_services(info: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(arr) = info.get("services").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(name) = item.get("name").and_then(|v| v.as_str()) {
                let proto = item
                    .get("protocol")
                    .and_then(|v| v.as_str())
                    .unwrap_or("tcp")
                    .to_owned();
                out.push((name.to_owned(), proto));
            }
        }
    }
    out
}

fn select_services(requested: &[String], advertised: &[(String, String)]) -> Vec<(String, String)> {
    let cleaned: Vec<&str> = requested
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if cleaned.is_empty() || cleaned.iter().any(|s| s.eq_ignore_ascii_case("none")) {
        return Vec::new();
    }
    if cleaned
        .iter()
        .any(|s| s.eq_ignore_ascii_case("all") || *s == "*")
    {
        return advertised.to_vec();
    }
    let mut out = Vec::new();
    for req in cleaned {
        let proto = advertised
            .iter()
            .find(|(n, _)| n == req)
            .map(|(_, p)| p.clone())
            .unwrap_or_else(|| {
                if req == "cdp" {
                    "cdp".to_owned()
                } else {
                    "tcp".to_owned()
                }
            });
        out.push((req.to_owned(), proto));
    }
    out
}

fn build_url(base_url: &str, path: &str, tenant: Option<&str>, wait: u64) -> String {
    let mut qs = Vec::new();
    if let Some(t) = tenant {
        qs.push(format!(
            "tenant={}",
            utf8_percent_encode(t, NON_ALPHANUMERIC)
        ));
    }
    if wait > 0 {
        qs.push(format!("wait={wait}"));
    }
    if qs.is_empty() {
        format!("{}{}", base_url.trim_end_matches('/'), path)
    } else {
        format!(
            "{}{}?{}",
            base_url.trim_end_matches('/'),
            path,
            qs.join("&")
        )
    }
}
