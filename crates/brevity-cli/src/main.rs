mod client;

use std::path::PathBuf;

use anyhow::{anyhow, Result};
use chrono::{Duration, Utc};
use clap::{Parser, Subcommand};
use reqwest::Method;
use serde_json::json;

use brevity_core::auth::{AppScope, Capability};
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
    }

    Ok(())
}
