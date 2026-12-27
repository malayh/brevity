use std::fs;
use std::net::TcpListener as StdTcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use sqlx::postgres::PgConnectOptions;
use sqlx::{Connection, Executor, PgConnection};
use tokio::process::Command as AsyncCommand;
use uuid::Uuid;

use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, TenantUid};

use crate::config::{ensure_dir_0700, Config};
use crate::control::AppState;

struct ScratchGuard {
    child: Option<Child>,
    dirs: Vec<PathBuf>,
}

impl ScratchGuard {
    fn new(dirs: Vec<PathBuf>) -> Self {
        Self { child: None, dirs }
    }

    fn set_child(&mut self, child: Child) {
        self.child = Some(child);
    }

    fn stop_child(&mut self) {
        if let Some(mut child) = self.child.take() {
            let pid = child.id() as libc::pid_t;
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                }
            }
        }
    }
}

impl Drop for ScratchGuard {
    fn drop(&mut self) {
        self.stop_child();
        for dir in &self.dirs {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

pub struct PitrJobSpec {
    pub job_id: Uuid,
    pub tenant_id: Uuid,
    pub tenant_uid: TenantUid,
    pub app_slug: Option<AppSlug>,
    pub target_time: DateTime<Utc>,
    pub staging_name: String,
}

pub fn spawn_pitr_job(state: AppState, spec: PitrJobSpec) {
    tokio::spawn(async move {
        let _permit = match state.pitr_semaphore.clone().acquire_owned().await {
            Ok(p) => p,
            Err(_) => return,
        };
        let _ = sqlx::query("UPDATE recovery_jobs SET status = 'restoring' WHERE id = $1")
            .bind(spec.job_id)
            .execute(&state.control_pool)
            .await;

        match execute_pitr(&state, &spec).await {
            Ok(()) => {
                let _ = sqlx::query(
                    "UPDATE recovery_jobs SET status = 'ready', completed_at = now() WHERE id = $1",
                )
                .bind(spec.job_id)
                .execute(&state.control_pool)
                .await;
            }
            Err(err) => {
                tracing::error!("PITR job {} failed: {err}", spec.job_id);
                let _ = sqlx::query(
                    "UPDATE recovery_jobs SET status = 'failed', error = $2, completed_at = now() WHERE id = $1",
                )
                .bind(spec.job_id)
                .bind(err.to_string())
                .execute(&state.control_pool)
                .await;
            }
        }
    });
}

async fn execute_pitr(state: &AppState, spec: &PitrJobSpec) -> Result<(), BrevityError> {
    let short_id = &spec.job_id.simple().to_string()[..8];
    let job_dir = state.config.recovery_dir.join(spec.job_id.to_string());
    let pgdata = job_dir.join("pgdata");
    let sock_dir = PathBuf::from(format!("/tmp/brv_pitr_{short_id}"));
    let log_dir = job_dir.join("log");
    let spool_dir = job_dir.join("spool");
    let lock_dir = job_dir.join("lock");
    let conf_path = job_dir.join("pgbackrest.conf");
    let dump_path = job_dir.join("extract.dump");

    ensure_dir_0700(&job_dir)?;
    ensure_dir_0700(&sock_dir)?;
    let mut guard = ScratchGuard::new(vec![job_dir.clone(), sock_dir.clone()]);
    ensure_dir_0700(&pgdata)?;
    ensure_dir_0700(&log_dir)?;
    ensure_dir_0700(&spool_dir)?;
    ensure_dir_0700(&lock_dir)?;

    let abs_pgdata = fs::canonicalize(&pgdata)
        .map_err(|e| BrevityError::Internal(format!("canonicalize pgdata: {e}")))?;
    let abs_sock = fs::canonicalize(&sock_dir)
        .map_err(|e| BrevityError::Internal(format!("canonicalize sock: {e}")))?;
    let abs_log = fs::canonicalize(&log_dir)
        .map_err(|e| BrevityError::Internal(format!("canonicalize log: {e}")))?;
    let abs_spool = fs::canonicalize(&spool_dir)
        .map_err(|e| BrevityError::Internal(format!("canonicalize spool: {e}")))?;
    let abs_lock = fs::canonicalize(&lock_dir)
        .map_err(|e| BrevityError::Internal(format!("canonicalize lock: {e}")))?;
    let abs_conf = fs::canonicalize(&job_dir)
        .map_err(|e| BrevityError::Internal(format!("canonicalize job dir: {e}")))?
        .join("pgbackrest.conf");

    write_pgbackrest_conf(
        &state.config,
        &conf_path,
        &abs_pgdata,
        &abs_log,
        &abs_spool,
        &abs_lock,
    )?;

    flush_wal_archive(&state.admin_pool).await;

    let db_name = spec.tenant_uid.pg_db_name();
    let target_str = spec
        .target_time
        .format("%Y-%m-%d %H:%M:%S%.6f+00")
        .to_string();
    let run_restore = |include_db: bool| {
        let mut cmd = AsyncCommand::new(&state.config.pgbackrest_bin);
        cmd.arg(format!("--config={}", abs_conf.display()))
            .arg(format!("--stanza={}", state.config.pgbackrest_stanza))
            .arg("--type=time")
            .arg(format!("--target={target_str}"))
            .arg("--target-action=promote")
            .arg("--process-max=4");
        if include_db {
            cmd.arg(format!("--db-include={db_name}"));
        } else {
            cmd.arg("--delta");
        }
        cmd.arg(format!("--pg1-path={}", abs_pgdata.display()))
            .arg("restore");
        cmd
    };

    let mut restore_out = run_restore(true)
        .output()
        .await
        .map_err(|e| BrevityError::Internal(format!("spawn pgbackrest restore failed: {e}")))?;
    if !restore_out.status.success() {
        let stderr = String::from_utf8_lossy(&restore_out.stderr);
        let stdout = String::from_utf8_lossy(&restore_out.stdout);
        if stderr.contains("[080]") || stdout.contains("[080]") {
            restore_out = run_restore(false).output().await.map_err(|e| {
                BrevityError::Internal(format!("spawn pgbackrest restore retry failed: {e}"))
            })?;
        }
    }
    if !restore_out.status.success() {
        return Err(BrevityError::Internal(format!(
            "pgbackrest restore failed: {}{}",
            String::from_utf8_lossy(&restore_out.stdout),
            String::from_utf8_lossy(&restore_out.stderr)
        )));
    }

    ensure_dir_0700(&abs_pgdata)?;
    let port = pick_free_port()?;
    let postgres_bin = resolve_pg_bin(&state.config, "postgres");
    let pg_log = job_dir.join("postgres.log");
    let log_file = fs::File::create(&pg_log)
        .map_err(|e| BrevityError::Internal(format!("create postgres log: {e}")))?;
    let log_err = log_file
        .try_clone()
        .map_err(|e| BrevityError::Internal(format!("clone postgres log: {e}")))?;

    let child = Command::new(&postgres_bin)
        .arg("-D")
        .arg(&abs_pgdata)
        .arg("-p")
        .arg(port.to_string())
        .arg("-k")
        .arg(&abs_sock)
        .arg("-c")
        .arg("listen_addresses=")
        .arg("-c")
        .arg("archive_mode=off")
        .arg("-c")
        .arg("shared_buffers=64MB")
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err))
        .spawn()
        .map_err(|e| {
            BrevityError::Internal(format!(
                "spawn ephemeral postgres ({}) failed: {e}",
                postgres_bin.display()
            ))
        })?;
    guard.set_child(child);

    let (live_host, live_port, admin_user, admin_pass) = parse_pg_dsn(&state.config.pg_admin_url)?;
    wait_for_promotion(
        &mut guard,
        &abs_sock,
        port,
        &admin_user,
        &admin_pass,
        &pg_log,
    )
    .await?;

    let pg_dump_bin = resolve_pg_bin(&state.config, "pg_dump");
    let pg_restore_bin = resolve_pg_bin(&state.config, "pg_restore");

    match &spec.app_slug {
        Some(app) => {
            let eph_opts = PgConnectOptions::new()
                .socket(&abs_sock)
                .port(port)
                .username(&admin_user)
                .password(&admin_pass)
                .database(&db_name);
            let mut eph_conn = PgConnection::connect_with(&eph_opts).await.map_err(|e| {
                BrevityError::Internal(format!("connect ephemeral tenant db {db_name} failed: {e}"))
            })?;
            let rename_sql = format!(
                r#"ALTER SCHEMA "{}" RENAME TO "{}""#,
                app.as_str(),
                spec.staging_name
            );
            eph_conn.execute(rename_sql.as_str()).await.map_err(|e| {
                BrevityError::Internal(format!("ephemeral schema rename failed: {e}"))
            })?;
            drop(eph_conn);

            run_pg_cmd(
                &pg_dump_bin,
                &admin_pass,
                &[
                    "-h",
                    abs_sock.to_str().unwrap_or("/tmp"),
                    "-p",
                    &port.to_string(),
                    "-U",
                    &admin_user,
                    "-d",
                    &db_name,
                    "-n",
                    &spec.staging_name,
                    "--no-owner",
                    "--no-privileges",
                    "-Fc",
                    "-f",
                    dump_path.to_str().unwrap_or("extract.dump"),
                ],
            )
            .await?;

            run_pg_cmd(
                &pg_restore_bin,
                &admin_pass,
                &[
                    "-h",
                    &live_host,
                    "-p",
                    &live_port.to_string(),
                    "-U",
                    &admin_user,
                    "-d",
                    &db_name,
                    "--no-owner",
                    "--no-privileges",
                    dump_path.to_str().unwrap_or("extract.dump"),
                ],
            )
            .await?;

            let mut live_opts = PgConnectOptions::new()
                .host(&live_host)
                .port(live_port)
                .username(&admin_user)
                .password(&admin_pass)
                .database(&db_name);
            live_opts = live_opts.database(&db_name);
            let mut live_conn = PgConnection::connect_with(&live_opts).await.map_err(|e| {
                BrevityError::Internal(format!("connect live tenant db {db_name} failed: {e}"))
            })?;
            let b_ro = spec.tenant_uid.app_group_role(app, "ro");
            let grant_stmts = [
                format!(
                    r#"GRANT USAGE ON SCHEMA "{}" TO "{b_ro}""#,
                    spec.staging_name
                ),
                format!(
                    r#"GRANT SELECT ON ALL TABLES IN SCHEMA "{}" TO "{b_ro}""#,
                    spec.staging_name
                ),
            ];
            for stmt in grant_stmts {
                let _ = live_conn.execute(stmt.as_str()).await;
            }
        }
        None => {
            let create_db = format!(r#"CREATE DATABASE "{}""#, spec.staging_name);
            state
                .admin_pool
                .execute(create_db.as_str())
                .await
                .map_err(|e| BrevityError::Internal(format!("create staging db failed: {e}")))?;

            run_pg_cmd(
                &pg_dump_bin,
                &admin_pass,
                &[
                    "-h",
                    abs_sock.to_str().unwrap_or("/tmp"),
                    "-p",
                    &port.to_string(),
                    "-U",
                    &admin_user,
                    "-d",
                    &db_name,
                    "--no-owner",
                    "--no-privileges",
                    "-Fc",
                    "-f",
                    dump_path.to_str().unwrap_or("extract.dump"),
                ],
            )
            .await?;

            run_pg_cmd(
                &pg_restore_bin,
                &admin_pass,
                &[
                    "-h",
                    &live_host,
                    "-p",
                    &live_port.to_string(),
                    "-U",
                    &admin_user,
                    "-d",
                    &spec.staging_name,
                    "--no-owner",
                    "--no-privileges",
                    dump_path.to_str().unwrap_or("extract.dump"),
                ],
            )
            .await?;
        }
    }

    guard.stop_child();
    Ok(())
}

async fn wait_for_promotion(
    guard: &mut ScratchGuard,
    sock_dir: &Path,
    port: u16,
    user: &str,
    pass: &str,
    pg_log: &Path,
) -> Result<(), BrevityError> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let opts = PgConnectOptions::new()
        .socket(sock_dir)
        .port(port)
        .username(user)
        .password(pass)
        .database("postgres");
    while Instant::now() < deadline {
        if let Some(child) = guard.child.as_mut() {
            if let Ok(Some(status)) = child.try_wait() {
                let log_tail = fs::read_to_string(pg_log).unwrap_or_default();
                return Err(BrevityError::Internal(format!(
                    "ephemeral postgres exited early ({status}): {log_tail}"
                )));
            }
        }
        if let Ok(mut conn) = PgConnection::connect_with(&opts).await {
            if let Ok(in_recovery) = sqlx::query_scalar::<_, bool>("SELECT pg_is_in_recovery()")
                .fetch_one(&mut conn)
                .await
            {
                if !in_recovery {
                    return Ok(());
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let log_tail = fs::read_to_string(pg_log).unwrap_or_default();
    Err(BrevityError::Internal(format!(
        "ephemeral postgres did not promote within 60s: {log_tail}"
    )))
}

fn write_pgbackrest_conf(
    config: &Config,
    conf_path: &Path,
    pgdata: &Path,
    log_dir: &Path,
    spool_dir: &Path,
    lock_dir: &Path,
) -> Result<(), BrevityError> {
    let content = render_pgbackrest_conf(config, pgdata, log_dir, spool_dir, lock_dir, |key| {
        std::env::var(key).ok().filter(|v| !v.is_empty())
    })?;
    fs::write(conf_path, content)
        .map_err(|e| BrevityError::Internal(format!("write pgbackrest.conf failed: {e}")))
}

fn render_pgbackrest_conf(
    config: &Config,
    pgdata: &Path,
    log_dir: &Path,
    spool_dir: &Path,
    lock_dir: &Path,
    env_lookup: impl Fn(&str) -> Option<String>,
) -> Result<String, BrevityError> {
    let endpoint =
        env_lookup("BREVITY_BACKUP_S3_ENDPOINT").unwrap_or_else(|| config.s3_endpoint.clone());
    let bucket = env_lookup("BREVITY_BACKUP_S3_BUCKET").unwrap_or_else(|| config.s3_bucket.clone());
    let region = env_lookup("BREVITY_BACKUP_S3_REGION").unwrap_or_else(|| config.s3_region.clone());
    let ak =
        env_lookup("BREVITY_BACKUP_S3_ACCESS_KEY").unwrap_or_else(|| config.s3_access_key.clone());
    let sk =
        env_lookup("BREVITY_BACKUP_S3_SECRET_KEY").unwrap_or_else(|| config.s3_secret_key.clone());
    let raw_path = env_lookup("BREVITY_BACKUP_S3_PATH").unwrap_or_else(|| "/pgbackrest".to_owned());
    let repo_path = if raw_path.starts_with('/') {
        raw_path
    } else {
        format!("/{raw_path}")
    };
    let uri_style = env_lookup("BREVITY_BACKUP_S3_URI_STYLE").unwrap_or_else(|| "path".to_owned());

    let parsed = reqwest::Url::parse(&endpoint)
        .map_err(|e| BrevityError::Internal(format!("invalid s3 endpoint: {e}")))?;
    let scheme = parsed.scheme();
    let host = parsed.host_str().unwrap_or("127.0.0.1");
    let port = parsed.port_or_known_default().unwrap_or(9000);
    let verify_tls = if scheme == "https" { "y" } else { "n" };

    Ok(format!(
        "[global]\n\
         repo1-type=s3\n\
         repo1-path={repo_path}\n\
         repo1-s3-bucket={bucket}\n\
         repo1-s3-endpoint={scheme}://{host}\n\
         repo1-s3-port={port}\n\
         repo1-s3-region={region}\n\
         repo1-s3-uri-style={uri_style}\n\
         repo1-s3-verify-tls={verify_tls}\n\
         repo1-s3-key={ak}\n\
         repo1-s3-key-secret={sk}\n\
         archive-async=n\n\
         log-path={log}\n\
         spool-path={spool}\n\
         lock-path={lock}\n\n\
         [{stanza}]\n\
         pg1-path={pgdata}\n",
        log = log_dir.display(),
        spool = spool_dir.display(),
        lock = lock_dir.display(),
        stanza = config.pgbackrest_stanza,
        pgdata = pgdata.display(),
    ))
}

fn resolve_pg_bin(config: &Config, name: &str) -> PathBuf {
    match &config.pg_bin_dir {
        Some(dir) => dir.join(name),
        None => PathBuf::from(name),
    }
}

fn pick_free_port() -> Result<u16, BrevityError> {
    let listener = StdTcpListener::bind("127.0.0.1:0")
        .map_err(|e| BrevityError::Internal(format!("pick free port: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| BrevityError::Internal(format!("read local addr: {e}")))?
        .port();
    Ok(port)
}

pub fn parse_pg_dsn(dsn: &str) -> Result<(String, u16, String, String), BrevityError> {
    let parsed = reqwest::Url::parse(dsn)
        .map_err(|e| BrevityError::Internal(format!("invalid pg dsn: {e}")))?;
    let host = parsed.host_str().unwrap_or("127.0.0.1").to_owned();
    let port = parsed.port().unwrap_or(5432);
    let user = if parsed.username().is_empty() {
        "brevity".to_owned()
    } else {
        parsed.username().to_owned()
    };
    let pass = parsed.password().unwrap_or("").to_owned();
    Ok((host, port, user, pass))
}

async fn flush_wal_archive(admin_pool: &sqlx::PgPool) {
    let before: i64 = sqlx::query_scalar("SELECT archived_count FROM pg_stat_archiver")
        .fetch_one(admin_pool)
        .await
        .unwrap_or(0);
    if sqlx::query("SELECT pg_switch_wal()")
        .execute(admin_pool)
        .await
        .is_err()
    {
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let current: i64 = sqlx::query_scalar("SELECT archived_count FROM pg_stat_archiver")
            .fetch_one(admin_pool)
            .await
            .unwrap_or(before);
        if current > before {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn run_pg_cmd(bin: &Path, password: &str, args: &[&str]) -> Result<(), BrevityError> {
    let out = AsyncCommand::new(bin)
        .env("PGPASSWORD", password)
        .args(args)
        .output()
        .await
        .map_err(|e| BrevityError::Internal(format!("spawn {} failed: {e}", bin.display())))?;
    if !out.status.success() {
        return Err(BrevityError::Internal(format!(
            "{} failed: {}",
            bin.display(),
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::crypto::MasterKey;
    use std::collections::HashMap;

    fn sample_config(s3_endpoint: &str) -> Config {
        Config {
            bind_addr: "127.0.0.1:8080".to_owned(),
            pgproxy_bind_addr: "127.0.0.1:5433".to_owned(),
            s3_gateway_bind_addr: "127.0.0.1:9001".to_owned(),
            fs_grpc_bind_addr: "127.0.0.1:50051".to_owned(),
            tls_cert_path: None,
            tls_key_path: None,
            database_url: "postgres://brevity:brevity@127.0.0.1:5432/brevity_control".to_owned(),
            pg_admin_url: "postgres://brevity:brevity@127.0.0.1:5432/postgres".to_owned(),
            s3_endpoint: s3_endpoint.to_owned(),
            s3_bucket: "blobs-bucket".to_owned(),
            s3_access_key: "blob-ak".to_owned(),
            s3_secret_key: "blob-sk".to_owned(),
            s3_region: "eu-central-003".to_owned(),
            fs_root: PathBuf::from("/tmp/fs"),
            git_root: PathBuf::from("/tmp/git"),
            git_bin: "git".to_owned(),
            git_max_push_bytes: 134_217_728,
            recovery_dir: PathBuf::from("/tmp/rec"),
            pgbackrest_stanza: "brevity".to_owned(),
            pgbackrest_bin: "pgbackrest".to_owned(),
            pg_bin_dir: None,
            root_key: "root".to_owned(),
            master_key: MasterKey::from_hex(
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            )
            .unwrap(),
            cors_origins: vec![],
        }
    }

    #[test]
    fn pgbackrest_conf_uses_443_for_https_and_supports_backup_overrides() {
        let cfg = sample_config("https://s3.eu-central-003.example.com");
        let empty = render_pgbackrest_conf(
            &cfg,
            Path::new("/tmp/pgdata"),
            Path::new("/tmp/log"),
            Path::new("/tmp/spool"),
            Path::new("/tmp/lock"),
            |_| None,
        )
        .unwrap();
        assert!(empty.contains("repo1-s3-endpoint=https://s3.eu-central-003.example.com\n"));
        assert!(empty.contains("repo1-s3-port=443\n"));
        assert!(empty.contains("repo1-s3-verify-tls=y\n"));
        assert!(empty.contains("repo1-s3-bucket=blobs-bucket\n"));
        assert!(empty.contains("repo1-path=/pgbackrest\n"));

        let overrides: HashMap<&str, &str> = HashMap::from([
            (
                "BREVITY_BACKUP_S3_ENDPOINT",
                "https://s3.us-west-004.example.com",
            ),
            ("BREVITY_BACKUP_S3_BUCKET", "backups-bucket"),
            ("BREVITY_BACKUP_S3_REGION", "us-west-004"),
            ("BREVITY_BACKUP_S3_ACCESS_KEY", "bak-ak"),
            ("BREVITY_BACKUP_S3_SECRET_KEY", "bak-sk"),
            ("BREVITY_BACKUP_S3_PATH", "brevity/pgbackrest"),
        ]);
        let overridden = render_pgbackrest_conf(
            &cfg,
            Path::new("/tmp/pgdata"),
            Path::new("/tmp/log"),
            Path::new("/tmp/spool"),
            Path::new("/tmp/lock"),
            |k| overrides.get(k).map(|v| (*v).to_owned()),
        )
        .unwrap();
        assert!(overridden.contains("repo1-path=/brevity/pgbackrest\n"));
        assert!(overridden.contains("repo1-s3-bucket=backups-bucket\n"));
        assert!(overridden.contains("repo1-s3-endpoint=https://s3.us-west-004.example.com\n"));
        assert!(overridden.contains("repo1-s3-port=443\n"));
        assert!(overridden.contains("repo1-s3-region=us-west-004\n"));
        assert!(overridden.contains("repo1-s3-key=bak-ak\n"));
        assert!(overridden.contains("repo1-s3-key-secret=bak-sk\n"));
    }

    #[test]
    fn pgbackrest_conf_preserves_http_custom_port() {
        let cfg = sample_config("http://minio:9000");
        let rendered = render_pgbackrest_conf(
            &cfg,
            Path::new("/tmp/pgdata"),
            Path::new("/tmp/log"),
            Path::new("/tmp/spool"),
            Path::new("/tmp/lock"),
            |_| None,
        )
        .unwrap();
        assert!(rendered.contains("repo1-s3-endpoint=http://minio\n"));
        assert!(rendered.contains("repo1-s3-port=9000\n"));
        assert!(rendered.contains("repo1-s3-verify-tls=n\n"));
    }
}
