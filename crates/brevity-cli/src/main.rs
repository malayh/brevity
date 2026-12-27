mod client;
mod repo;
mod wizard;

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use anyhow::{anyhow, Result};
use chrono::{Duration, Utc};
use clap::{Parser, Subcommand};
use reqwest::Method;
use serde_json::json;

use brevity_core::auth::{AppScope, Capability, MachineScope};
use brevity_core::ids::{AppSlug, BucketName, MachineSlug, MachineTag};
use brevity_core::machine_config::{MachinePolicy, MachinePreset};
use brevity_core::manifest::Manifest;

use crate::client::{default_grpc_url_from_api, is_agent_token, ApiClient, CliConfig};
use crate::repo::{run_repo_action, RepoAction};
use crate::wizard::{run_login, run_machine_setup, LoginOpts, MachineSetupOpts};
use brevity_cli::machine::{
    attach, browse_cli, browser_ext, browser_host, client_exec, client_screen, client_tunnel,
    daemon, service,
};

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
        #[arg(long, env = "BREVITY_GRPC_URL")]
        grpc_url: Option<String>,
        #[arg(long, env = "BREVITY_TENANT")]
        tenant: Option<String>,
        #[arg(long)]
        token_name: Option<String>,
    },
    Auth {
        #[command(subcommand)]
        action: AuthAction,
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
    Repo {
        #[command(subcommand)]
        action: RepoAction,
    },
    Mount {
        mountpoint: PathBuf,
        #[arg(long, conflicts_with = "machine")]
        app: Option<String>,
        #[arg(long, conflicts_with = "app")]
        machine: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, env = "BREVITY_GRPC_URL")]
        grpc_url: Option<String>,
        #[arg(long, default_value_t = 1)]
        cache_ttl: u64,
    },
    Recovery {
        #[command(subcommand)]
        action: RecoveryAction,
    },
    Machine {
        #[command(subcommand)]
        action: MachineAction,
    },
}

#[derive(Debug, Subcommand)]
enum MachineAction {
    Token {
        #[command(subcommand)]
        action: MachineTokenAction,
    },
    Init {
        #[arg(long)]
        name: String,
        #[arg(long)]
        api_url: Option<String>,
        #[arg(long, env = "BREVITY_GRPC_URL")]
        grpc_url: Option<String>,
        #[arg(long, default_value = "none")]
        preset: String,
        #[arg(long, default_value_t = false)]
        ephemeral: bool,
        #[arg(short = 'f', long = "machine-config", env = "BREVITY_MACHINE_CONFIG")]
        machine_config: Option<PathBuf>,
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    Setup {
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        api_url: Option<String>,
        #[arg(long, env = "BREVITY_GRPC_URL")]
        grpc_url: Option<String>,
        #[arg(long = "join-token", env = "BREVITY_JOIN_TOKEN")]
        join_token: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long)]
        preset: Option<String>,
        #[arg(long, default_value_t = false)]
        no_service: bool,
        #[arg(short = 'y', long = "non-interactive", default_value_t = false)]
        non_interactive: bool,
        #[arg(long, default_value_t = false)]
        force: bool,
        #[arg(short = 'f', long = "machine-config", env = "BREVITY_MACHINE_CONFIG")]
        machine_config: Option<PathBuf>,
    },
    Test {
        #[arg(short = 'f', long = "machine-config", env = "BREVITY_MACHINE_CONFIG")]
        machine_config: Option<PathBuf>,
    },
    Join {
        #[arg(long = "join-token", env = "BREVITY_JOIN_TOKEN")]
        join_token: Option<String>,
        #[arg(short = 'f', long = "machine-config", env = "BREVITY_MACHINE_CONFIG")]
        machine_config: Option<PathBuf>,
    },
    Daemon {
        #[arg(short = 'f', long = "machine-config", env = "BREVITY_MACHINE_CONFIG")]
        machine_config: Option<PathBuf>,
        #[arg(long = "join-token", env = "BREVITY_JOIN_TOKEN")]
        join_token: Option<String>,
    },
    Reload {
        #[arg(short = 'f', long = "machine-config", env = "BREVITY_MACHINE_CONFIG")]
        machine_config: Option<PathBuf>,
    },
    Ls {
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        app: Option<String>,
        #[arg(long)]
        service: Option<String>,
    },
    Inspect {
        machine: String,
        #[arg(long)]
        tenant: Option<String>,
    },
    Ping {
        machine: String,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Revoke {
        machine: String,
        #[arg(long)]
        tenant: Option<String>,
    },
    Lease {
        #[command(subcommand)]
        action: MachineLeaseAction,
    },
    Service {
        #[command(subcommand)]
        action: MachineServiceAction,
    },
    Exec {
        machine: String,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
        #[arg(long)]
        cwd: Option<String>,
        #[arg(long)]
        timeout: Option<u64>,
        #[arg(long, default_value_t = false)]
        shell: bool,
        #[arg(long = "env")]
        env_vars: Vec<String>,
        #[arg(trailing_var_arg = true, required = true)]
        cmd: Vec<String>,
    },
    Shell {
        machine: String,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
        #[arg(long)]
        cwd: Option<String>,
        #[arg(trailing_var_arg = true)]
        cmd: Vec<String>,
    },
    Fs {
        #[command(subcommand)]
        action: MachineFsAction,
    },
    Tunnel {
        machine: String,
        #[arg(long)]
        service: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        local: String,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Browser {
        machine: String,
        #[arg(long)]
        browser: Option<String>,
        #[arg(long, default_value_t = false)]
        list: bool,
        #[arg(long, default_value_t = 9222)]
        local_port: u16,
        #[arg(long)]
        headless: Option<bool>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Browse {
        #[command(subcommand)]
        action: MachineBrowseAction,
    },
    BrowserExt {
        #[command(subcommand)]
        action: MachineBrowserExtAction,
    },
    #[command(hide = true)]
    BrowserHost {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        _args: Vec<String>,
    },
    Screen {
        #[command(subcommand)]
        action: MachineScreenAction,
    },
    Clipboard {
        #[command(subcommand)]
        action: MachineClipboardAction,
    },
    Attach {
        machine: String,
        #[arg(long)]
        mount: Option<PathBuf>,
        #[arg(long, value_delimiter = ',', default_value = "all")]
        services: Vec<String>,
        #[arg(long)]
        lease: Option<i64>,
        #[arg(long, default_value = "all")]
        lease_surface: String,
        #[arg(long)]
        manifest_out: Option<PathBuf>,
        #[arg(long, env = "BREVITY_GRPC_URL")]
        grpc_url: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
}

#[derive(Debug, Subcommand)]
enum MachineBrowseAction {
    Tabs {
        machine: String,
        #[arg(long)]
        browser: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Open {
        machine: String,
        #[arg(value_name = "TARGET_URL")]
        target_url: String,
        #[arg(long)]
        wait_ms: Option<u64>,
        #[arg(long)]
        browser: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Close {
        machine: String,
        #[arg(long)]
        tab: Option<String>,
        #[arg(long)]
        browser: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Navigate {
        machine: String,
        #[arg(value_name = "TARGET_URL")]
        target_url: String,
        #[arg(long)]
        tab: Option<String>,
        #[arg(long)]
        wait_ms: Option<u64>,
        #[arg(long)]
        browser: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Read {
        machine: String,
        #[arg(long)]
        tab: Option<String>,
        #[arg(long, default_value = "full")]
        mode: String,
        #[arg(long)]
        selector: Option<String>,
        #[arg(long, default_value_t = 16000)]
        max_chars: u32,
        #[arg(long)]
        browser: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    ScrollRead {
        machine: String,
        #[arg(long)]
        tab: Option<String>,
        #[arg(long, default_value_t = 3)]
        steps: u32,
        #[arg(long, default_value = "down")]
        direction: String,
        #[arg(long)]
        distance: Option<u32>,
        #[arg(long, default_value_t = 1200)]
        dwell_min: u32,
        #[arg(long, default_value_t = 3200)]
        dwell_max: u32,
        #[arg(long)]
        selector: Option<String>,
        #[arg(long, default_value_t = 16000)]
        max_chars: u32,
        #[arg(long)]
        browser: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Click {
        machine: String,
        #[arg(long)]
        tab: Option<String>,
        #[arg(long = "ref")]
        target_ref: Option<String>,
        #[arg(long)]
        selector: Option<String>,
        #[arg(long)]
        x: Option<f64>,
        #[arg(long)]
        y: Option<f64>,
        #[arg(long, default_value = "left")]
        button: String,
        #[arg(long, default_value_t = false)]
        double: bool,
        #[arg(long)]
        browser: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Type {
        machine: String,
        text: String,
        #[arg(long)]
        tab: Option<String>,
        #[arg(long = "ref")]
        target_ref: Option<String>,
        #[arg(long)]
        selector: Option<String>,
        #[arg(long, default_value_t = false)]
        clear: bool,
        #[arg(long, default_value_t = false)]
        enter: bool,
        #[arg(long)]
        browser: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Scroll {
        machine: String,
        #[arg(long)]
        tab: Option<String>,
        #[arg(long, default_value_t = 500, allow_hyphen_values = true)]
        dy: i32,
        #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
        dx: i32,
        #[arg(long)]
        x: Option<f64>,
        #[arg(long)]
        y: Option<f64>,
        #[arg(long)]
        browser: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Key {
        machine: String,
        key: String,
        #[arg(long)]
        tab: Option<String>,
        #[arg(long, value_delimiter = ',')]
        modifiers: Vec<String>,
        #[arg(long)]
        browser: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Shot {
        machine: String,
        #[arg(long)]
        tab: Option<String>,
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,
        #[arg(long, default_value = "png")]
        format: String,
        #[arg(long, default_value_t = 85)]
        quality: u32,
        #[arg(long, default_value_t = false)]
        full_page: bool,
        #[arg(long)]
        browser: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
}

#[derive(Debug, Subcommand)]
enum MachineBrowserExtAction {
    Install {
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long = "browser-dir")]
        browser_dirs: Vec<PathBuf>,
    },
    Uninstall {
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long = "browser-dir")]
        browser_dirs: Vec<PathBuf>,
    },
    Status {
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
enum MachineScreenAction {
    Info {
        machine: String,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Shot {
        machine: String,
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,
        #[arg(long, default_value = "png")]
        format: String,
        #[arg(long, default_value_t = 80)]
        quality: u32,
        #[arg(long, default_value_t = 0)]
        max_width: u32,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Click {
        machine: String,
        x: i32,
        y: i32,
        #[arg(long, default_value = "left")]
        button: String,
        #[arg(long, default_value_t = false)]
        double: bool,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Type {
        machine: String,
        text: String,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Key {
        machine: String,
        #[arg(required = true)]
        keys: Vec<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Vnc {
        machine: String,
        #[arg(long, default_value = "127.0.0.1:5901")]
        local: String,
        #[arg(long, default_value_t = false)]
        view_only: bool,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
}

#[derive(Debug, Subcommand)]
enum MachineClipboardAction {
    Get {
        machine: String,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    Set {
        machine: String,
        text: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
}

#[derive(Debug, Subcommand)]
enum MachineFsAction {
    Ls {
        machine: String,
        path: Option<String>,
        #[arg(long)]
        tenant: Option<String>,
    },
    Cat {
        machine: String,
        path: String,
        #[arg(long)]
        tenant: Option<String>,
    },
    Put {
        machine: String,
        path: String,
        file: PathBuf,
        #[arg(long)]
        tenant: Option<String>,
    },
    Rm {
        machine: String,
        path: String,
        #[arg(long, default_value_t = false)]
        recursive: bool,
        #[arg(long)]
        tenant: Option<String>,
    },
    Mkdir {
        machine: String,
        path: String,
        #[arg(long)]
        tenant: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum MachineTokenAction {
    Create {
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "*")]
        apps: String,
        #[arg(long, value_delimiter = ',')]
        forced_tags: Vec<String>,
        #[arg(long, default_value_t = false)]
        ephemeral_only: bool,
        #[arg(long)]
        max_uses: Option<i32>,
        #[arg(long)]
        expires_in_hours: Option<i64>,
    },
    Ls {
        #[arg(long)]
        tenant: Option<String>,
    },
    Revoke {
        #[arg(long)]
        tenant: Option<String>,
        id: String,
    },
}

#[derive(Debug, Subcommand)]
enum MachineLeaseAction {
    Acquire {
        machine: String,
        #[arg(long, default_value = "all")]
        surface: String,
        #[arg(long, default_value_t = 300)]
        ttl: i64,
        #[arg(long, default_value = "")]
        reason: String,
        #[arg(long)]
        tenant: Option<String>,
    },
    Ls {
        machine: String,
        #[arg(long)]
        tenant: Option<String>,
    },
    Release {
        machine: String,
        #[arg(long, default_value = "all")]
        surface: String,
        #[arg(long, default_value_t = false)]
        force: bool,
        #[arg(long)]
        tenant: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum MachineServiceAction {
    Install {
        #[arg(short = 'f', long = "machine-config", env = "BREVITY_MACHINE_CONFIG")]
        machine_config: Option<PathBuf>,
    },
    Uninstall,
}

#[derive(Debug, Subcommand)]
enum RecoveryAction {
    Start {
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long)]
        target: String,
        #[arg(long)]
        app: Option<String>,
    },
    Status {
        #[arg(long)]
        tenant: Option<String>,
        job_id: String,
    },
    Promote {
        #[arg(long)]
        tenant: Option<String>,
        job_id: String,
    },
    Cleanup {
        #[arg(long)]
        tenant: Option<String>,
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
enum AuthAction {
    Status,
    Tokens {
        #[command(subcommand)]
        action: AuthTokenAction,
    },
}

#[derive(Debug, Subcommand)]
enum AuthTokenAction {
    Ls,
    Revoke { token_id: String },
}

#[derive(Debug, Subcommand)]
enum TenantAction {
    Create { slug: String },
    Ls,
    Use { slug: String },
}

#[derive(Debug, Subcommand)]
enum TokenAction {
    Create {
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long)]
        agent: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        apps: String,
        #[arg(long, default_value = "inherit_apps")]
        machines: String,
        #[arg(long, value_delimiter = ',')]
        caps: Vec<String>,
        #[arg(long)]
        expires_in_hours: Option<i64>,
    },
    Ls {
        #[arg(long)]
        tenant: Option<String>,
    },
    Revoke {
        #[arg(long)]
        tenant: Option<String>,
        token_id: String,
    },
}

#[derive(Debug, Subcommand)]
enum AuditAction {
    Tail {
        #[arg(long)]
        tenant: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let cli = Cli::parse();
    let is_machine_local = matches!(
        cli.command,
        Command::Machine {
            action: MachineAction::Init { .. }
                | MachineAction::Test { .. }
                | MachineAction::Join { .. }
                | MachineAction::Daemon { .. }
                | MachineAction::Reload { .. }
                | MachineAction::Service { .. }
        }
    );
    let cli_config_arg = cli.config.clone();
    let cfg_path = match cli.config {
        Some(p) => p,
        None => CliConfig::default_path()?,
    };
    let cfg = if is_machine_local {
        CliConfig::default()
    } else {
        CliConfig::load(&cfg_path)?
    };
    let explicit_url = cli.url;
    let url = explicit_url.clone().unwrap_or_else(|| cfg.url.clone());
    let token = cli.token.or_else(|| cfg.token.clone());
    let default_tenant = std::env::var("BREVITY_TENANT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| cfg.tenant.clone());
    let default_grpc_url = std::env::var("BREVITY_GRPC_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            if url == cfg.url {
                cfg.grpc_url.clone()
            } else {
                None
            }
        })
        .unwrap_or_else(|| default_grpc_url_from_api(&url));
    let agent_tok = is_agent_token(token.as_deref());
    let effective_tenant = |explicit: Option<String>| -> Option<String> {
        explicit.or_else(|| {
            if agent_tok {
                None
            } else {
                default_tenant.clone()
            }
        })
    };

    match cli.command {
        Command::Login {
            email,
            password,
            root_key,
            grpc_url,
            tenant,
            token_name,
        } => {
            let out = run_login(LoginOpts {
                url: explicit_url,
                grpc_url,
                email,
                password,
                root_key,
                tenant,
                token_name,
                cfg,
                cfg_path,
            })
            .await?;
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Command::Auth { action } => match action {
            AuthAction::Status => {
                let mut out = json!({
                    "url": url,
                    "grpc_url": default_grpc_url,
                    "tenant": default_tenant,
                    "config": cfg_path.display().to_string(),
                    "authenticated": token.as_deref().is_some_and(|t| !t.is_empty()),
                });
                if token.as_deref().is_some_and(|t| !t.is_empty()) && !agent_tok {
                    let client = ApiClient::new(url, token)?;
                    if let Ok(me) = client.request(Method::GET, "/v1/auth/me", None, true).await {
                        out["user"] = me.get("user").cloned().unwrap_or(serde_json::Value::Null);
                        out["tenants"] = me
                            .get("tenants")
                            .cloned()
                            .unwrap_or(serde_json::Value::Null);
                    }
                }
                println!("{}", serde_json::to_string_pretty(&out)?);
            }
            AuthAction::Tokens { action } => {
                let client = ApiClient::new(url, token)?;
                let resp = match action {
                    AuthTokenAction::Ls => {
                        client
                            .request(Method::GET, "/v1/auth/tokens", None, true)
                            .await?
                    }
                    AuthTokenAction::Revoke { token_id } => {
                        client
                            .request(
                                Method::DELETE,
                                &format!("/v1/auth/tokens/{token_id}"),
                                None,
                                true,
                            )
                            .await?
                    }
                };
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
        },
        Command::Tenant { action } => match action {
            TenantAction::Create { slug } => {
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
                let resp = client
                    .request(
                        Method::POST,
                        "/v1/tenants",
                        Some(json!({ "slug": slug })),
                        true,
                    )
                    .await?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
            TenantAction::Ls => {
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
                let resp = client
                    .request(Method::GET, "/v1/tenants", None, true)
                    .await?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
            TenantAction::Use { slug } => {
                let mut updated = cfg;
                updated.tenant = Some(slug.clone());
                updated.save(&cfg_path)?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "status": "ok",
                        "tenant": slug,
                        "config": cfg_path.display().to_string(),
                    }))?
                );
            }
        },
        Command::Token { action } => {
            let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
            let resp = match action {
                TokenAction::Create {
                    tenant,
                    agent,
                    name,
                    apps,
                    machines,
                    caps,
                    expires_in_hours,
                } => {
                    let tenant = require_tenant(tenant, &default_tenant)?;
                    let app_scopes = AppScope::parse_spec(&apps)?;
                    let machine_scopes = MachineScope::parse_spec(&machines)?;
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
                                "machine_scopes": machine_scopes,
                                "capabilities": capabilities,
                                "expires_at": expires_at,
                            })),
                            true,
                        )
                        .await?
                }
                TokenAction::Ls { tenant } => {
                    let tenant = require_tenant(tenant, &default_tenant)?;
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
                    let tenant = require_tenant(tenant, &default_tenant)?;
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
            let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
            let resp = match action {
                AuditAction::Tail { tenant, limit } => {
                    let tenant = require_tenant(tenant, &default_tenant)?;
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
            let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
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
            let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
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
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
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
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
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
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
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
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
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
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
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
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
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
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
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
                let client = ApiClient::with_tenant(url.clone(), token, default_tenant.clone())?;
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
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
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
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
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
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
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
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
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
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
                let clean = path.trim_start_matches('/');
                let endpoint = match tenant {
                    Some(t) => format!("/v1/apps/{app}/fs/mkdir/{clean}?tenant={t}"),
                    None => format!("/v1/apps/{app}/fs/mkdir/{clean}"),
                };
                let resp = client.request(Method::POST, &endpoint, None, true).await?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
        },
        Command::Repo { action } => {
            run_repo_action(action, url, token, default_tenant.clone()).await?;
        }
        Command::Mount {
            mountpoint,
            app,
            machine,
            tenant,
            grpc_url,
            cache_ttl,
        } => {
            let resolved_grpc = grpc_url.unwrap_or_else(|| default_grpc_url.clone());
            let resolved_tenant = effective_tenant(tenant);
            #[cfg(target_os = "linux")]
            {
                let tok = token.filter(|t| !t.is_empty()).ok_or_else(|| {
                    anyhow!("not authenticated: set BREVITY_TOKEN or run brevity login")
                })?;
                fs::create_dir_all(&mountpoint)?;
                let mut handle = brevity_cli::mount::start_mount_full(
                    &mountpoint,
                    &resolved_grpc,
                    tok,
                    app,
                    machine,
                    resolved_tenant,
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
                let _ = (
                    mountpoint,
                    app,
                    machine,
                    resolved_tenant,
                    resolved_grpc,
                    cache_ttl,
                );
                return Err(anyhow!(
                    "FUSE mount is only supported on Linux; use `brevity fs` or `brevity machine fs`"
                ));
            }
        }
        Command::Recovery { action } => {
            let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
            let resp = match action {
                RecoveryAction::Start {
                    tenant,
                    target,
                    app,
                } => {
                    let tenant = require_tenant(tenant, &default_tenant)?;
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
                    let tenant = require_tenant(tenant, &default_tenant)?;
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
                    let tenant = require_tenant(tenant, &default_tenant)?;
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
                    let tenant = require_tenant(tenant, &default_tenant)?;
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
        Command::Machine { action } => match action {
            MachineAction::Token { action } => {
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
                let resp = match action {
                    MachineTokenAction::Create {
                        tenant,
                        name,
                        apps,
                        forced_tags,
                        ephemeral_only,
                        max_uses,
                        expires_in_hours,
                    } => {
                        let tenant = require_tenant(tenant, &default_tenant)?;
                        let app_scopes = AppScope::parse_spec(&apps)?;
                        let mut valid_tags = Vec::new();
                        for t in forced_tags {
                            let tag = MachineTag::parse(t.trim())?;
                            valid_tags.push(tag.as_str().to_owned());
                        }
                        let expires_at =
                            expires_in_hours.map(|hours| Utc::now() + Duration::hours(hours));
                        client
                            .request(
                                Method::POST,
                                &format!("/v1/tenants/{tenant}/machine-tokens"),
                                Some(json!({
                                    "name": name,
                                    "app_scopes": app_scopes,
                                    "forced_tags": valid_tags,
                                    "ephemeral_only": ephemeral_only,
                                    "max_uses": max_uses,
                                    "expires_at": expires_at,
                                })),
                                true,
                            )
                            .await?
                    }
                    MachineTokenAction::Ls { tenant } => {
                        let tenant = require_tenant(tenant, &default_tenant)?;
                        client
                            .request(
                                Method::GET,
                                &format!("/v1/tenants/{tenant}/machine-tokens"),
                                None,
                                true,
                            )
                            .await?
                    }
                    MachineTokenAction::Revoke { tenant, id } => {
                        let tenant = require_tenant(tenant, &default_tenant)?;
                        client
                            .request(
                                Method::DELETE,
                                &format!("/v1/tenants/{tenant}/machine-tokens/{id}"),
                                None,
                                true,
                            )
                            .await?
                    }
                };
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
            MachineAction::Init {
                name,
                api_url,
                grpc_url,
                preset,
                ephemeral,
                machine_config,
                force,
            } => {
                let slug = MachineSlug::parse(&name)?;
                let preset_val = match preset.as_str() {
                    "none" => MachinePreset::None,
                    "full" => MachinePreset::Full,
                    _ => return Err(anyhow!("preset must be 'none' or 'full'")),
                };
                let target_path = resolve_machine_config_path(machine_config, &cli_config_arg)?;
                if target_path.exists() && !force {
                    return Err(anyhow!(
                        "{} already exists (pass --force to overwrite)",
                        target_path.display()
                    ));
                }
                if let Some(parent) = target_path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent)?;
                    }
                }
                let resolved_api = api_url.unwrap_or(url);
                let resolved_grpc =
                    grpc_url.unwrap_or_else(|| default_grpc_url_from_api(&resolved_api));
                let content = MachinePolicy::default_template(
                    &slug,
                    &resolved_api,
                    &resolved_grpc,
                    preset_val,
                    ephemeral,
                );
                fs::write(&target_path, content)?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "status": "ok",
                        "config": target_path.display().to_string(),
                        "machine": slug.as_str(),
                        "preset": preset,
                    }))?
                );
            }
            MachineAction::Setup {
                name,
                api_url,
                grpc_url,
                join_token,
                tenant,
                preset,
                no_service,
                non_interactive,
                force,
                machine_config,
            } => {
                let target_path = resolve_machine_config_path(machine_config, &cli_config_arg)?;
                let out = run_machine_setup(MachineSetupOpts {
                    name,
                    api_url: api_url.or(explicit_url),
                    grpc_url,
                    join_token,
                    tenant,
                    preset,
                    no_service,
                    non_interactive,
                    force,
                    target_path,
                    saved_cfg: cfg,
                    saved_token: token,
                    saved_tenant: default_tenant,
                })
                .await?;
                println!("{}", serde_json::to_string_pretty(&out)?);
            }
            MachineAction::Test { machine_config } => {
                let target_path = resolve_machine_config_path(machine_config, &cli_config_arg)?;
                let summary = daemon::test_config(&target_path)?;
                println!("{}", serde_json::to_string_pretty(&summary)?);
            }
            MachineAction::Join {
                join_token,
                machine_config,
            } => {
                let resolved_join = join_token
                    .or_else(|| {
                        token
                            .as_deref()
                            .filter(|t| t.starts_with("brv_join_"))
                            .map(ToOwned::to_owned)
                    })
                    .ok_or_else(|| {
                        anyhow!("provide --join-token brv_join_... (or --token brv_join_... / BREVITY_JOIN_TOKEN)")
                    })?;
                let target_path = resolve_machine_config_path(machine_config, &cli_config_arg)?;
                let policy = daemon::load_policy(&target_path)?;
                let creds = daemon::enroll(&policy, &resolved_join, true).await?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "status": "enrolled",
                        "machine_id": creds.machine_id,
                        "tenant": creds.tenant_slug,
                        "slug": creds.slug,
                        "credentials_file": policy.credentials_file.display().to_string(),
                    }))?
                );
            }
            MachineAction::Daemon {
                machine_config,
                join_token,
            } => {
                let target_path = resolve_machine_config_path(machine_config, &cli_config_arg)?;
                daemon::run_daemon(target_path, join_token, None).await?;
            }
            MachineAction::Reload { machine_config } => {
                let target_path = resolve_machine_config_path(machine_config, &cli_config_arg)?;
                let res = daemon::reload_daemon(&target_path)?;
                println!("{}", serde_json::to_string_pretty(&res)?);
            }
            MachineAction::Ls {
                tenant,
                status,
                tag,
                app,
                service,
            } => {
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
                let mut qs = Vec::new();
                if let Some(t) = tenant {
                    qs.push(format!("tenant={t}"));
                }
                if let Some(s) = status {
                    qs.push(format!("status={s}"));
                }
                if let Some(t) = tag {
                    qs.push(format!("tag={t}"));
                }
                if let Some(a) = app {
                    qs.push(format!("app={a}"));
                }
                if let Some(s) = service {
                    qs.push(format!("service={s}"));
                }
                let path = if qs.is_empty() {
                    "/v1/machines".to_owned()
                } else {
                    format!("/v1/machines?{}", qs.join("&"))
                };
                let resp = client.request(Method::GET, &path, None, true).await?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
            MachineAction::Inspect { machine, tenant } => {
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
                let path = match tenant {
                    Some(t) => format!("/v1/machines/{machine}?tenant={t}"),
                    None => format!("/v1/machines/{machine}"),
                };
                let resp = client.request(Method::GET, &path, None, true).await?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
            MachineAction::Ping {
                machine,
                tenant,
                wait,
            } => {
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
                let mut qs = Vec::new();
                if let Some(t) = tenant {
                    qs.push(format!("tenant={t}"));
                }
                if wait > 0 {
                    qs.push(format!("wait={wait}"));
                }
                let path = if qs.is_empty() {
                    format!("/v1/machines/{machine}/ping")
                } else {
                    format!("/v1/machines/{machine}/ping?{}", qs.join("&"))
                };
                let resp = client.request(Method::POST, &path, None, true).await?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
            MachineAction::Revoke { machine, tenant } => {
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
                let path = match tenant {
                    Some(t) => format!("/v1/machines/{machine}?tenant={t}"),
                    None => format!("/v1/machines/{machine}"),
                };
                let resp = client.request(Method::DELETE, &path, None, true).await?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
            MachineAction::Lease { action } => {
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
                match action {
                    MachineLeaseAction::Acquire {
                        machine,
                        surface,
                        ttl,
                        reason,
                        tenant,
                    } => {
                        let path = match tenant {
                            Some(t) => format!("/v1/machines/{machine}/leases?tenant={t}"),
                            None => format!("/v1/machines/{machine}/leases"),
                        };
                        let resp = client
                            .request(
                                Method::POST,
                                &path,
                                Some(json!({
                                    "surface": surface,
                                    "ttl_secs": ttl,
                                    "reason": reason,
                                })),
                                true,
                            )
                            .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineLeaseAction::Ls { machine, tenant } => {
                        let path = match tenant {
                            Some(t) => format!("/v1/machines/{machine}/leases?tenant={t}"),
                            None => format!("/v1/machines/{machine}/leases"),
                        };
                        let resp = client.request(Method::GET, &path, None, true).await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineLeaseAction::Release {
                        machine,
                        surface,
                        force,
                        tenant,
                    } => {
                        let mut qs = Vec::new();
                        if let Some(t) = tenant {
                            qs.push(format!("tenant={t}"));
                        }
                        if force {
                            qs.push("force=true".to_owned());
                        }
                        let path = if qs.is_empty() {
                            format!("/v1/machines/{machine}/leases/{surface}")
                        } else {
                            format!("/v1/machines/{machine}/leases/{surface}?{}", qs.join("&"))
                        };
                        let _ = client
                            .request_raw(Method::DELETE, &path, None, None)
                            .await?;
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&json!({
                                "released": surface,
                                "machine": machine,
                            }))?
                        );
                    }
                }
            }
            MachineAction::Service { action } => match action {
                MachineServiceAction::Install { machine_config } => {
                    let target_path = resolve_machine_config_path(machine_config, &cli_config_arg)?;
                    let res = service::install_service(&target_path)?;
                    println!("{}", serde_json::to_string_pretty(&res)?);
                }
                MachineServiceAction::Uninstall => {
                    let res = service::uninstall_service()?;
                    println!("{}", serde_json::to_string_pretty(&res)?);
                }
            },
            MachineAction::Exec {
                machine,
                tenant,
                wait,
                cwd,
                timeout,
                shell,
                env_vars,
                cmd,
            } => {
                let tok = token.filter(|t| !t.is_empty()).ok_or_else(|| {
                    anyhow!("not authenticated: set BREVITY_TOKEN or run brevity login")
                })?;
                let tenant = effective_tenant(tenant);
                let code = client_exec::run_exec_cli(client_exec::ExecCliOpts {
                    base_url: &url,
                    token: &tok,
                    machine: &machine,
                    tenant: tenant.as_deref(),
                    wait,
                    cwd: cwd.as_deref(),
                    timeout_secs: timeout,
                    shell,
                    env_pairs: &env_vars,
                    cmd: &cmd,
                })
                .await?;
                if code != 0 {
                    std::process::exit(code);
                }
            }
            MachineAction::Shell {
                machine,
                tenant,
                wait,
                cwd,
                cmd,
            } => {
                let tok = token.filter(|t| !t.is_empty()).ok_or_else(|| {
                    anyhow!("not authenticated: set BREVITY_TOKEN or run brevity login")
                })?;
                let tenant = effective_tenant(tenant);
                let code = client_exec::run_shell_cli(
                    &url,
                    &tok,
                    &machine,
                    tenant.as_deref(),
                    wait,
                    cwd.as_deref(),
                    &cmd,
                )
                .await?;
                if code != 0 {
                    std::process::exit(code);
                }
            }
            MachineAction::Fs { action } => {
                let client = ApiClient::with_tenant(url, token, default_tenant.clone())?;
                match action {
                    MachineFsAction::Ls {
                        machine,
                        path,
                        tenant,
                    } => {
                        let mut qs = Vec::new();
                        if let Some(t) = tenant {
                            qs.push(format!("tenant={t}"));
                        }
                        if let Some(p) = path {
                            qs.push(format!("path={p}"));
                        }
                        let ep = if qs.is_empty() {
                            format!("/v1/machines/{machine}/fs/list")
                        } else {
                            format!("/v1/machines/{machine}/fs/list?{}", qs.join("&"))
                        };
                        let resp = client.request(Method::GET, &ep, None, true).await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineFsAction::Cat {
                        machine,
                        path,
                        tenant,
                    } => {
                        let clean = path.trim_start_matches('/');
                        let ep = match tenant {
                            Some(t) => format!("/v1/machines/{machine}/fs/file/{clean}?tenant={t}"),
                            None => format!("/v1/machines/{machine}/fs/file/{clean}"),
                        };
                        let resp = client.request_raw(Method::GET, &ep, None, None).await?;
                        let bytes = resp.bytes().await?;
                        std::io::stdout().write_all(&bytes)?;
                    }
                    MachineFsAction::Put {
                        machine,
                        path,
                        file,
                        tenant,
                    } => {
                        let clean = path.trim_start_matches('/');
                        let data = fs::read(&file)?;
                        let ep = match tenant {
                            Some(t) => format!("/v1/machines/{machine}/fs/file/{clean}?tenant={t}"),
                            None => format!("/v1/machines/{machine}/fs/file/{clean}"),
                        };
                        let resp = client
                            .request_raw(Method::PUT, &ep, Some(data), None)
                            .await?;
                        let val: serde_json::Value = resp.json().await?;
                        println!("{}", serde_json::to_string_pretty(&val)?);
                    }
                    MachineFsAction::Rm {
                        machine,
                        path,
                        recursive,
                        tenant,
                    } => {
                        let clean = path.trim_start_matches('/');
                        let mut qs = Vec::new();
                        if let Some(t) = tenant {
                            qs.push(format!("tenant={t}"));
                        }
                        if recursive {
                            qs.push("recursive=true".to_owned());
                        }
                        let ep = if qs.is_empty() {
                            format!("/v1/machines/{machine}/fs/file/{clean}")
                        } else {
                            format!("/v1/machines/{machine}/fs/file/{clean}?{}", qs.join("&"))
                        };
                        let _ = client.request_raw(Method::DELETE, &ep, None, None).await?;
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&json!({ "deleted": clean }))?
                        );
                    }
                    MachineFsAction::Mkdir {
                        machine,
                        path,
                        tenant,
                    } => {
                        let clean = path.trim_start_matches('/');
                        let ep = match tenant {
                            Some(t) => {
                                format!("/v1/machines/{machine}/fs/mkdir/{clean}?tenant={t}")
                            }
                            None => format!("/v1/machines/{machine}/fs/mkdir/{clean}"),
                        };
                        let resp = client.request(Method::POST, &ep, None, true).await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                }
            }
            MachineAction::Tunnel {
                machine,
                service,
                remote,
                local,
                tenant,
                wait,
            } => {
                let tok = token.filter(|t| !t.is_empty()).ok_or_else(|| {
                    anyhow!("not authenticated: set BREVITY_TOKEN or run brevity login")
                })?;
                let target = match (&service, &remote) {
                    (Some(s), None) => client_tunnel::TunnelTarget::Service(s.clone()),
                    (None, Some(r)) => client_tunnel::TunnelTarget::Remote(r.clone()),
                    _ => return Err(anyhow!("provide exactly one of --service or --remote")),
                };
                let tenant = effective_tenant(tenant);
                let handle = client_tunnel::start_local_tunnel(
                    &url,
                    &tok,
                    &machine,
                    tenant.as_deref(),
                    wait,
                    target,
                    &local,
                )
                .await?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "machine": machine,
                        "local_addr": handle.local_addr,
                        "service": service,
                        "remote": remote,
                    }))?
                );
                let _ = tokio::signal::ctrl_c().await;
                handle.abort();
            }
            MachineAction::Browser {
                machine,
                browser,
                list,
                local_port,
                headless,
                tenant,
                wait,
            } => {
                let tok = token.filter(|t| !t.is_empty()).ok_or_else(|| {
                    anyhow!("not authenticated: set BREVITY_TOKEN or run brevity login")
                })?;
                let tenant = effective_tenant(tenant);
                if list {
                    let api = ApiClient::new(url.clone(), Some(tok))?;
                    let mut path = format!("/v1/machines/{machine}");
                    if let Some(ref t) = tenant {
                        path.push_str(&format!("?tenant={t}"));
                    }
                    let info = api.request(Method::GET, &path, None, true).await?;
                    let browsers = info
                        .pointer("/system_info/browsers")
                        .cloned()
                        .unwrap_or_else(|| json!([]));
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "machine": machine,
                            "browsers": browsers,
                        }))?
                    );
                } else {
                    let handle = client_tunnel::start_browser_proxy(
                        &url,
                        &tok,
                        &machine,
                        tenant.as_deref(),
                        wait,
                        local_port,
                        headless,
                        browser.as_deref(),
                    )
                    .await?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "machine": machine,
                            "browser": handle.browser,
                            "browser_id": handle.browser_id,
                            "mode": handle.mode,
                            "local_port": handle.local_port,
                            "remote_port": handle.remote_port,
                            "http_url": handle.http_url,
                            "ws_url": handle.ws_url,
                        }))?
                    );
                    let _ = tokio::signal::ctrl_c().await;
                    handle.task.abort();
                }
            }
            MachineAction::Browse { action } => {
                let tok = token.filter(|t| !t.is_empty()).ok_or_else(|| {
                    anyhow!("not authenticated: set BREVITY_TOKEN or run brevity login")
                })?;
                match action {
                    MachineBrowseAction::Tabs {
                        machine,
                        browser,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let resp = browse_cli::run_browse_action(browse_cli::BrowseActionOpts {
                            base_url: &url,
                            token: &tok,
                            machine: &machine,
                            tenant: tenant.as_deref(),
                            wait,
                            browser: browser.as_deref(),
                            action: "listTabs",
                            params: json!({}),
                            timeout_secs: 30,
                        })
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineBrowseAction::Open {
                        machine,
                        target_url,
                        wait_ms,
                        browser,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let mut params = json!({ "url": target_url });
                        if let Some(ms) = wait_ms {
                            params["wait_ms"] = json!(ms);
                        }
                        let resp = browse_cli::run_browse_action(browse_cli::BrowseActionOpts {
                            base_url: &url,
                            token: &tok,
                            machine: &machine,
                            tenant: tenant.as_deref(),
                            wait,
                            browser: browser.as_deref(),
                            action: "openTab",
                            params,
                            timeout_secs: 45,
                        })
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineBrowseAction::Close {
                        machine,
                        tab,
                        browser,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let mut params = json!({});
                        if let Some(t) = tab {
                            params["tab_id"] = json!(t);
                        }
                        let resp = browse_cli::run_browse_action(browse_cli::BrowseActionOpts {
                            base_url: &url,
                            token: &tok,
                            machine: &machine,
                            tenant: tenant.as_deref(),
                            wait,
                            browser: browser.as_deref(),
                            action: "closeTab",
                            params,
                            timeout_secs: 30,
                        })
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineBrowseAction::Navigate {
                        machine,
                        target_url,
                        tab,
                        wait_ms,
                        browser,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let mut params = json!({ "url": target_url });
                        if let Some(t) = tab {
                            params["tab_id"] = json!(t);
                        }
                        if let Some(ms) = wait_ms {
                            params["wait_ms"] = json!(ms);
                        }
                        let resp = browse_cli::run_browse_action(browse_cli::BrowseActionOpts {
                            base_url: &url,
                            token: &tok,
                            machine: &machine,
                            tenant: tenant.as_deref(),
                            wait,
                            browser: browser.as_deref(),
                            action: "navigate",
                            params,
                            timeout_secs: 45,
                        })
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineBrowseAction::Read {
                        machine,
                        tab,
                        mode,
                        selector,
                        max_chars,
                        browser,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let mut params = json!({ "mode": mode, "max_chars": max_chars });
                        if let Some(t) = tab {
                            params["tab_id"] = json!(t);
                        }
                        if let Some(s) = selector {
                            params["selector"] = json!(s);
                        }
                        let resp = browse_cli::run_browse_action(browse_cli::BrowseActionOpts {
                            base_url: &url,
                            token: &tok,
                            machine: &machine,
                            tenant: tenant.as_deref(),
                            wait,
                            browser: browser.as_deref(),
                            action: "readPage",
                            params,
                            timeout_secs: 45,
                        })
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineBrowseAction::ScrollRead {
                        machine,
                        tab,
                        steps,
                        direction,
                        distance,
                        dwell_min,
                        dwell_max,
                        selector,
                        max_chars,
                        browser,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let mut params = json!({
                            "steps": steps,
                            "direction": direction,
                            "dwell_min_ms": dwell_min,
                            "dwell_max_ms": dwell_max,
                            "max_chars": max_chars,
                        });
                        if let Some(t) = tab {
                            params["tab_id"] = json!(t);
                        }
                        if let Some(d) = distance {
                            params["distance_px"] = json!(d);
                        }
                        if let Some(s) = selector {
                            params["selector"] = json!(s);
                        }
                        let resp = browse_cli::run_browse_action(browse_cli::BrowseActionOpts {
                            base_url: &url,
                            token: &tok,
                            machine: &machine,
                            tenant: tenant.as_deref(),
                            wait,
                            browser: browser.as_deref(),
                            action: "scrollRead",
                            params,
                            timeout_secs: 115,
                        })
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineBrowseAction::Click {
                        machine,
                        tab,
                        target_ref,
                        selector,
                        x,
                        y,
                        button,
                        double,
                        browser,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let mut params = json!({
                            "button": button,
                            "clicks": if double { 2 } else { 1 },
                        });
                        if let Some(t) = tab {
                            params["tab_id"] = json!(t);
                        }
                        if let Some(r) = target_ref {
                            params["ref"] = json!(r);
                        }
                        if let Some(s) = selector {
                            params["selector"] = json!(s);
                        }
                        if let Some(xv) = x {
                            params["x"] = json!(xv);
                        }
                        if let Some(yv) = y {
                            params["y"] = json!(yv);
                        }
                        let resp = browse_cli::run_browse_action(browse_cli::BrowseActionOpts {
                            base_url: &url,
                            token: &tok,
                            machine: &machine,
                            tenant: tenant.as_deref(),
                            wait,
                            browser: browser.as_deref(),
                            action: "click",
                            params,
                            timeout_secs: 60,
                        })
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineBrowseAction::Type {
                        machine,
                        text,
                        tab,
                        target_ref,
                        selector,
                        clear,
                        enter,
                        browser,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let mut params = json!({
                            "text": text,
                            "clear": clear,
                            "press_enter": enter,
                        });
                        if let Some(t) = tab {
                            params["tab_id"] = json!(t);
                        }
                        if let Some(r) = target_ref {
                            params["ref"] = json!(r);
                        }
                        if let Some(s) = selector {
                            params["selector"] = json!(s);
                        }
                        let resp = browse_cli::run_browse_action(browse_cli::BrowseActionOpts {
                            base_url: &url,
                            token: &tok,
                            machine: &machine,
                            tenant: tenant.as_deref(),
                            wait,
                            browser: browser.as_deref(),
                            action: "type",
                            params,
                            timeout_secs: 90,
                        })
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineBrowseAction::Scroll {
                        machine,
                        tab,
                        dy,
                        dx,
                        x,
                        y,
                        browser,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let mut params = json!({ "dx": dx, "dy": dy });
                        if let Some(t) = tab {
                            params["tab_id"] = json!(t);
                        }
                        if let Some(xv) = x {
                            params["x"] = json!(xv);
                        }
                        if let Some(yv) = y {
                            params["y"] = json!(yv);
                        }
                        let resp = browse_cli::run_browse_action(browse_cli::BrowseActionOpts {
                            base_url: &url,
                            token: &tok,
                            machine: &machine,
                            tenant: tenant.as_deref(),
                            wait,
                            browser: browser.as_deref(),
                            action: "scroll",
                            params,
                            timeout_secs: 45,
                        })
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineBrowseAction::Key {
                        machine,
                        key,
                        tab,
                        modifiers,
                        browser,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let mut params = json!({ "key": key, "modifiers": modifiers });
                        if let Some(t) = tab {
                            params["tab_id"] = json!(t);
                        }
                        let resp = browse_cli::run_browse_action(browse_cli::BrowseActionOpts {
                            base_url: &url,
                            token: &tok,
                            machine: &machine,
                            tenant: tenant.as_deref(),
                            wait,
                            browser: browser.as_deref(),
                            action: "key",
                            params,
                            timeout_secs: 30,
                        })
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineBrowseAction::Shot {
                        machine,
                        tab,
                        output,
                        format,
                        quality,
                        full_page,
                        browser,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let mut params = json!({
                            "format": format,
                            "quality": quality,
                            "full_page": full_page,
                        });
                        if let Some(t) = tab {
                            params["tab_id"] = json!(t);
                        }
                        let resp = browse_cli::run_browse_action(browse_cli::BrowseActionOpts {
                            base_url: &url,
                            token: &tok,
                            machine: &machine,
                            tenant: tenant.as_deref(),
                            wait,
                            browser: browser.as_deref(),
                            action: "screenshot",
                            params,
                            timeout_secs: 60,
                        })
                        .await?;
                        if let Some(out_path) = output {
                            let meta = browse_cli::save_browse_screenshot(&resp, out_path)?;
                            println!("{}", serde_json::to_string_pretty(&meta)?);
                        } else {
                            println!("{}", serde_json::to_string_pretty(&resp)?);
                        }
                    }
                }
            }
            MachineAction::BrowserExt { action } => match action {
                MachineBrowserExtAction::Install { dir, browser_dirs } => {
                    let resp = browser_ext::install(dir, browser_dirs)?;
                    println!("{}", serde_json::to_string_pretty(&resp)?);
                }
                MachineBrowserExtAction::Uninstall { dir, browser_dirs } => {
                    let resp = browser_ext::uninstall(dir, browser_dirs)?;
                    println!("{}", serde_json::to_string_pretty(&resp)?);
                }
                MachineBrowserExtAction::Status { dir } => {
                    let resp = browser_ext::status(dir).await?;
                    println!("{}", serde_json::to_string_pretty(&resp)?);
                }
            },
            MachineAction::BrowserHost { .. } => {
                browser_host::run_browser_host().await?;
            }
            MachineAction::Screen { action } => {
                let tok = token.filter(|t| !t.is_empty()).ok_or_else(|| {
                    anyhow!("not authenticated: set BREVITY_TOKEN or run brevity login")
                })?;
                match action {
                    MachineScreenAction::Info {
                        machine,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let resp = client_screen::run_screen_info(
                            &url,
                            &tok,
                            &machine,
                            tenant.as_deref(),
                            wait,
                        )
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineScreenAction::Shot {
                        machine,
                        output,
                        format,
                        quality,
                        max_width,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        if let Some(meta) =
                            client_screen::run_screen_shot(client_screen::ScreenShotCliOpts {
                                base_url: &url,
                                token: &tok,
                                machine: &machine,
                                tenant: tenant.as_deref(),
                                wait,
                                format: &format,
                                quality,
                                max_width,
                                output,
                            })
                            .await?
                        {
                            println!("{}", serde_json::to_string_pretty(&meta)?);
                        }
                    }
                    MachineScreenAction::Click {
                        machine,
                        x,
                        y,
                        button,
                        double,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let action_name = if double { "double_click" } else { "click" };
                        let resp = client_screen::run_screen_input(
                            &url,
                            &tok,
                            &machine,
                            tenant.as_deref(),
                            wait,
                            json!({
                                "action": action_name,
                                "x": x,
                                "y": y,
                                "button": button,
                            }),
                        )
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineScreenAction::Type {
                        machine,
                        text,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let resp = client_screen::run_screen_input(
                            &url,
                            &tok,
                            &machine,
                            tenant.as_deref(),
                            wait,
                            json!({
                                "action": "type",
                                "text": text,
                            }),
                        )
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineScreenAction::Key {
                        machine,
                        keys,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let expanded = client_screen::expand_key_args(&keys);
                        let resp = client_screen::run_screen_input(
                            &url,
                            &tok,
                            &machine,
                            tenant.as_deref(),
                            wait,
                            json!({
                                "action": "key",
                                "keys": expanded,
                            }),
                        )
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineScreenAction::Vnc {
                        machine,
                        local,
                        view_only,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let handle = client_screen::start_vnc_proxy(
                            &url,
                            &tok,
                            &machine,
                            tenant.as_deref(),
                            wait,
                            view_only,
                            &local,
                        )
                        .await?;
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&json!({
                                "machine": machine,
                                "local_addr": handle.local_addr,
                                "view_only": view_only,
                            }))?
                        );
                        let _ = tokio::signal::ctrl_c().await;
                        handle.task.abort();
                    }
                }
            }
            MachineAction::Clipboard { action } => {
                let tok = token.filter(|t| !t.is_empty()).ok_or_else(|| {
                    anyhow!("not authenticated: set BREVITY_TOKEN or run brevity login")
                })?;
                match action {
                    MachineClipboardAction::Get {
                        machine,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let resp = client_screen::run_clipboard_get(
                            &url,
                            &tok,
                            &machine,
                            tenant.as_deref(),
                            wait,
                        )
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                    MachineClipboardAction::Set {
                        machine,
                        text,
                        tenant,
                        wait,
                    } => {
                        let tenant = effective_tenant(tenant);
                        let resp = client_screen::run_clipboard_set(
                            &url,
                            &tok,
                            &machine,
                            tenant.as_deref(),
                            wait,
                            text,
                        )
                        .await?;
                        println!("{}", serde_json::to_string_pretty(&resp)?);
                    }
                }
            }
            MachineAction::Attach {
                machine,
                mount,
                services,
                lease,
                lease_surface,
                manifest_out,
                grpc_url,
                tenant,
                wait,
            } => {
                let tok = token.filter(|t| !t.is_empty()).ok_or_else(|| {
                    anyhow!("not authenticated: set BREVITY_TOKEN or run brevity login")
                })?;
                let resolved_grpc = grpc_url.unwrap_or_else(|| default_grpc_url.clone());
                let tenant = effective_tenant(tenant);
                let session = attach::AttachSession::attach(attach::AttachOpts {
                    base_url: url,
                    grpc_url: resolved_grpc,
                    token: tok,
                    machine,
                    tenant,
                    wait,
                    mount,
                    services,
                    lease_secs: lease,
                    lease_surface,
                    manifest_out,
                })
                .await?;
                println!("{}", serde_json::to_string_pretty(&session.manifest)?);
                #[cfg(unix)]
                {
                    let mut sigterm =
                        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {}
                        _ = sigterm.recv() => {}
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = tokio::signal::ctrl_c().await;
                }
                session.shutdown().await;
            }
        },
    }

    Ok(())
}

fn require_tenant(explicit: Option<String>, default_tenant: &Option<String>) -> Result<String> {
    explicit.or_else(|| default_tenant.clone()).ok_or_else(|| {
        anyhow!("specify --tenant or run `brevity login` / `brevity tenant use <slug>`")
    })
}

fn resolve_machine_config_path(
    explicit: Option<PathBuf>,
    cli_config: &Option<PathBuf>,
) -> Result<PathBuf> {
    if let Some(p) = explicit {
        return Ok(p);
    }
    if std::env::var_os("BREVITY_CONFIG").is_none() {
        if let Some(p) = cli_config {
            return Ok(p.clone());
        }
    }
    daemon::default_config_path()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_open_and_navigate_do_not_clobber_global_url() {
        let parsed = Cli::try_parse_from([
            "brevity",
            "--url",
            "https://api.example.com",
            "machine",
            "browse",
            "open",
            "g14",
            "https://x.com/home",
        ])
        .unwrap();
        assert_eq!(parsed.url.as_deref(), Some("https://api.example.com"));
        match parsed.command {
            Command::Machine {
                action:
                    MachineAction::Browse {
                        action:
                            MachineBrowseAction::Open {
                                machine,
                                target_url,
                                ..
                            },
                    },
            } => {
                assert_eq!(machine, "g14");
                assert_eq!(target_url, "https://x.com/home");
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let nav = Cli::try_parse_from([
            "brevity",
            "--url",
            "https://api.example.com",
            "machine",
            "browse",
            "navigate",
            "g14",
            "https://x.com/notifications",
            "--tab",
            "42",
        ])
        .unwrap();
        assert_eq!(nav.url.as_deref(), Some("https://api.example.com"));
        match nav.command {
            Command::Machine {
                action:
                    MachineAction::Browse {
                        action:
                            MachineBrowseAction::Navigate {
                                machine,
                                target_url,
                                tab,
                                ..
                            },
                    },
            } => {
                assert_eq!(machine, "g14");
                assert_eq!(target_url, "https://x.com/notifications");
                assert_eq!(tab.as_deref(), Some("42"));
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }
}
