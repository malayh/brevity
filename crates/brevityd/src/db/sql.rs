use std::time::Instant;

use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::postgres::PgRow;
use sqlx::{Column, Executor, Row, TypeInfo};
use uuid::Uuid;

use brevity_core::auth::AppScope;
use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, TenantUid};

use crate::apply::TenantQuery;
use crate::control::audit::OwnedAuditEntry;
use crate::control::auth::Principal;
use crate::control::{ApiError, AppState};
use crate::db::roles::resolve_effective_role;
use crate::db::{map_pg_error, quote_ident, resolve_db_context, set_tx_context};

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 120_000;

#[derive(Debug, Deserialize)]
pub struct SqlRequest {
    pub sql: String,
    #[serde(default)]
    pub params: Vec<Value>,
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct SqlResponse {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub rows_affected: u64,
}

pub async fn app_sql(
    State(state): State<AppState>,
    principal: Principal,
    Path(app_param): Path<String>,
    Query(query): Query<TenantQuery>,
    Json(req): Json<SqlRequest>,
) -> Result<Json<SqlResponse>, ApiError> {
    let app_slug = AppSlug::parse(&app_param)?;
    execute_sql(
        state,
        principal,
        query.tenant.as_deref(),
        Some(app_slug),
        req,
    )
    .await
}

pub async fn tenant_sql(
    State(state): State<AppState>,
    principal: Principal,
    Query(query): Query<TenantQuery>,
    Json(req): Json<SqlRequest>,
) -> Result<Json<SqlResponse>, ApiError> {
    execute_sql(state, principal, query.tenant.as_deref(), None, req).await
}

async fn execute_sql(
    state: AppState,
    principal: Principal,
    tenant_query: Option<&str>,
    target_app: Option<AppSlug>,
    req: SqlRequest,
) -> Result<Json<SqlResponse>, ApiError> {
    let start = Instant::now();
    if req.sql.trim().is_empty() {
        return Err(BrevityError::Validation("sql must not be empty".to_owned()).into());
    }
    let timeout_ms = req
        .timeout_ms
        .unwrap_or(DEFAULT_TIMEOUT_MS)
        .clamp(100, MAX_TIMEOUT_MS);

    let (tenant, scope, level) =
        resolve_db_context(&state, &principal, tenant_query, target_app.as_ref(), false).await?;
    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let effective = resolve_effective_role(&state, tenant.id, &tenant_uid, &scope, level).await?;
    let pool = state
        .role_pools
        .get_or_connect(&state.config.pg_admin_url, tenant_uid.as_str(), &effective)
        .await?;

    let search_path = build_search_path(&state, tenant.id, target_app.as_ref(), &scope).await?;

    let mut tx = pool.begin().await.map_err(map_pg_error)?;
    set_tx_context(&mut tx, tenant.id, &principal, timeout_ms).await?;

    let set_path_sql = format!("SET LOCAL search_path TO {search_path}");
    tx.execute(set_path_sql.as_str())
        .await
        .map_err(map_pg_error)?;

    let mut query = sqlx::query(&req.sql);
    for param in &req.params {
        query = bind_json_param(query, param);
    }

    let mut columns: Vec<String> = Vec::new();
    let mut rows: Vec<Vec<Value>> = Vec::new();
    let rows_affected: u64;

    if sql_returns_rows(&req.sql) {
        let fetched = query.fetch_all(&mut *tx).await.map_err(map_pg_error)?;
        if let Some(first) = fetched.first() {
            columns = first
                .columns()
                .iter()
                .map(|c| c.name().to_owned())
                .collect();
        }
        rows = fetched.iter().map(decode_row).collect();
        rows_affected = rows.len() as u64;
    } else {
        let done = query.execute(&mut *tx).await.map_err(map_pg_error)?;
        rows_affected = done.rows_affected();
    }

    tx.commit().await.map_err(map_pg_error)?;

    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: target_app.as_ref().map(|a| a.as_str().to_owned()),
        surface: "db_sql",
        action: "sql".to_owned(),
        resource: target_app
            .as_ref()
            .map(|a| a.as_str().to_owned())
            .unwrap_or_else(|| "*".to_owned()),
        status_code: 200,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({
            "rows": rows.len(),
            "rows_affected": rows_affected,
        }),
    });

    Ok(Json(SqlResponse {
        columns,
        rows,
        rows_affected,
    }))
}

fn sql_returns_rows(sql: &str) -> bool {
    let upper = sql.trim_start().to_ascii_uppercase();
    upper.starts_with("SELECT")
        || upper.starts_with("WITH")
        || upper.starts_with("VALUES")
        || upper.starts_with("SHOW")
        || upper.starts_with("EXPLAIN")
        || upper.starts_with("TABLE")
        || upper.contains(" RETURNING ")
}

async fn build_search_path(
    state: &AppState,
    tenant_id: Uuid,
    target_app: Option<&AppSlug>,
    scope: &AppScope,
) -> Result<String, BrevityError> {
    if let Some(app) = target_app {
        return Ok(format!("{}, public", quote_ident(app.as_str())));
    }
    let mut schemas = match scope {
        AppScope::List { apps } => apps
            .iter()
            .map(|a| quote_ident(a.as_str()))
            .collect::<Vec<_>>(),
        AppScope::All => {
            let slugs: Vec<String> =
                sqlx::query_scalar("SELECT slug FROM apps WHERE tenant_id = $1 ORDER BY slug ASC")
                    .bind(tenant_id)
                    .fetch_all(&state.control_pool)
                    .await
                    .map_err(|e| BrevityError::Internal(format!("list tenant apps failed: {e}")))?;
            slugs.into_iter().map(|s| quote_ident(&s)).collect()
        }
    };
    schemas.push("public".to_owned());
    Ok(schemas.join(", "))
}

fn bind_json_param<'a>(
    q: sqlx::query::Query<'a, sqlx::Postgres, sqlx::postgres::PgArguments>,
    val: &'a Value,
) -> sqlx::query::Query<'a, sqlx::Postgres, sqlx::postgres::PgArguments> {
    match val {
        Value::Null => q.bind(Option::<String>::None),
        Value::Bool(b) => q.bind(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                q.bind(i)
            } else if let Some(f) = n.as_f64() {
                q.bind(f)
            } else {
                q.bind(n.to_string())
            }
        }
        Value::String(s) => q.bind(s.as_str()),
        Value::Array(_) | Value::Object(_) => q.bind(val),
    }
}

fn decode_row(row: &PgRow) -> Vec<Value> {
    let mut out = Vec::with_capacity(row.len());
    for (idx, col) in row.columns().iter().enumerate() {
        let val = match col.type_info().name() {
            "BOOL" => row
                .try_get::<Option<bool>, _>(idx)
                .ok()
                .flatten()
                .map(Value::Bool)
                .unwrap_or(Value::Null),
            "INT2" => row
                .try_get::<Option<i16>, _>(idx)
                .ok()
                .flatten()
                .map(Value::from)
                .unwrap_or(Value::Null),
            "INT4" => row
                .try_get::<Option<i32>, _>(idx)
                .ok()
                .flatten()
                .map(Value::from)
                .unwrap_or(Value::Null),
            "INT8" => row
                .try_get::<Option<i64>, _>(idx)
                .ok()
                .flatten()
                .map(Value::from)
                .unwrap_or(Value::Null),
            "FLOAT4" => row
                .try_get::<Option<f32>, _>(idx)
                .ok()
                .flatten()
                .and_then(|v| serde_json::Number::from_f64(f64::from(v)))
                .map(Value::Number)
                .unwrap_or(Value::Null),
            "FLOAT8" => row
                .try_get::<Option<f64>, _>(idx)
                .ok()
                .flatten()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or(Value::Null),
            "UUID" => row
                .try_get::<Option<Uuid>, _>(idx)
                .ok()
                .flatten()
                .map(|u| Value::String(u.to_string()))
                .unwrap_or(Value::Null),
            "JSON" | "JSONB" => row
                .try_get::<Option<Value>, _>(idx)
                .ok()
                .flatten()
                .unwrap_or(Value::Null),
            "TIMESTAMPTZ" => row
                .try_get::<Option<DateTime<Utc>>, _>(idx)
                .ok()
                .flatten()
                .map(|dt| Value::String(dt.to_rfc3339()))
                .unwrap_or(Value::Null),
            "TIMESTAMP" => row
                .try_get::<Option<NaiveDateTime>, _>(idx)
                .ok()
                .flatten()
                .map(|dt| Value::String(dt.to_string()))
                .unwrap_or(Value::Null),
            "DATE" => row
                .try_get::<Option<NaiveDate>, _>(idx)
                .ok()
                .flatten()
                .map(|d| Value::String(d.to_string()))
                .unwrap_or(Value::Null),
            "BYTEA" => row
                .try_get::<Option<Vec<u8>>, _>(idx)
                .ok()
                .flatten()
                .map(|b| Value::String(format!("\\x{}", hex::encode(b))))
                .unwrap_or(Value::Null),
            _ => row
                .try_get::<Option<String>, _>(idx)
                .ok()
                .flatten()
                .map(Value::String)
                .unwrap_or(Value::Null),
        };
        out.push(val);
    }
    out
}
