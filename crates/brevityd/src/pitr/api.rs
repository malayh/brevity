use std::str::FromStr;
use std::time::Instant;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::postgres::PgConnectOptions;
use sqlx::{Connection, Executor, PgConnection, Row};
use uuid::Uuid;

use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, TenantUid};

use crate::control::audit::{record_audit, AuditEntry};
use crate::control::auth::Principal;
use crate::control::tenants::{check_tenant_access, resolve_tenant, TenantAccess};
use crate::control::{ApiError, AppState};
use crate::pitr::runner::{spawn_pitr_job, PitrJobSpec};

#[derive(Debug, Deserialize)]
pub struct StartRecoveryRequest {
    pub target_time: DateTime<Utc>,
    pub app: Option<AppSlug>,
}

#[derive(Debug, Serialize)]
pub struct RecoveryJobView {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub app_slug: Option<String>,
    pub target_time: DateTime<Utc>,
    pub staging_name: String,
    pub status: String,
    pub error: Option<String>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

pub async fn start_recovery(
    State(state): State<AppState>,
    principal: Principal,
    Path(tenant_ident): Path<String>,
    Json(req): Json<StartRecoveryRequest>,
) -> Result<(StatusCode, Json<RecoveryJobView>), ApiError> {
    let start = Instant::now();
    let tenant = resolve_tenant(&state.control_pool, &tenant_ident).await?;
    check_tenant_access(
        &state.control_pool,
        &principal,
        &tenant,
        TenantAccess::OwnerWrite,
    )
    .await?;

    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    if let Some(ref app) = req.app {
        let exists: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM apps WHERE tenant_id = $1 AND slug = $2")
                .bind(tenant.id)
                .bind(app.as_str())
                .fetch_optional(&state.control_pool)
                .await
                .map_err(|e| BrevityError::Internal(format!("app lookup failed: {e}")))?;
        if exists.is_none() {
            return Err(BrevityError::NotFound(format!("app '{}' not found", app)).into());
        }
    }

    let job_id = Uuid::new_v4();
    let short_id = &job_id.simple().to_string()[..8];
    let staging_name = match &req.app {
        Some(app) => format!("{}__pitr_{short_id}", app.as_str()),
        None => format!("{}__pitr_{short_id}", tenant_uid.pg_db_name()),
    };

    let row = sqlx::query(
        "INSERT INTO recovery_jobs (id, tenant_id, app_slug, target_time, staging_name, status, created_by) \
         VALUES ($1, $2, $3, $4, $5, 'pending', $6) \
         RETURNING id, tenant_id, app_slug, target_time, staging_name, status, error, created_by, created_at, completed_at",
    )
    .bind(job_id)
    .bind(tenant.id)
    .bind(req.app.as_ref().map(|a| a.as_str()))
    .bind(req.target_time)
    .bind(&staging_name)
    .bind(principal.user_id())
    .fetch_one(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("insert recovery job failed: {e}")))?;

    let view = row_to_job_view(&row);

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: req.app.as_ref().map(AppSlug::as_str),
            surface: "pitr",
            action: "recovery_start",
            resource: &staging_name,
            status_code: 202,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({ "job_id": job_id, "target_time": req.target_time }),
        },
    )
    .await?;

    spawn_pitr_job(
        state,
        PitrJobSpec {
            job_id,
            tenant_id: tenant.id,
            tenant_uid,
            app_slug: req.app,
            target_time: req.target_time,
            staging_name,
        },
    );

    Ok((StatusCode::ACCEPTED, Json(view)))
}

pub async fn get_recovery(
    State(state): State<AppState>,
    principal: Principal,
    Path((tenant_ident, job_id)): Path<(String, Uuid)>,
) -> Result<Json<RecoveryJobView>, ApiError> {
    let tenant = resolve_tenant(&state.control_pool, &tenant_ident).await?;
    check_tenant_access(&state.control_pool, &principal, &tenant, TenantAccess::Read).await?;

    let row = fetch_job_row(&state, tenant.id, job_id).await?;
    Ok(Json(row_to_job_view(&row)))
}

pub async fn promote_recovery(
    State(state): State<AppState>,
    principal: Principal,
    Path((tenant_ident, job_id)): Path<(String, Uuid)>,
) -> Result<Json<RecoveryJobView>, ApiError> {
    let start = Instant::now();
    let tenant = resolve_tenant(&state.control_pool, &tenant_ident).await?;
    check_tenant_access(
        &state.control_pool,
        &principal,
        &tenant,
        TenantAccess::OwnerWrite,
    )
    .await?;

    let job = row_to_job_view(&fetch_job_row(&state, tenant.id, job_id).await?);
    if job.status != "ready" {
        return Err(BrevityError::Conflict(format!(
            "recovery job '{}' is in status '{}'; must be 'ready' to promote",
            job.id, job.status
        ))
        .into());
    }

    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let short_id = &job.id.simple().to_string()[..8];
    let db_name = tenant_uid.pg_db_name();

    if let Some(ref app_str) = job.app_slug {
        let app = AppSlug::parse(app_str)?;
        let mut opts = PgConnectOptions::from_str(&state.config.pg_admin_url)
            .map_err(|e| BrevityError::Internal(format!("invalid pg admin url: {e}")))?;
        opts = opts.database(&db_name);
        let mut conn = PgConnection::connect_with(&opts)
            .await
            .map_err(|e| BrevityError::Internal(format!("connect tenant db failed: {e}")))?;

        sqlx::query("SELECT pg_advisory_lock(hashtext('brevity_apply:' || $1))")
            .bind(app.as_str())
            .execute(&mut conn)
            .await
            .map_err(|e| BrevityError::Internal(format!("advisory lock failed: {e}")))?;

        let swap_res = async {
            let blocking_fks: Vec<String> = sqlx::query_scalar(
                "SELECT n_src.nspname || '.' || c_src.relname || '.' || con.conname \
                 FROM pg_constraint con \
                 JOIN pg_class c_src ON c_src.oid = con.conrelid \
                 JOIN pg_namespace n_src ON n_src.oid = c_src.relnamespace \
                 JOIN pg_class c_tgt ON c_tgt.oid = con.confrelid \
                 JOIN pg_namespace n_tgt ON n_tgt.oid = c_tgt.relnamespace \
                 WHERE con.contype = 'f' AND n_tgt.nspname = $1 AND n_src.nspname <> $1",
            )
            .bind(app.as_str())
            .fetch_all(&mut conn)
            .await
            .map_err(|e| BrevityError::Internal(format!("cross-schema FK check failed: {e}")))?;

            if !blocking_fks.is_empty() {
                return Err(BrevityError::Conflict(format!(
                    "inbound cross-schema foreign keys block app-scoped promote: {}; use tenant-scoped PITR or drop constraints first",
                    blocking_fks.join(", ")
                )));
            }

            state.role_pools.evict_tenant(&tenant.uid).await;

            let _ = sqlx::query(
                "SELECT pg_terminate_backend(pid) \
                 FROM pg_stat_activity \
                 WHERE datname = $1 AND pid <> pg_backend_pid()",
            )
            .bind(&db_name)
            .execute(&mut conn)
            .await;

            let pre_name = format!("{}__pre_pitr_{short_id}", app.as_str());
            let b_ro = tenant_uid.app_group_role(&app, "ro");
            let b_rw = tenant_uid.app_group_role(&app, "rw");
            let b_mig = tenant_uid.app_group_role(&app, "mig");
            let u_mig = tenant_uid.app_login_role(&app, "mig");

            conn.execute("BEGIN")
                .await
                .map_err(|e| BrevityError::Internal(format!("BEGIN swap failed: {e}")))?;

            let swap_stmts = [
                format!(r#"ALTER SCHEMA "{}" RENAME TO "{pre_name}""#, app.as_str()),
                format!(
                    r#"ALTER SCHEMA "{}" RENAME TO "{}""#,
                    job.staging_name,
                    app.as_str()
                ),
                format!(r#"ALTER SCHEMA "{}" OWNER TO "{b_mig}""#, app.as_str()),
                format!(
                    r#"DO $$ DECLARE r RECORD; BEGIN
                        FOR r IN SELECT tablename FROM pg_tables WHERE schemaname = '{a}' LOOP
                            EXECUTE format('ALTER TABLE %I.%I OWNER TO %I', '{a}', r.tablename, '{u_mig}');
                        END LOOP;
                        FOR r IN SELECT sequencename FROM pg_sequences WHERE schemaname = '{a}' LOOP
                            EXECUTE format('ALTER SEQUENCE %I.%I OWNER TO %I', '{a}', r.sequencename, '{u_mig}');
                        END LOOP;
                    END $$;"#,
                    a = app.as_str()
                ),
                format!(
                    r#"GRANT USAGE ON SCHEMA "{}" TO "{b_ro}", "{b_rw}""#,
                    app.as_str()
                ),
                format!(
                    r#"GRANT SELECT ON ALL TABLES IN SCHEMA "{}" TO "{b_ro}""#,
                    app.as_str()
                ),
                format!(
                    r#"GRANT SELECT, INSERT, UPDATE, DELETE, TRUNCATE ON ALL TABLES IN SCHEMA "{}" TO "{b_rw}""#,
                    app.as_str()
                ),
                format!(
                    r#"GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA "{}" TO "{b_ro}""#,
                    app.as_str()
                ),
                format!(
                    r#"GRANT ALL ON ALL SEQUENCES IN SCHEMA "{}" TO "{b_rw}""#,
                    app.as_str()
                ),
                format!(
                    r#"GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA "{}" TO "{b_ro}", "{b_rw}""#,
                    app.as_str()
                ),
                format!(
                    r#"ALTER DEFAULT PRIVILEGES FOR ROLE "{u_mig}" IN SCHEMA "{}" GRANT SELECT ON TABLES TO "{b_ro}""#,
                    app.as_str()
                ),
                format!(
                    r#"ALTER DEFAULT PRIVILEGES FOR ROLE "{u_mig}" IN SCHEMA "{}" GRANT SELECT, INSERT, UPDATE, DELETE, TRUNCATE ON TABLES TO "{b_rw}""#,
                    app.as_str()
                ),
                format!(
                    r#"ALTER DEFAULT PRIVILEGES FOR ROLE "{u_mig}" IN SCHEMA "{}" GRANT USAGE, SELECT ON SEQUENCES TO "{b_ro}""#,
                    app.as_str()
                ),
                format!(
                    r#"ALTER DEFAULT PRIVILEGES FOR ROLE "{u_mig}" IN SCHEMA "{}" GRANT ALL ON SEQUENCES TO "{b_rw}""#,
                    app.as_str()
                ),
                format!(
                    r#"ALTER DEFAULT PRIVILEGES FOR ROLE "{u_mig}" IN SCHEMA "{}" GRANT EXECUTE ON FUNCTIONS TO "{b_ro}", "{b_rw}""#,
                    app.as_str()
                ),
            ];

            for stmt in swap_stmts {
                if let Err(err) = conn.execute(stmt.as_str()).await {
                    let _ = conn.execute("ROLLBACK").await;
                    return Err(BrevityError::Internal(format!("promote swap failed: {err}")));
                }
            }

            conn.execute("COMMIT")
                .await
                .map_err(|e| BrevityError::Internal(format!("COMMIT swap failed: {e}")))?;

            sqlx::query(
                "UPDATE apps SET schema_version = schema_version + 1, updated_at = now() \
                 WHERE tenant_id = $1 AND slug = $2",
            )
            .bind(tenant.id)
            .bind(app.as_str())
            .execute(&state.control_pool)
            .await
            .map_err(|e| BrevityError::Internal(format!("bump schema version failed: {e}")))?;

            Ok::<(), BrevityError>(())
        }
        .await;

        let _ = sqlx::query("SELECT pg_advisory_unlock(hashtext('brevity_apply:' || $1))")
            .bind(app.as_str())
            .execute(&mut conn)
            .await;

        swap_res?;
    } else {
        state.role_pools.evict_tenant(&tenant.uid).await;
        let pre_db = format!("{db_name}__pre_pitr_{short_id}");

        let _ = sqlx::query(
            "SELECT pg_terminate_backend(pid) \
             FROM pg_stat_activity \
             WHERE datname IN ($1, $2) AND pid <> pg_backend_pid()",
        )
        .bind(&db_name)
        .bind(&job.staging_name)
        .execute(&state.admin_pool)
        .await;

        let rename_old = format!(r#"ALTER DATABASE "{db_name}" RENAME TO "{pre_db}""#);
        state
            .admin_pool
            .execute(rename_old.as_str())
            .await
            .map_err(|e| BrevityError::Internal(format!("rename live tenant db failed: {e}")))?;

        let rename_new = format!(
            r#"ALTER DATABASE "{}" RENAME TO "{db_name}""#,
            job.staging_name
        );
        if let Err(err) = state.admin_pool.execute(rename_new.as_str()).await {
            let revert = format!(r#"ALTER DATABASE "{pre_db}" RENAME TO "{db_name}""#);
            let _ = state.admin_pool.execute(revert.as_str()).await;
            return Err(
                BrevityError::Internal(format!("rename staging tenant db failed: {err}")).into(),
            );
        }

        sqlx::query(
            "UPDATE apps SET schema_version = schema_version + 1, updated_at = now() WHERE tenant_id = $1",
        )
        .bind(tenant.id)
        .execute(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("bump tenant schema versions failed: {e}")))?;
    }

    let updated = sqlx::query(
        "UPDATE recovery_jobs SET status = 'promoted', completed_at = now() \
         WHERE id = $1 \
         RETURNING id, tenant_id, app_slug, target_time, staging_name, status, error, created_by, created_at, completed_at",
    )
    .bind(job.id)
    .fetch_one(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("update promoted job failed: {e}")))?;

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: job.app_slug.as_deref(),
            surface: "pitr",
            action: "recovery_promote",
            resource: &job.staging_name,
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({ "job_id": job.id }),
        },
    )
    .await?;

    Ok(Json(row_to_job_view(&updated)))
}

pub async fn cleanup_recovery(
    State(state): State<AppState>,
    principal: Principal,
    Path((tenant_ident, job_id)): Path<(String, Uuid)>,
) -> Result<Json<RecoveryJobView>, ApiError> {
    let start = Instant::now();
    let tenant = resolve_tenant(&state.control_pool, &tenant_ident).await?;
    check_tenant_access(
        &state.control_pool,
        &principal,
        &tenant,
        TenantAccess::OwnerWrite,
    )
    .await?;

    let job = row_to_job_view(&fetch_job_row(&state, tenant.id, job_id).await?);
    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let short_id = &job.id.simple().to_string()[..8];
    let db_name = tenant_uid.pg_db_name();

    if let Some(ref app_str) = job.app_slug {
        let mut opts = PgConnectOptions::from_str(&state.config.pg_admin_url)
            .map_err(|e| BrevityError::Internal(format!("invalid pg admin url: {e}")))?;
        opts = opts.database(&db_name);
        let mut conn = PgConnection::connect_with(&opts)
            .await
            .map_err(|e| BrevityError::Internal(format!("connect tenant db failed: {e}")))?;
        let pre_name = format!("{app_str}__pre_pitr_{short_id}");
        for schema in [&job.staging_name, &pre_name] {
            let drop_stmt = format!(r#"DROP SCHEMA IF EXISTS "{schema}" CASCADE"#);
            conn.execute(drop_stmt.as_str())
                .await
                .map_err(|e| BrevityError::Internal(format!("drop schema {schema} failed: {e}")))?;
        }
    } else {
        let pre_db = format!("{db_name}__pre_pitr_{short_id}");
        for target_db in [&job.staging_name, &pre_db] {
            let drop_stmt = format!(r#"DROP DATABASE IF EXISTS "{target_db}" WITH (FORCE)"#);
            state
                .admin_pool
                .execute(drop_stmt.as_str())
                .await
                .map_err(|e| BrevityError::Internal(format!("drop db {target_db} failed: {e}")))?;
        }
    }

    let updated = sqlx::query(
        "UPDATE recovery_jobs SET status = 'cleaned', completed_at = now() \
         WHERE id = $1 \
         RETURNING id, tenant_id, app_slug, target_time, staging_name, status, error, created_by, created_at, completed_at",
    )
    .bind(job.id)
    .fetch_one(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("update cleaned job failed: {e}")))?;

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: job.app_slug.as_deref(),
            surface: "pitr",
            action: "recovery_cleanup",
            resource: &job.staging_name,
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({ "job_id": job.id }),
        },
    )
    .await?;

    Ok(Json(row_to_job_view(&updated)))
}

async fn fetch_job_row(
    state: &AppState,
    tenant_id: Uuid,
    job_id: Uuid,
) -> Result<sqlx::postgres::PgRow, BrevityError> {
    sqlx::query(
        "SELECT id, tenant_id, app_slug, target_time, staging_name, status, error, created_by, created_at, completed_at \
         FROM recovery_jobs WHERE id = $1 AND tenant_id = $2",
    )
    .bind(job_id)
    .bind(tenant_id)
    .fetch_optional(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("recovery job lookup failed: {e}")))?
    .ok_or_else(|| BrevityError::NotFound(format!("recovery job '{job_id}' not found")))
}

fn row_to_job_view(r: &sqlx::postgres::PgRow) -> RecoveryJobView {
    RecoveryJobView {
        id: r.get("id"),
        tenant_id: r.get("tenant_id"),
        app_slug: r.get("app_slug"),
        target_time: r.get("target_time"),
        staging_name: r.get("staging_name"),
        status: r.get("status"),
        error: r.get("error"),
        created_by: r.get("created_by"),
        created_at: r.get("created_at"),
        completed_at: r.get("completed_at"),
    }
}
