use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use brevity_core::error::BrevityError;

use crate::control::crypto::MasterKey;

pub const DEFAULT_GIT_MAX_PUSH_BYTES: u64 = 134_217_728;

#[derive(Debug, Clone)]
pub struct Config {
    pub bind_addr: String,
    pub pgproxy_bind_addr: String,
    pub s3_gateway_bind_addr: String,
    pub fs_grpc_bind_addr: String,
    pub tls_cert_path: Option<PathBuf>,
    pub tls_key_path: Option<PathBuf>,
    pub database_url: String,
    pub pg_admin_url: String,
    pub s3_endpoint: String,
    pub s3_bucket: String,
    pub s3_access_key: String,
    pub s3_secret_key: String,
    pub s3_region: String,
    pub fs_root: PathBuf,
    pub git_root: PathBuf,
    pub git_bin: String,
    pub git_max_push_bytes: u64,
    pub recovery_dir: PathBuf,
    pub pgbackrest_stanza: String,
    pub pgbackrest_bin: String,
    pub pg_bin_dir: Option<PathBuf>,
    pub root_key: String,
    pub master_key: MasterKey,
    pub cors_origins: Vec<String>,
}

impl Config {
    pub fn from_env() -> Result<Self, BrevityError> {
        let master_hex = required_env("BREVITY_MASTER_KEY")?;
        let master_key = MasterKey::from_hex(&master_hex)?;
        let root_key = required_env("BREVITY_ROOT_KEY")?;
        if root_key.is_empty() {
            return Err(BrevityError::Validation(
                "BREVITY_ROOT_KEY must not be empty".to_owned(),
            ));
        }

        Ok(Self {
            bind_addr: env::var("BREVITY_BIND_ADDR")
                .unwrap_or_else(|_| "127.0.0.1:8080".to_owned()),
            pgproxy_bind_addr: env::var("BREVITY_PGPROXY_BIND_ADDR")
                .unwrap_or_else(|_| "127.0.0.1:5433".to_owned()),
            s3_gateway_bind_addr: env::var("BREVITY_S3_GATEWAY_BIND_ADDR")
                .unwrap_or_else(|_| "127.0.0.1:9001".to_owned()),
            fs_grpc_bind_addr: env::var("BREVITY_FS_GRPC_BIND_ADDR")
                .unwrap_or_else(|_| "127.0.0.1:50051".to_owned()),
            tls_cert_path: env::var("BREVITY_TLS_CERT").ok().map(PathBuf::from),
            tls_key_path: env::var("BREVITY_TLS_KEY").ok().map(PathBuf::from),
            database_url: required_env("BREVITY_DATABASE_URL")?,
            pg_admin_url: required_env("BREVITY_PG_ADMIN_URL")?,
            s3_endpoint: required_env("BREVITY_S3_ENDPOINT")?,
            s3_bucket: required_env("BREVITY_S3_BUCKET")?,
            s3_access_key: required_env("BREVITY_S3_ACCESS_KEY")?,
            s3_secret_key: required_env("BREVITY_S3_SECRET_KEY")?,
            s3_region: env::var("BREVITY_S3_REGION").unwrap_or_else(|_| "us-east-1".to_owned()),
            fs_root: PathBuf::from(
                env::var("BREVITY_FS_ROOT").unwrap_or_else(|_| "./.local/fs".to_owned()),
            ),
            git_root: PathBuf::from(
                env::var("BREVITY_GIT_ROOT").unwrap_or_else(|_| "./.local/git".to_owned()),
            ),
            git_bin: env::var("BREVITY_GIT_BIN").unwrap_or_else(|_| "git".to_owned()),
            git_max_push_bytes: env::var("BREVITY_GIT_MAX_PUSH_BYTES")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|&v| v > 0)
                .unwrap_or(DEFAULT_GIT_MAX_PUSH_BYTES),
            recovery_dir: PathBuf::from(
                env::var("BREVITY_RECOVERY_DIR").unwrap_or_else(|_| "./.local/recovery".to_owned()),
            ),
            pgbackrest_stanza: env::var("BREVITY_PGBACKREST_STANZA")
                .unwrap_or_else(|_| "brevity".to_owned()),
            pgbackrest_bin: env::var("BREVITY_PGBACKREST_BIN")
                .unwrap_or_else(|_| "pgbackrest".to_owned()),
            pg_bin_dir: env::var("BREVITY_PG_BIN_DIR").ok().map(PathBuf::from),
            root_key,
            master_key,
            cors_origins: env::var("BREVITY_CORS_ORIGINS")
                .unwrap_or_else(|_| "http://localhost:6623,http://127.0.0.1:6623".to_owned())
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect(),
        })
    }

    pub fn ensure_local_dirs(&self) -> Result<(), BrevityError> {
        ensure_dir_0700(&self.fs_root)?;
        ensure_dir_0700(&self.git_root)?;
        ensure_dir_0700(&self.recovery_dir)?;
        Ok(())
    }
}

pub fn ensure_dir_0700(path: &Path) -> Result<(), BrevityError> {
    fs::create_dir_all(path).map_err(|e| {
        BrevityError::Internal(format!("failed to create dir {}: {e}", path.display()))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|e| {
            BrevityError::Internal(format!(
                "failed to set permissions on {}: {e}",
                path.display()
            ))
        })?;
    }
    Ok(())
}

fn required_env(key: &str) -> Result<String, BrevityError> {
    env::var(key).map_err(|_| BrevityError::Validation(format!("missing required env var {key}")))
}
