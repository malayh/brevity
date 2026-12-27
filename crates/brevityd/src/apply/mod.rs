use std::collections::HashSet;
use std::str::FromStr;
use std::time::Instant;

use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::postgres::PgConnectOptions;
use sqlx::{Connection, Executor, PgConnection, Row};
use uuid::Uuid;

use brevity_core::auth::{has_capability, Capability};
use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, TenantUid};
use brevity_core::manifest::ResolvedManifest;

use crate::control::audit::{record_audit, AuditEntry};
use crate::control::auth::Principal;
use crate::control::crypto::random_hex;
use crate::control::tenants::{check_tenant_access, resolve_tenant, TenantAccess, TenantView};
use crate::control::{ApiError, AppState};

#[derive(Debug, Deserialize)]
pub struct TenantQuery {
    pub tenant: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ApplyResponse {
    pub app: String,
    pub schema_version: i64,
    pub applied_migrations: Vec<String>,
    pub skipped_migrations: Vec<String>,
    pub buckets: Vec<String>,
    pub dirs: Vec<String>,
    pub repos: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct AppSummaryView {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub slug: String,
    pub description: String,
    pub schema_version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct AppBucketView {
    pub name: String,
    pub public_read: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct AppDirView {
    pub rel_path: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct AppRepoView {
    pub name: String,
    pub default_branch: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct MigrationRecordView {
    pub id: String,
    pub ordinal: i32,
    pub checksum: String,
    pub applied_by: String,
    pub applied_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct AppDetailView {
    pub app: AppSummaryView,
    pub buckets: Vec<AppBucketView>,
    pub dirs: Vec<AppDirView>,
    pub repos: Vec<AppRepoView>,
    pub migrations: Vec<MigrationRecordView>,
}

pub async fn apply_manifest(
    State(state): State<AppState>,
    principal: Principal,
    Query(query): Query<TenantQuery>,
    Json(manifest): Json<ResolvedManifest>,
) -> Result<Json<ApplyResponse>, ApiError> {
    let start = Instant::now();
    manifest.validate()?;

    let tenant = resolve_app_tenant(&state, &principal, query.tenant.as_deref(), true).await?;
    let app_slug = &manifest.app.name;
    check_app_permission(&principal, app_slug, true)?;

    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let db_name = tenant_uid.pg_db_name();

    let mut admin_opts = PgConnectOptions::from_str(&state.config.pg_admin_url)
        .map_err(|e| BrevityError::Internal(format!("invalid pg admin url: {e}")))?;
    admin_opts = admin_opts.database(&db_name);
    let mut admin_conn = PgConnection::connect_with(&admin_opts)
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to connect to {db_name}: {e}")))?;

    sqlx::query("SELECT pg_advisory_lock(hashtext('brevity_apply:' || $1))")
        .bind(app_slug.as_str())
        .execute(&mut admin_conn)
        .await
        .map_err(|e| BrevityError::Internal(format!("advisory lock failed: {e}")))?;

    let apply_result = run_apply_locked(
        &state,
        &mut admin_conn,
        &tenant,
        &tenant_uid,
        &principal,
        &manifest,
    )
    .await;

    let _ = sqlx::query("SELECT pg_advisory_unlock(hashtext('brevity_apply:' || $1))")
        .bind(app_slug.as_str())
        .execute(&mut admin_conn)
        .await;

    let resp = apply_result?;

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: Some(app_slug.as_str()),
            surface: "control",
            action: "app_apply",
            resource: app_slug.as_str(),
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({
                "schema_version": resp.schema_version,
                "applied_migrations": resp.applied_migrations,
                "skipped_migrations": resp.skipped_migrations,
                "warnings": resp.warnings,
            }),
        },
    )
    .await?;

    Ok(Json(resp))
}

pub async fn list_apps(
    State(state): State<AppState>,
    principal: Principal,
    Query(query): Query<TenantQuery>,
) -> Result<Json<Vec<AppSummaryView>>, ApiError> {
    let tenant = resolve_app_tenant(&state, &principal, query.tenant.as_deref(), false).await?;
    let rows = sqlx::query(
        "SELECT id, tenant_id, slug, description, schema_version, created_at, updated_at \
         FROM apps WHERE tenant_id = $1 ORDER BY slug ASC",
    )
    .bind(tenant.id)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("list apps failed: {e}")))?;

    let mut apps = Vec::new();
    for row in rows {
        let slug_str: String = row.get("slug");
        if let Principal::Token(ref tok) = principal {
            let parsed = AppSlug::parse(&slug_str)?;
            if !tok.app_scopes.allows(&parsed) {
                continue;
            }
        }
        apps.push(AppSummaryView {
            id: row.get("id"),
            tenant_id: row.get("tenant_id"),
            slug: slug_str,
            description: row.get("description"),
            schema_version: row.get("schema_version"),
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
        });
    }

    Ok(Json(apps))
}

pub async fn get_app(
    State(state): State<AppState>,
    principal: Principal,
    Path(app_param): Path<String>,
    Query(query): Query<TenantQuery>,
) -> Result<Json<AppDetailView>, ApiError> {
    let app_slug = AppSlug::parse(&app_param)?;
    let tenant = resolve_app_tenant(&state, &principal, query.tenant.as_deref(), false).await?;
    check_app_permission(&principal, &app_slug, false)?;

    let app = fetch_app_summary(&state, tenant.id, &app_slug).await?;
    let bucket_rows = sqlx::query(
        "SELECT name, public_read, created_at FROM app_buckets WHERE app_id = $1 ORDER BY name ASC",
    )
    .bind(app.id)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("list app buckets failed: {e}")))?;
    let buckets = bucket_rows
        .into_iter()
        .map(|r| AppBucketView {
            name: r.get("name"),
            public_read: r.get("public_read"),
            created_at: r.get("created_at"),
        })
        .collect();

    let dir_rows = sqlx::query(
        "SELECT rel_path, created_at FROM app_dirs WHERE app_id = $1 ORDER BY rel_path ASC",
    )
    .bind(app.id)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("list app dirs failed: {e}")))?;
    let dirs = dir_rows
        .into_iter()
        .map(|r| AppDirView {
            rel_path: r.get("rel_path"),
            created_at: r.get("created_at"),
        })
        .collect();

    let repo_rows = sqlx::query(
        "SELECT name, default_branch, created_at FROM app_repos WHERE app_id = $1 ORDER BY name ASC",
    )
    .bind(app.id)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("list app repos failed: {e}")))?;
    let repos = repo_rows
        .into_iter()
        .map(|r| AppRepoView {
            name: r.get("name"),
            default_branch: r.get("default_branch"),
            created_at: r.get("created_at"),
        })
        .collect();

    let migrations = fetch_app_migrations(&state, &tenant, &app_slug).await?;

    Ok(Json(AppDetailView {
        app,
        buckets,
        dirs,
        repos,
        migrations,
    }))
}

pub async fn list_app_migrations(
    State(state): State<AppState>,
    principal: Principal,
    Path(app_param): Path<String>,
    Query(query): Query<TenantQuery>,
) -> Result<Json<Vec<MigrationRecordView>>, ApiError> {
    let app_slug = AppSlug::parse(&app_param)?;
    let tenant = resolve_app_tenant(&state, &principal, query.tenant.as_deref(), false).await?;
    check_app_permission(&principal, &app_slug, false)?;
    let _ = fetch_app_summary(&state, tenant.id, &app_slug).await?;

    let migrations = fetch_app_migrations(&state, &tenant, &app_slug).await?;
    Ok(Json(migrations))
}

async fn run_apply_locked(
    state: &AppState,
    admin_conn: &mut PgConnection,
    tenant: &TenantView,
    tenant_uid: &TenantUid,
    principal: &Principal,
    manifest: &ResolvedManifest,
) -> Result<ApplyResponse, BrevityError> {
    let app_slug = &manifest.app.name;
    let mig_pw =
        bootstrap_app_schema_and_roles(state, admin_conn, tenant.id, tenant_uid, app_slug).await?;

    let mig_role = tenant_uid.app_login_role(app_slug, "mig");
    let db_name = tenant_uid.pg_db_name();
    let mut mig_opts = PgConnectOptions::from_str(&state.config.pg_admin_url)
        .map_err(|e| BrevityError::Internal(format!("invalid pg admin url: {e}")))?;
    mig_opts = mig_opts
        .database(&db_name)
        .username(&mig_role)
        .password(&mig_pw);
    let mut mig_conn = PgConnection::connect_with(&mig_opts)
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to connect as {mig_role}: {e}")))?;

    let set_path = format!(r#"SET search_path TO "{}", public"#, app_slug.as_str());
    mig_conn
        .execute(set_path.as_str())
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to set search_path: {e}")))?;

    let create_mig_table = format!(
        r#"CREATE TABLE IF NOT EXISTS "{}"._brevity_migrations (
            id TEXT PRIMARY KEY,
            ordinal INT NOT NULL,
            checksum TEXT NOT NULL,
            applied_by TEXT NOT NULL,
            applied_at TIMESTAMPTZ NOT NULL DEFAULT now()
        )"#,
        app_slug.as_str()
    );
    mig_conn
        .execute(create_mig_table.as_str())
        .await
        .map_err(|e| {
            BrevityError::Internal(format!("failed to ensure _brevity_migrations: {e}"))
        })?;

    let select_applied = format!(
        r#"SELECT id, ordinal, checksum FROM "{}"._brevity_migrations ORDER BY ordinal ASC"#,
        app_slug.as_str()
    );
    let applied_rows = sqlx::query(&select_applied)
        .fetch_all(&mut mig_conn)
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to load applied migrations: {e}")))?;

    if manifest.migrations.len() < applied_rows.len() {
        let missing_id: String = applied_rows[manifest.migrations.len()].get("id");
        return Err(BrevityError::MigrationDrift(format!(
            "applied migration '{}' is missing from manifest; append new migrations instead of removing applied history",
            missing_id
        )));
    }

    let mut skipped_migrations = Vec::with_capacity(applied_rows.len());
    for (idx, row) in applied_rows.iter().enumerate() {
        let applied_id: String = row.get("id");
        let applied_checksum: String = row.get("checksum");
        let manifest_mig = &manifest.migrations[idx];
        let manifest_checksum = manifest_mig.checksum();
        if manifest_mig.id != applied_id {
            return Err(BrevityError::MigrationDrift(format!(
                "migration order mismatch at ordinal {}: expected '{}', found '{}'; append new migrations instead of editing applied history",
                idx, applied_id, manifest_mig.id
            )));
        }
        if manifest_checksum != applied_checksum {
            return Err(BrevityError::MigrationDrift(format!(
                "migration '{}' checksum diverged from applied history; append a new migration instead of editing applied history",
                applied_id
            )));
        }
        skipped_migrations.push(applied_id);
    }

    let applied_by = format_applied_by(principal);
    let insert_mig_sql = format!(
        r#"INSERT INTO "{}"._brevity_migrations (id, ordinal, checksum, applied_by) VALUES ($1, $2, $3, $4)"#,
        app_slug.as_str()
    );

    let mut applied_migrations = Vec::new();
    for (idx, mig) in manifest
        .migrations
        .iter()
        .enumerate()
        .skip(applied_rows.len())
    {
        let checksum = mig.checksum();
        if mig.transactional {
            mig_conn
                .execute("BEGIN")
                .await
                .map_err(|e| BrevityError::Internal(format!("BEGIN failed: {e}")))?;
            if let Err(err) = mig_conn.execute(mig.up.as_str()).await {
                let _ = mig_conn.execute("ROLLBACK").await;
                return Err(format_migration_sql_error(&mig.id, err));
            }
            if let Err(err) = sqlx::query(&insert_mig_sql)
                .bind(&mig.id)
                .bind(idx as i32)
                .bind(&checksum)
                .bind(&applied_by)
                .execute(&mut mig_conn)
                .await
            {
                let _ = mig_conn.execute("ROLLBACK").await;
                return Err(BrevityError::Internal(format!(
                    "failed to record migration '{}': {err}",
                    mig.id
                )));
            }
            mig_conn
                .execute("COMMIT")
                .await
                .map_err(|e| BrevityError::Internal(format!("COMMIT failed: {e}")))?;
        } else {
            if let Err(err) = mig_conn.execute(mig.up.as_str()).await {
                return Err(format_migration_sql_error(&mig.id, err));
            }
            sqlx::query(&insert_mig_sql)
                .bind(&mig.id)
                .bind(idx as i32)
                .bind(&checksum)
                .bind(&applied_by)
                .execute(&mut mig_conn)
                .await
                .map_err(|e| {
                    BrevityError::Internal(format!("failed to record migration '{}': {e}", mig.id))
                })?;
        }
        applied_migrations.push(mig.id.clone());
    }

    let version_delta = applied_migrations.len() as i64;
    let app_row = sqlx::query(
        "INSERT INTO apps (id, tenant_id, slug, description, schema_version) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (tenant_id, slug) DO UPDATE \
         SET description = EXCLUDED.description, \
             schema_version = apps.schema_version + $5, \
             updated_at = now() \
         RETURNING id, schema_version",
    )
    .bind(Uuid::new_v4())
    .bind(tenant.id)
    .bind(app_slug.as_str())
    .bind(&manifest.app.description)
    .bind(version_delta)
    .fetch_one(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("failed to upsert app record: {e}")))?;

    let app_id: Uuid = app_row.get("id");
    let schema_version: i64 = app_row.get("schema_version");

    for bucket in &manifest.buckets {
        sqlx::query(
            "INSERT INTO app_buckets (id, app_id, name, public_read) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (app_id, name) DO UPDATE SET public_read = EXCLUDED.public_read",
        )
        .bind(Uuid::new_v4())
        .bind(app_id)
        .bind(bucket.name.as_str())
        .bind(bucket.public_read)
        .execute(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to upsert app bucket: {e}")))?;
    }

    for dir in &manifest.dirs {
        sqlx::query(
            "INSERT INTO app_dirs (id, app_id, rel_path) \
             VALUES ($1, $2, $3) \
             ON CONFLICT (app_id, rel_path) DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(app_id)
        .bind(&dir.path)
        .execute(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to upsert app dir: {e}")))?;
    }

    for repo in &manifest.repos {
        sqlx::query(
            "INSERT INTO app_repos (id, app_id, name, default_branch) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (app_id, name) DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(app_id)
        .bind(repo.name.as_str())
        .bind(&repo.default_branch)
        .execute(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to upsert app repo: {e}")))?;
    }

    let declared_buckets: HashSet<&str> =
        manifest.buckets.iter().map(|b| b.name.as_str()).collect();
    let declared_dirs: HashSet<&str> = manifest.dirs.iter().map(|d| d.path.as_str()).collect();
    let declared_repos: HashSet<&str> = manifest.repos.iter().map(|r| r.name.as_str()).collect();

    let all_buckets: Vec<String> =
        sqlx::query_scalar("SELECT name FROM app_buckets WHERE app_id = $1 ORDER BY name ASC")
            .bind(app_id)
            .fetch_all(&state.control_pool)
            .await
            .map_err(|e| BrevityError::Internal(format!("failed to fetch app buckets: {e}")))?;
    let all_dirs: Vec<String> =
        sqlx::query_scalar("SELECT rel_path FROM app_dirs WHERE app_id = $1 ORDER BY rel_path ASC")
            .bind(app_id)
            .fetch_all(&state.control_pool)
            .await
            .map_err(|e| BrevityError::Internal(format!("failed to fetch app dirs: {e}")))?;
    let all_repos: Vec<String> =
        sqlx::query_scalar("SELECT name FROM app_repos WHERE app_id = $1 ORDER BY name ASC")
            .bind(app_id)
            .fetch_all(&state.control_pool)
            .await
            .map_err(|e| BrevityError::Internal(format!("failed to fetch app repos: {e}")))?;

    let mut warnings = Vec::new();
    for b in &all_buckets {
        if !declared_buckets.contains(b.as_str()) {
            warnings.push(format!("orphaned_bucket: {b}"));
        }
    }
    for d in &all_dirs {
        if !declared_dirs.contains(d.as_str()) {
            warnings.push(format!("orphaned_dir: {d}"));
        }
    }
    for r in &all_repos {
        if !declared_repos.contains(r.as_str()) {
            warnings.push(format!("orphaned_repo: {r}"));
        }
    }

    state
        .provisioner
        .provision_buckets(tenant_uid, app_slug, &manifest.buckets)
        .await?;
    state
        .provisioner
        .provision_dirs(tenant_uid, app_slug, &manifest.dirs)
        .await?;
    state
        .provisioner
        .provision_repos(tenant_uid, app_slug, &manifest.repos)
        .await?;

    Ok(ApplyResponse {
        app: app_slug.as_str().to_owned(),
        schema_version,
        applied_migrations,
        skipped_migrations,
        buckets: all_buckets,
        dirs: all_dirs,
        repos: all_repos,
        warnings,
    })
}

async fn bootstrap_app_schema_and_roles(
    state: &AppState,
    admin_conn: &mut PgConnection,
    tenant_id: Uuid,
    uid: &TenantUid,
    app: &AppSlug,
) -> Result<String, BrevityError> {
    let db_name = uid.pg_db_name();
    let app_name = app.as_str();
    let b_ro = uid.app_group_role(app, "ro");
    let b_rw = uid.app_group_role(app, "rw");
    let b_mig = uid.app_group_role(app, "mig");
    let u_ro = uid.app_login_role(app, "ro");
    let u_rw = uid.app_login_role(app, "rw");
    let u_mig = uid.app_login_role(app, "mig");
    let all_ro = uid.all_ro_group_role();
    let all_rw = uid.all_rw_group_role();

    for group_role in [&b_ro, &b_rw, &b_mig] {
        let stmt = format!(
            r#"DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{group_role}') THEN CREATE ROLE "{group_role}" NOLOGIN; END IF; END $$;"#
        );
        admin_conn
            .execute(stmt.as_str())
            .await
            .map_err(|e| BrevityError::Internal(format!("group role setup failed: {e}")))?;
    }

    let _ = ensure_login_role(state, admin_conn, tenant_id, &u_ro, &b_ro).await?;
    let _ = ensure_login_role(state, admin_conn, tenant_id, &u_rw, &b_rw).await?;
    let mig_pw = ensure_login_role(state, admin_conn, tenant_id, &u_mig, &b_mig).await?;

    let stmts = [
        format!(r#"CREATE SCHEMA IF NOT EXISTS "{app_name}""#),
        format!(r#"GRANT "{b_ro}" TO "{all_ro}""#),
        format!(r#"GRANT "{b_rw}" TO "{all_rw}""#),
        format!(r#"GRANT "{b_ro}" TO "{b_rw}""#),
        format!(r#"GRANT CONNECT ON DATABASE "{db_name}" TO "{b_ro}", "{b_rw}", "{b_mig}""#),
        format!(r#"GRANT USAGE ON SCHEMA public TO "{b_ro}", "{b_rw}", "{b_mig}""#),
        format!(r#"ALTER SCHEMA "{app_name}" OWNER TO "{b_mig}""#),
        format!(r#"GRANT USAGE ON SCHEMA "{app_name}" TO "{b_ro}", "{b_rw}""#),
        format!(
            r#"ALTER DEFAULT PRIVILEGES FOR ROLE "{u_mig}" IN SCHEMA "{app_name}" GRANT SELECT ON TABLES TO "{b_ro}""#
        ),
        format!(
            r#"ALTER DEFAULT PRIVILEGES FOR ROLE "{u_mig}" IN SCHEMA "{app_name}" GRANT SELECT, INSERT, UPDATE, DELETE, TRUNCATE ON TABLES TO "{b_rw}""#
        ),
        format!(
            r#"ALTER DEFAULT PRIVILEGES FOR ROLE "{u_mig}" IN SCHEMA "{app_name}" GRANT USAGE, SELECT ON SEQUENCES TO "{b_ro}""#
        ),
        format!(
            r#"ALTER DEFAULT PRIVILEGES FOR ROLE "{u_mig}" IN SCHEMA "{app_name}" GRANT ALL ON SEQUENCES TO "{b_rw}""#
        ),
        format!(
            r#"ALTER DEFAULT PRIVILEGES FOR ROLE "{u_mig}" IN SCHEMA "{app_name}" GRANT EXECUTE ON FUNCTIONS TO "{b_ro}", "{b_rw}""#
        ),
    ];

    for stmt in stmts {
        admin_conn
            .execute(stmt.as_str())
            .await
            .map_err(|e| BrevityError::Internal(format!("app schema/role setup failed: {e}")))?;
    }

    Ok(mig_pw)
}

async fn ensure_login_role(
    state: &AppState,
    admin_conn: &mut PgConnection,
    tenant_id: Uuid,
    login_role: &str,
    group_role: &str,
) -> Result<String, BrevityError> {
    let existing = sqlx::query(
        "SELECT password_ciphertext, nonce FROM pg_role_credentials WHERE tenant_id = $1 AND role_name = $2",
    )
    .bind(tenant_id)
    .bind(login_role)
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("role credential lookup failed: {e}")))?;

    let password = match existing {
        Some(row) => {
            let ct: Vec<u8> = row.get("password_ciphertext");
            let nonce: Vec<u8> = row.get("nonce");
            let plain = state.config.master_key.decrypt(&ct, &nonce)?;
            String::from_utf8(plain)
                .map_err(|_| BrevityError::Internal("corrupt role password".to_owned()))?
        }
        None => {
            let pw = random_hex(32);
            let (ct, nonce) = state.config.master_key.encrypt(pw.as_bytes())?;
            sqlx::query(
                "INSERT INTO pg_role_credentials (tenant_id, role_name, password_ciphertext, nonce) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(tenant_id)
            .bind(login_role)
            .bind(ct)
            .bind(nonce)
            .execute(&state.control_pool)
            .await
            .map_err(|e| BrevityError::Internal(format!("role credential store failed: {e}")))?;
            pw
        }
    };

    let create_or_alter = format!(
        r#"DO $$ BEGIN
            IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{login_role}') THEN
                CREATE ROLE "{login_role}" LOGIN PASSWORD '{password}' IN ROLE "{group_role}";
            ELSE
                ALTER ROLE "{login_role}" WITH LOGIN PASSWORD '{password}';
                GRANT "{group_role}" TO "{login_role}";
            END IF;
        END $$;"#
    );
    admin_conn
        .execute(create_or_alter.as_str())
        .await
        .map_err(|e| BrevityError::Internal(format!("login role setup failed: {e}")))?;

    Ok(password)
}

async fn resolve_app_tenant(
    state: &AppState,
    principal: &Principal,
    tenant_query: Option<&str>,
    is_write: bool,
) -> Result<TenantView, BrevityError> {
    match principal {
        Principal::Token(tok) => {
            let tenant = resolve_tenant(&state.control_pool, &tok.tenant_id.to_string()).await?;
            if let Some(requested) = tenant_query {
                let requested_tenant = resolve_tenant(&state.control_pool, requested).await?;
                if requested_tenant.id != tenant.id {
                    return Err(BrevityError::Forbidden(
                        "token does not belong to target tenant".to_owned(),
                    ));
                }
            }
            Ok(tenant)
        }
        Principal::RootAdmin { .. } | Principal::User { .. } => {
            let ident = tenant_query.ok_or_else(|| {
                BrevityError::Validation(
                    "tenant query parameter is required when not using a runtime token".to_owned(),
                )
            })?;
            let tenant = resolve_tenant(&state.control_pool, ident).await?;
            let access = if is_write {
                TenantAccess::MemberWrite
            } else {
                TenantAccess::Read
            };
            check_tenant_access(&state.control_pool, principal, &tenant, access).await?;
            Ok(tenant)
        }
    }
}

fn check_app_permission(
    principal: &Principal,
    app_slug: &AppSlug,
    require_migrate: bool,
) -> Result<(), BrevityError> {
    if let Principal::Token(tok) = principal {
        if !tok.app_scopes.allows(app_slug) {
            return Err(BrevityError::Forbidden(format!(
                "token is not scoped for app '{}'",
                app_slug
            )));
        }
        if require_migrate && !has_capability(&tok.capabilities, Capability::DbMigrate) {
            return Err(BrevityError::Forbidden(
                "db:migrate capability required".to_owned(),
            ));
        }
    }
    Ok(())
}

async fn fetch_app_summary(
    state: &AppState,
    tenant_id: Uuid,
    app_slug: &AppSlug,
) -> Result<AppSummaryView, BrevityError> {
    let row = sqlx::query(
        "SELECT id, tenant_id, slug, description, schema_version, created_at, updated_at \
         FROM apps WHERE tenant_id = $1 AND slug = $2",
    )
    .bind(tenant_id)
    .bind(app_slug.as_str())
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("app lookup failed: {e}")))?
    .ok_or_else(|| BrevityError::NotFound(format!("app '{}' not found", app_slug)))?;

    Ok(AppSummaryView {
        id: row.get("id"),
        tenant_id: row.get("tenant_id"),
        slug: row.get("slug"),
        description: row.get("description"),
        schema_version: row.get("schema_version"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    })
}

async fn fetch_app_migrations(
    state: &AppState,
    tenant: &TenantView,
    app_slug: &AppSlug,
) -> Result<Vec<MigrationRecordView>, BrevityError> {
    let mut opts = PgConnectOptions::from_str(&state.config.pg_admin_url)
        .map_err(|e| BrevityError::Internal(format!("invalid pg admin url: {e}")))?;
    opts = opts.database(&tenant.pg_db_name);
    let mut conn = PgConnection::connect_with(&opts)
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to connect to tenant db: {e}")))?;

    let sql = format!(
        r#"SELECT id, ordinal, checksum, applied_by, applied_at FROM "{}"._brevity_migrations ORDER BY ordinal ASC"#,
        app_slug.as_str()
    );
    let rows = sqlx::query(&sql)
        .fetch_all(&mut conn)
        .await
        .map_err(|e| BrevityError::Internal(format!("failed to load migrations: {e}")))?;

    Ok(rows
        .into_iter()
        .map(|r| MigrationRecordView {
            id: r.get("id"),
            ordinal: r.get("ordinal"),
            checksum: r.get("checksum"),
            applied_by: r.get("applied_by"),
            applied_at: r.get("applied_at"),
        })
        .collect())
}

fn format_applied_by(principal: &Principal) -> String {
    match principal {
        Principal::Token(tok) => format!("agent:{}", tok.agent_id),
        Principal::User { email, .. } => format!("user:{email}"),
        Principal::RootAdmin { .. } => "root".to_owned(),
    }
}

fn format_migration_sql_error(migration_id: &str, err: sqlx::Error) -> BrevityError {
    if let sqlx::Error::Database(db_err) = err {
        let code = db_err.code().unwrap_or_default();
        return BrevityError::Unprocessable(format!(
            "migration '{}' failed (SQLSTATE {}): {}",
            migration_id,
            code,
            db_err.message()
        ));
    }
    BrevityError::Unprocessable(format!("migration '{}' failed: {err}", migration_id))
}
