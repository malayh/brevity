mod client;

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use anyhow::{anyhow, Result};
use chrono::{Duration, Utc};
use clap::{Parser, Subcommand};
use reqwest::Method;
use serde_json::json;

use brevity_core::auth::{AppScope, Capability};
use brevity_core::ids::{AppSlug, BucketName};
use brevity_core::manifest::Manifest;

use crate::client::{ApiClient, CliConfig};

#[derive(Debug, Parser)]
#[command(name = "brevity", about = "Brevity system of records CLI")]
struct Cli {
    #[arg(long, env = "BREVITY_URL", global = true)]
    url: Option<String>,
    #[arg(long, env = "BREVITY_TOKEN", global = true)]
    token: Option<String>,
    #[arg(long, env = "BREVITY_CONFIG", global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    Login {
        #[arg(long)]
        email: Option<String>,
        #[arg(long)]
        password: Option<String>,
        #[arg(long)]
        root_key: Option<String>,
    },
    Tenant {
        #[command(subcommand)]
        action: TenantAction,
    },
    Token {
        #[command(subcommand)]
        action: TokenAction,
    },
    Audit {
        #[command(subcommand)]
        action: AuditAction,
    },
    Apply {
        file: PathBuf,
        #[arg(long)]
        tenant: Option<String>,
    },
    Status {
        app: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
    },
    Db {
        #[command(subcommand)]
        action: DbAction,
    },
    Blob {
        #[command(subcommand)]
        action: BlobAction,
    },
    Fs {
        #[command(subcommand)]
        action: FsAction,
    },
    Mount {
        mountpoint: PathBuf,
        #[arg(long)]
        app: Option<String>,
        #[arg(long, default_value = "http://127.0.0.1:50051")]
        grpc_url: String,
        #[arg(long, default_value_t = 1)]
        cache_ttl: u64,
    },
    Recovery {
        #[command(subcommand)]
        action: RecoveryAction,
    },
}

#[derive(Debug, Subcommand)]
enum RecoveryAction {
    Start {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        target: String,
        #[arg(long)]
        app: Option<String>,
    },
    Status {
        #[arg(long)]
        tenant: String,
        job_id: String,
    },
    Promote {
        #[arg(long)]
        tenant: String,
        job_id: String,
    },
    Cleanup {
        #[arg(long)]
        tenant: String,
        job_id: String,
    },
}

#[derive(Debug, Subcommand)]
enum FsAction {
    Ls {
        app: String,
        path: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
    },
    Cat {
        app: String,
        path: String,
        #[arg(long)]
        tenant: Option<String>,
    },
    Put {
        app: String,
        path: String,
        file: PathBuf,
        #[arg(long)]
        tenant: Option<String>,
    },
    Rm {
        app: String,
        path: String,
        #[arg(long)]
        tenant: Option<String>,
    },
    Mkdir {
        app: String,
        path: String,
        #[arg(long)]
        tenant: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum BlobAction {
    Ls {
        app: String,
        bucket: String,
        #[arg(long)]
        prefix: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
    },
    Put {
        app: String,
        bucket: String,
        key: String,
        file: PathBuf,
        #[arg(long)]
        content_type: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
    },
    Get {
        app: String,
        bucket: String,
        key: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long)]
        tenant: Option<String>,
    },
    Rm {
        app: String,
        bucket: String,
        key: String,
        #[arg(long)]
        tenant: Option<String>,
    },
    Presign {
        app: String,
        bucket: String,
        key: String,
        #[arg(long, default_value = "GET")]
        method: String,
        #[arg(long, default_value_t = 900)]
        ttl_secs: i64,
        #[arg(long)]
        tenant: Option<String>,
    },
    Env {
        #[arg(long)]
        app: String,
        #[arg(long, default_value_t = 9001)]
        s3_port: u16,
        #[arg(long)]
        tenant: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum DbAction {
    Schema {
        app: String,
        #[arg(long)]
        tenant: Option<String>,
    },
    Query {
        app: String,
        sql: String,
        #[arg(long)]
        params: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
    },
    Url {
        #[arg(long)]
        app: Option<String>,
        #[arg(long, default_value_t = 5433)]
        pg_port: u16,
    },
}

#[derive(Debug, Subcommand)]
enum TenantAction {
    Create { slug: String },
    Ls,
}

#[derive(Debug, Subcommand)]
enum TokenAction {
    Create {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        agent: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        apps: String,
        #[arg(long, value_delimiter = ',')]
        caps: Vec<String>,
        #[arg(long)]
        expires_in_hours: Option<i64>,
    },
    Ls {
        #[arg(long)]
        tenant: String,
    },
    Revoke {
        #[arg(long)]
        tenant: String,
        token_id: String,
    },
}

#[derive(Debug, Subcommand)]
enum AuditAction {
    Tail {
        #[arg(long)]
        tenant: String,
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let cfg_path = match cli.config {
        Some(p) => p,
        None => CliConfig::default_path()?,
    };
    let mut cfg = CliConfig::load(&cfg_path)?;
    let url = cli.url.unwrap_or_else(|| cfg.url.clone());
    let token = cli.token.or_else(|| cfg.token.clone());

    match cli.command {
        Command::Login {
            email,
            password,
            root_key,
        } => {
            let resolved_token = if let Some(key) = root_key {
                key
            } else {
                let email =
                    email.ok_or_else(|| anyhow!("provide --root-key or --email and --password"))?;
                let password =
                    password.ok_or_else(|| anyhow!("provide --password with --email"))?;
                let client = ApiClient::new(url.clone(), None)?;
                let resp = client
                    .request(
                        Method::POST,
                        "/v1/auth/login",
                        Some(json!({ "email": email, "password": password })),
                        false,
                    )
                    .await?;
                resp.get("token")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow!("missing token in login response"))?
                    .to_owned()
            };

            cfg.url = url;
            cfg.token = Some(resolved_token);
            cfg.save(&cfg_path)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "status": "ok",
                    "url": cfg.url,
                    "config": cfg_path.display().to_string()
                }))?
            );
        }
        Command::Tenant { action } => {
            let client = ApiClient::new(url, token)?;
            let resp = match action {
                TenantAction::Create { slug } => {
                    client
                        .request(
                            Method::POST,
                            "/v1/tenants",
                            Some(json!({ "slug": slug })),
                            true,
                        )
                        .await?
                }
                TenantAction::Ls => {
                    client
                        .request(Method::GET, "/v1/tenants", None, true)
                        .await?
                }
            };
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
        Command::Token { action } => {
            let client = ApiClient::new(url, token)?;
            let resp = match action {
                TokenAction::Create {
                    tenant,
                    agent,
                    name,
                    apps,
                    caps,
                    expires_in_hours,
                } => {
                    let app_scopes = AppScope::parse_spec(&apps)?;
                    let capabilities = caps
                        .iter()
                        .map(|c| c.trim().parse::<Capability>())
                        .collect::<Result<Vec<_>, _>>()?;
                    let expires_at =
                        expires_in_hours.map(|hours| Utc::now() + Duration::hours(hours));
                    client
                        .request(
                            Method::POST,
                            &format!("/v1/tenants/{tenant}/tokens"),
                            Some(json!({
                                "agent_id": agent,
                                "name": name,
                                "app_scopes": app_scopes,
                                "capabilities": capabilities,
                                "expires_at": expires_at,
                            })),
                            true,
                        )
                        .await?
                }
                TokenAction::Ls { tenant } => {
                    client
                        .request(
                            Method::GET,
                            &format!("/v1/tenants/{tenant}/tokens"),
                            None,
                            true,
                        )
                        .await?
                }
                TokenAction::Revoke { tenant, token_id } => {
                    client
                        .request(
                            Method::DELETE,
                            &format!("/v1/tenants/{tenant}/tokens/{token_id}"),
                            None,
                            true,
                        )
                        .await?
                }
            };
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
        Command::Audit { action } => {
            let client = ApiClient::new(url, token)?;
            let resp = match action {
                AuditAction::Tail { tenant, limit } => {
                    client
                        .request(
                            Method::GET,
                            &format!("/v1/tenants/{tenant}/audit?limit={limit}"),
                            None,
                            true,
                        )
                        .await?
                }
            };
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
        Command::Apply { file, tenant } => {
            let resolved = Manifest::from_file(&file)?;
            let client = ApiClient::new(url, token)?;
            let path = match tenant {
                Some(t) => format!("/v1/apps/apply?tenant={t}"),
                None => "/v1/apps/apply".to_owned(),
            };
            let body = serde_json::to_value(&resolved)?;
            let resp = client
                .request(Method::POST, &path, Some(body), true)
                .await?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
        Command::Status { app, tenant } => {
            let client = ApiClient::new(url, token)?;
            let base_path = match app {
                Some(a) => format!("/v1/apps/{a}"),
                None => "/v1/apps".to_owned(),
            };
            let path = match tenant {
                Some(t) => format!("{base_path}?tenant={t}"),
                None => base_path,
            };
            let resp = client.request(Method::GET, &path, None, true).await?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
        Command::Db { action } => match action {
            DbAction::Schema { app, tenant } => {
                let client = ApiClient::new(url, token)?;
                let path = match tenant {
                    Some(t) => format!("/v1/apps/{app}/db/schema?tenant={t}"),
                    None => format!("/v1/apps/{app}/db/schema"),
                };
                let resp = client.request(Method::GET, &path, None, true).await?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
            DbAction::Query {
                app,
                sql,
                params,
                tenant,
            } => {
                let client = ApiClient::new(url, token)?;
                let parsed_params: serde_json::Value = match params {
                    Some(raw) => serde_json::from_str(&raw)?,
                    None => json!([]),
                };
                let path = match tenant {
                    Some(t) => format!("/v1/apps/{app}/db/sql?tenant={t}"),
                    None => format!("/v1/apps/{app}/db/sql"),
                };
                let resp = client
                    .request(
                        Method::POST,
                        &path,
                        Some(json!({ "sql": sql, "params": parsed_params })),
                        true,
                    )
                    .await?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
            DbAction::Url { app, pg_port } => {
                let tok = token.filter(|t| !t.is_empty()).ok_or_else(|| {
                    anyhow!("not authenticated: set BREVITY_TOKEN or run brevity login")
                })?;
                let parsed = reqwest::Url::parse(&url)?;
                let host = parsed.host_str().unwrap_or("127.0.0.1");
                let db = app.unwrap_or_else(|| "brevity".to_owned());
                println!("postgresql://brevity:{tok}@{host}:{pg_port}/{db}?sslmode=require");
            }
        },
        Command::Blob { action } => match action {
            BlobAction::Ls {
                app,
                bucket,
                prefix,
                tenant,
            } => {
                let client = ApiClient::new(url, token)?;
                let mut qs = Vec::new();
                if let Some(t) = tenant {
                    qs.push(format!("tenant={t}"));
                }
                if let Some(p) = prefix {
                    qs.push(format!("prefix={p}"));
                }
                let path = if qs.is_empty() {
                    format!("/v1/apps/{app}/blobs/{bucket}")
                } else {
                    format!("/v1/apps/{app}/blobs/{bucket}?{}", qs.join("&"))
                };
                let resp = client.request(Method::GET, &path, None, true).await?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
            BlobAction::Put {
                app,
                bucket,
                key,
                file,
                content_type,
                tenant,
            } => {
                let client = ApiClient::new(url, token)?;
                let data = fs::read(&file)?;
                let path = match tenant {
                    Some(t) => format!("/v1/apps/{app}/blobs/{bucket}/{key}?tenant={t}"),
                    None => format!("/v1/apps/{app}/blobs/{bucket}/{key}"),
                };
                let resp = client
                    .request_raw(
                        Method::PUT,
                        &path,
                        Some(data),
                        content_type.as_deref().or(Some("application/octet-stream")),
                    )
                    .await?;
                let json_val: serde_json::Value = resp.json().await?;
                println!("{}", serde_json::to_string_pretty(&json_val)?);
            }
            BlobAction::Get {
                app,
                bucket,
                key,
                output,
                tenant,
            } => {
                let client = ApiClient::new(url, token)?;
                let path = match tenant {
                    Some(t) => format!("/v1/apps/{app}/blobs/{bucket}/{key}?tenant={t}"),
                    None => format!("/v1/apps/{app}/blobs/{bucket}/{key}"),
                };
                let resp = client.request_raw(Method::GET, &path, None, None).await?;
                let bytes = resp.bytes().await?;
                if let Some(out_path) = output {
                    fs::write(out_path, &bytes)?;
                } else {
                    std::io::stdout().write_all(&bytes)?;
                }
            }
            BlobAction::Rm {
                app,
                bucket,
                key,
                tenant,
            } => {
                let client = ApiClient::new(url, token)?;
                let path = match tenant {
                    Some(t) => format!("/v1/apps/{app}/blobs/{bucket}/{key}?tenant={t}"),
                    None => format!("/v1/apps/{app}/blobs/{bucket}/{key}"),
                };
                let _ = client
                    .request_raw(Method::DELETE, &path, None, None)
                    .await?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "deleted": key }))?
                );
            }
            BlobAction::Presign {
                app,
                bucket,
                key,
                method,
                ttl_secs,
                tenant,
            } => {
                let client = ApiClient::new(url, token)?;
                let path = match tenant {
                    Some(t) => format!("/v1/apps/{app}/blobs/{bucket}/{key}/presign?tenant={t}"),
                    None => format!("/v1/apps/{app}/blobs/{bucket}/{key}/presign"),
                };
                let resp = client
                    .request(
                        Method::POST,
                        &path,
                        Some(json!({ "method": method, "ttl_secs": ttl_secs })),
                        true,
                    )
                    .await?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
            BlobAction::Env {
                app,
                s3_port,
                tenant,
            } => {
                let client = ApiClient::new(url.clone(), token)?;
                let app_slug = AppSlug::parse(&app)?;
                let path = match tenant {
                    Some(t) => format!("/v1/apps/{app}?tenant={t}"),
                    None => format!("/v1/apps/{app}"),
                };
                let detail = client.request(Method::GET, &path, None, true).await?;
                let parsed = reqwest::Url::parse(&url)?;
                let host = parsed.host_str().unwrap_or("127.0.0.1");
                let scheme = parsed.scheme();
                println!("export AWS_ENDPOINT_URL={scheme}://{host}:{s3_port}");
                println!("export AWS_REGION=us-east-1");
                if let Some(buckets) = detail["buckets"].as_array() {
                    for b in buckets {
                        if let Some(name) = b["name"].as_str() {
                            if let Ok(bname) = BucketName::parse(name) {
                                let vbucket = app_slug.s3_virtual_bucket(&bname);
                                let env_key = name.replace('-', "_").to_ascii_uppercase();
                                println!("export BREVITY_BUCKET_{env_key}={vbucket}");
                            }
                        }
                    }
                }
            }
        },
        Command::Fs { action } => match action {
            FsAction::Ls { app, path, tenant } => {
                let client = ApiClient::new(url, token)?;
                let mut qs = Vec::new();
                if let Some(t) = tenant {
                    qs.push(format!("tenant={t}"));
                }
                if let Some(p) = path {
                    qs.push(format!("path={p}"));
                }
                let endpoint = if qs.is_empty() {
                    format!("/v1/apps/{app}/fs/list")
                } else {
                    format!("/v1/apps/{app}/fs/list?{}", qs.join("&"))
                };
                let resp = client.request(Method::GET, &endpoint, None, true).await?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
            FsAction::Cat { app, path, tenant } => {
                let client = ApiClient::new(url, token)?;
                let clean = path.trim_start_matches('/');
                let endpoint = match tenant {
                    Some(t) => format!("/v1/apps/{app}/fs/file/{clean}?tenant={t}"),
                    None => format!("/v1/apps/{app}/fs/file/{clean}"),
                };
                let resp = client
                    .request_raw(Method::GET, &endpoint, None, None)
                    .await?;
                let bytes = resp.bytes().await?;
                std::io::stdout().write_all(&bytes)?;
            }
            FsAction::Put {
                app,
                path,
                file,
                tenant,
            } => {
                let client = ApiClient::new(url, token)?;
                let clean = path.trim_start_matches('/');
                let data = fs::read(&file)?;
                let endpoint = match tenant {
                    Some(t) => format!("/v1/apps/{app}/fs/file/{clean}?tenant={t}"),
                    None => format!("/v1/apps/{app}/fs/file/{clean}"),
                };
                let resp = client
                    .request_raw(Method::PUT, &endpoint, Some(data), None)
                    .await?;
                let val: serde_json::Value = resp.json().await?;
                println!("{}", serde_json::to_string_pretty(&val)?);
            }
            FsAction::Rm { app, path, tenant } => {
                let client = ApiClient::new(url, token)?;
                let clean = path.trim_start_matches('/');
                let endpoint = match tenant {
                    Some(t) => format!("/v1/apps/{app}/fs/file/{clean}?tenant={t}"),
                    None => format!("/v1/apps/{app}/fs/file/{clean}"),
                };
                let _ = client
                    .request_raw(Method::DELETE, &endpoint, None, None)
                    .await?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "deleted": clean }))?
                );
            }
            FsAction::Mkdir { app, path, tenant } => {
                let client = ApiClient::new(url, token)?;
                let clean = path.trim_start_matches('/');
                let endpoint = match tenant {
                    Some(t) => format!("/v1/apps/{app}/fs/mkdir/{clean}?tenant={t}"),
                    None => format!("/v1/apps/{app}/fs/mkdir/{clean}"),
                };
                let resp = client.request(Method::POST, &endpoint, None, true).await?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
        },
        Command::Mount {
            mountpoint,
            app,
            grpc_url,
            cache_ttl,
        } => {
            #[cfg(target_os = "linux")]
            {
                let tok = token.filter(|t| !t.is_empty()).ok_or_else(|| {
                    anyhow!("not authenticated: set BREVITY_TOKEN or run brevity login")
                })?;
                fs::create_dir_all(&mountpoint)?;
                let mut handle = brevity_cli::mount::start_mount(
                    &mountpoint,
                    &grpc_url,
                    tok,
                    app,
                    std::time::Duration::from_secs(cache_ttl),
                )
                .await?;
                tokio::select! {
                    res = &mut handle => {
                        res?;
                    }
                    _ = tokio::signal::ctrl_c() => {
                        handle.unmount().await?;
                    }
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (mountpoint, app, grpc_url, cache_ttl);
                return Err(anyhow!(
                    "FUSE mount is only supported on Linux; use `brevity fs`"
                ));
            }
        }
        Command::Recovery { action } => {
            let client = ApiClient::new(url, token)?;
            let resp = match action {
                RecoveryAction::Start {
                    tenant,
                    target,
                    app,
                } => {
                    client
                        .request(
                            Method::POST,
                            &format!("/v1/tenants/{tenant}/recovery"),
                            Some(json!({ "target_time": target, "app": app })),
                            true,
                        )
                        .await?
                }
                RecoveryAction::Status { tenant, job_id } => {
                    client
                        .request(
                            Method::GET,
                            &format!("/v1/tenants/{tenant}/recovery/{job_id}"),
                            None,
                            true,
                        )
                        .await?
                }
                RecoveryAction::Promote { tenant, job_id } => {
                    client
                        .request(
                            Method::POST,
                            &format!("/v1/tenants/{tenant}/recovery/{job_id}/promote"),
                            None,
                            true,
                        )
                        .await?
                }
                RecoveryAction::Cleanup { tenant, job_id } => {
                    client
                        .request(
                            Method::DELETE,
                            &format!("/v1/tenants/{tenant}/recovery/{job_id}"),
                            None,
                            true,
                        )
                        .await?
                }
            };
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
    }

    Ok(())
}
