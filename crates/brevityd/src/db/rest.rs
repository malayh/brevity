use std::collections::BTreeSet;
use std::time::Instant;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde_json::{json, Value};
use sqlx::{Postgres, QueryBuilder, Row};

use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, TenantUid};

use crate::control::audit::OwnedAuditEntry;
use crate::control::auth::Principal;
use crate::control::{ApiError, AppState};
use crate::db::catalog::{ColumnSchema, TableSchema};
use crate::db::roles::resolve_effective_role;
use crate::db::{map_pg_error, quote_ident, resolve_db_context, set_tx_context};

const DEFAULT_LIMIT: i64 = 100;
const MAX_LIMIT: i64 = 1000;
const DEFAULT_TIMEOUT_MS: u64 = 30_000;

struct FilterClause {
    column: ColumnSchema,
    op: FilterOp,
}

enum FilterOp {
    Eq(String),
    Neq(String),
    Gt(String),
    Gte(String),
    Lt(String),
    Lte(String),
    Ilike(String),
    In(Vec<String>),
    IsNull,
    IsNotNull,
}

pub async fn get_schema(
    State(state): State<AppState>,
    principal: Principal,
    Path(app_param): Path<String>,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Json<Value>, ApiError> {
    let app_slug = AppSlug::parse(&app_param)?;
    let tenant_q = find_param(&params, "tenant");
    let (tenant, scope, level) =
        resolve_db_context(&state, &principal, tenant_q, Some(&app_slug), false).await?;
    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let schema_version = fetch_schema_version(&state, tenant.id, &app_slug).await?;
    let effective = resolve_effective_role(&state, tenant.id, &tenant_uid, &scope, level).await?;
    let pool = state
        .role_pools
        .get_or_connect(&state.config.pg_admin_url, tenant_uid.as_str(), &effective)
        .await?;
    let catalog = state
        .catalog_cache
        .get_or_introspect(&pool, &tenant_uid, &app_slug, schema_version)
        .await?;
    let value = serde_json::to_value(&catalog)
        .map_err(|e| BrevityError::Internal(format!("schema serialize failed: {e}")))?;
    Ok(Json(value))
}

pub async fn query_table(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, table_name)): Path<(String, String)>,
    headers: HeaderMap,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<impl IntoResponse, ApiError> {
    let start = Instant::now();
    let app_slug = AppSlug::parse(&app_param)?;
    let tenant_q = find_param(&params, "tenant");
    let (tenant, scope, level) =
        resolve_db_context(&state, &principal, tenant_q, Some(&app_slug), false).await?;
    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let schema_version = fetch_schema_version(&state, tenant.id, &app_slug).await?;
    let effective = resolve_effective_role(&state, tenant.id, &tenant_uid, &scope, level).await?;
    let pool = state
        .role_pools
        .get_or_connect(&state.config.pg_admin_url, tenant_uid.as_str(), &effective)
        .await?;
    let catalog = state
        .catalog_cache
        .get_or_introspect(&pool, &tenant_uid, &app_slug, schema_version)
        .await?;
    let table = catalog
        .table(&table_name)
        .ok_or_else(|| BrevityError::NotFound(format!("table '{table_name}' not found")))?;

    let select_cols = parse_select(find_param(&params, "select"), table)?;
    let filters = parse_filters(&params, table)?;
    let orders = parse_order(find_param(&params, "order"), table)?;
    let limit = parse_limit(find_param(&params, "limit"))?;
    let offset = parse_offset(find_param(&params, "offset"))?;
    let want_count = headers
        .get("prefer")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .any(|p| p.trim().eq_ignore_ascii_case("count=exact"))
        });

    let mut tx = pool.begin().await.map_err(map_pg_error)?;
    set_tx_context(&mut tx, tenant.id, &principal, DEFAULT_TIMEOUT_MS).await?;

    let mut qb: QueryBuilder<'_, Postgres> =
        QueryBuilder::new("SELECT to_jsonb(r) AS row_json FROM (SELECT ");
    for (idx, col) in select_cols.iter().enumerate() {
        if idx > 0 {
            qb.push(", ");
        }
        qb.push(quote_ident(col));
    }
    qb.push(" FROM ");
    qb.push(quote_ident(app_slug.as_str()));
    qb.push(".");
    qb.push(quote_ident(&table.name));
    push_where(&mut qb, &filters);
    if !orders.is_empty() {
        qb.push(" ORDER BY ");
        for (idx, (col, dir)) in orders.iter().enumerate() {
            if idx > 0 {
                qb.push(", ");
            }
            qb.push(quote_ident(col));
            qb.push(if *dir { " ASC" } else { " DESC" });
        }
    }
    qb.push(" LIMIT ");
    qb.push_bind(limit);
    qb.push(" OFFSET ");
    qb.push_bind(offset);
    qb.push(") r");

    let rows: Vec<Value> = qb
        .build()
        .fetch_all(&mut *tx)
        .await
        .map_err(map_pg_error)?
        .into_iter()
        .map(|r| r.get::<Value, _>("row_json"))
        .collect();

    let mut resp_headers = HeaderMap::new();
    if want_count {
        let mut count_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new("SELECT COUNT(*) FROM ");
        count_qb.push(quote_ident(app_slug.as_str()));
        count_qb.push(".");
        count_qb.push(quote_ident(&table.name));
        push_where(&mut count_qb, &filters);
        let total: i64 = count_qb
            .build_query_scalar()
            .fetch_one(&mut *tx)
            .await
            .map_err(map_pg_error)?;
        if let Ok(val) = HeaderValue::from_str(&total.to_string()) {
            resp_headers.insert(HeaderName::from_static("x-total-count"), val);
        }
    }

    tx.commit().await.map_err(map_pg_error)?;

    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: Some(app_slug.as_str().to_owned()),
        surface: "db_rest",
        action: "select".to_owned(),
        resource: table.name.clone(),
        status_code: 200,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({ "rows": rows.len() }),
    });

    Ok((StatusCode::OK, resp_headers, Json(rows)))
}

pub async fn insert_table(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, table_name)): Path<(String, String)>,
    Query(params): Query<Vec<(String, String)>>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Vec<Value>>), ApiError> {
    let start = Instant::now();
    let app_slug = AppSlug::parse(&app_param)?;
    let tenant_q = find_param(&params, "tenant");
    let (tenant, scope, level) =
        resolve_db_context(&state, &principal, tenant_q, Some(&app_slug), true).await?;
    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let schema_version = fetch_schema_version(&state, tenant.id, &app_slug).await?;
    let effective = resolve_effective_role(&state, tenant.id, &tenant_uid, &scope, level).await?;
    let pool = state
        .role_pools
        .get_or_connect(&state.config.pg_admin_url, tenant_uid.as_str(), &effective)
        .await?;
    let catalog = state
        .catalog_cache
        .get_or_introspect(&pool, &tenant_uid, &app_slug, schema_version)
        .await?;
    let table = catalog
        .table(&table_name)
        .ok_or_else(|| BrevityError::NotFound(format!("table '{table_name}' not found")))?;

    let records = match body {
        Value::Object(map) => vec![map],
        Value::Array(arr) => {
            if arr.is_empty() {
                return Err(
                    BrevityError::Validation("insert array must not be empty".to_owned()).into(),
                );
            }
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                match item {
                    Value::Object(map) => out.push(map),
                    _ => {
                        return Err(BrevityError::Validation(
                            "each batch insert item must be a JSON object".to_owned(),
                        )
                        .into())
                    }
                }
            }
            out
        }
        _ => {
            return Err(BrevityError::Validation(
                "insert payload must be a JSON object or array of objects".to_owned(),
            )
            .into())
        }
    };

    let mut col_names = BTreeSet::new();
    for rec in &records {
        for key in rec.keys() {
            if table.column(key).is_none() {
                return Err(BrevityError::Validation(format!(
                    "unknown column '{key}' on table '{}'",
                    table.name
                ))
                .into());
            }
            col_names.insert(key.clone());
        }
    }

    let columns: Vec<&ColumnSchema> = col_names
        .iter()
        .map(|name| table.column(name).unwrap())
        .collect();

    let mut tx = pool.begin().await.map_err(map_pg_error)?;
    set_tx_context(&mut tx, tenant.id, &principal, DEFAULT_TIMEOUT_MS).await?;

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new("INSERT INTO ");
    qb.push(quote_ident(app_slug.as_str()));
    qb.push(".");
    qb.push(quote_ident(&table.name));
    if columns.is_empty() {
        qb.push(" DEFAULT VALUES");
    } else {
        qb.push(" (");
        for (idx, col) in columns.iter().enumerate() {
            if idx > 0 {
                qb.push(", ");
            }
            qb.push(quote_ident(&col.name));
        }
        qb.push(") VALUES ");
        for (row_idx, rec) in records.iter().enumerate() {
            if row_idx > 0 {
                qb.push(", ");
            }
            qb.push("(");
            for (col_idx, col) in columns.iter().enumerate() {
                if col_idx > 0 {
                    qb.push(", ");
                }
                match rec.get(&col.name) {
                    None => {
                        qb.push("DEFAULT");
                    }
                    Some(val) => {
                        push_typed_json_bind(&mut qb, val, &col.pg_type);
                    }
                }
            }
            qb.push(")");
        }
    }
    qb.push(" RETURNING to_jsonb(");
    qb.push(quote_ident(&table.name));
    qb.push(") AS row_json");

    let rows: Vec<Value> = qb
        .build()
        .fetch_all(&mut *tx)
        .await
        .map_err(map_pg_error)?
        .into_iter()
        .map(|r| r.get::<Value, _>("row_json"))
        .collect();

    tx.commit().await.map_err(map_pg_error)?;

    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: Some(app_slug.as_str().to_owned()),
        surface: "db_rest",
        action: "insert".to_owned(),
        resource: table.name.clone(),
        status_code: 201,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({ "rows": rows.len() }),
    });

    Ok((StatusCode::CREATED, Json(rows)))
}

pub async fn patch_table(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, table_name)): Path<(String, String)>,
    Query(params): Query<Vec<(String, String)>>,
    Json(body): Json<Value>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let start = Instant::now();
    let app_slug = AppSlug::parse(&app_param)?;
    let tenant_q = find_param(&params, "tenant");
    let (tenant, scope, level) =
        resolve_db_context(&state, &principal, tenant_q, Some(&app_slug), true).await?;
    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let schema_version = fetch_schema_version(&state, tenant.id, &app_slug).await?;
    let effective = resolve_effective_role(&state, tenant.id, &tenant_uid, &scope, level).await?;
    let pool = state
        .role_pools
        .get_or_connect(&state.config.pg_admin_url, tenant_uid.as_str(), &effective)
        .await?;
    let catalog = state
        .catalog_cache
        .get_or_introspect(&pool, &tenant_uid, &app_slug, schema_version)
        .await?;
    let table = catalog
        .table(&table_name)
        .ok_or_else(|| BrevityError::NotFound(format!("table '{table_name}' not found")))?;

    let filters = parse_filters(&params, table)?;
    let allow_full = find_param(&params, "allow_full_update") == Some("true");
    if filters.is_empty() && !allow_full {
        return Err(BrevityError::Validation(
            "unfiltered PATCH rejected; supply filter query params or ?allow_full_update=true"
                .to_owned(),
        )
        .into());
    }

    let Value::Object(map) = body else {
        return Err(BrevityError::Validation("PATCH body must be a JSON object".to_owned()).into());
    };
    if map.is_empty() {
        return Err(BrevityError::Validation("PATCH body must not be empty".to_owned()).into());
    }

    let mut updates = Vec::with_capacity(map.len());
    for (k, v) in map {
        let col = table.column(&k).ok_or_else(|| {
            BrevityError::Validation(format!("unknown column '{k}' on table '{}'", table.name))
        })?;
        updates.push((col, v));
    }

    let mut tx = pool.begin().await.map_err(map_pg_error)?;
    set_tx_context(&mut tx, tenant.id, &principal, DEFAULT_TIMEOUT_MS).await?;

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new("UPDATE ");
    qb.push(quote_ident(app_slug.as_str()));
    qb.push(".");
    qb.push(quote_ident(&table.name));
    qb.push(" SET ");
    for (idx, (col, val)) in updates.iter().enumerate() {
        if idx > 0 {
            qb.push(", ");
        }
        qb.push(quote_ident(&col.name));
        qb.push(" = ");
        push_typed_json_bind(&mut qb, val, &col.pg_type);
    }
    push_where(&mut qb, &filters);
    qb.push(" RETURNING to_jsonb(");
    qb.push(quote_ident(&table.name));
    qb.push(") AS row_json");

    let rows: Vec<Value> = qb
        .build()
        .fetch_all(&mut *tx)
        .await
        .map_err(map_pg_error)?
        .into_iter()
        .map(|r| r.get::<Value, _>("row_json"))
        .collect();

    tx.commit().await.map_err(map_pg_error)?;

    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: Some(app_slug.as_str().to_owned()),
        surface: "db_rest",
        action: "update".to_owned(),
        resource: table.name.clone(),
        status_code: 200,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({ "rows": rows.len() }),
    });

    Ok(Json(rows))
}

pub async fn delete_table(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, table_name)): Path<(String, String)>,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Json<Value>, ApiError> {
    let start = Instant::now();
    let app_slug = AppSlug::parse(&app_param)?;
    let tenant_q = find_param(&params, "tenant");
    let (tenant, scope, level) =
        resolve_db_context(&state, &principal, tenant_q, Some(&app_slug), true).await?;
    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let schema_version = fetch_schema_version(&state, tenant.id, &app_slug).await?;
    let effective = resolve_effective_role(&state, tenant.id, &tenant_uid, &scope, level).await?;
    let pool = state
        .role_pools
        .get_or_connect(&state.config.pg_admin_url, tenant_uid.as_str(), &effective)
        .await?;
    let catalog = state
        .catalog_cache
        .get_or_introspect(&pool, &tenant_uid, &app_slug, schema_version)
        .await?;
    let table = catalog
        .table(&table_name)
        .ok_or_else(|| BrevityError::NotFound(format!("table '{table_name}' not found")))?;

    let filters = parse_filters(&params, table)?;
    let allow_full = find_param(&params, "allow_full_delete") == Some("true");
    if filters.is_empty() && !allow_full {
        return Err(BrevityError::Validation(
            "unfiltered DELETE rejected; supply filter query params or ?allow_full_delete=true"
                .to_owned(),
        )
        .into());
    }

    let mut tx = pool.begin().await.map_err(map_pg_error)?;
    set_tx_context(&mut tx, tenant.id, &principal, DEFAULT_TIMEOUT_MS).await?;

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new("DELETE FROM ");
    qb.push(quote_ident(app_slug.as_str()));
    qb.push(".");
    qb.push(quote_ident(&table.name));
    push_where(&mut qb, &filters);
    qb.push(" RETURNING to_jsonb(");
    qb.push(quote_ident(&table.name));
    qb.push(") AS row_json");

    let rows: Vec<Value> = qb
        .build()
        .fetch_all(&mut *tx)
        .await
        .map_err(map_pg_error)?
        .into_iter()
        .map(|r| r.get::<Value, _>("row_json"))
        .collect();

    tx.commit().await.map_err(map_pg_error)?;

    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: Some(app_slug.as_str().to_owned()),
        surface: "db_rest",
        action: "delete".to_owned(),
        resource: table.name.clone(),
        status_code: 200,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({ "deleted": rows.len() }),
    });

    Ok(Json(json!({ "deleted": rows.len(), "rows": rows })))
}

async fn fetch_schema_version(
    state: &AppState,
    tenant_id: uuid::Uuid,
    app_slug: &AppSlug,
) -> Result<i64, BrevityError> {
    sqlx::query_scalar("SELECT schema_version FROM apps WHERE tenant_id = $1 AND slug = $2")
        .bind(tenant_id)
        .bind(app_slug.as_str())
        .fetch_optional(&state.control_pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("app schema version lookup failed: {e}")))?
        .ok_or_else(|| BrevityError::NotFound(format!("app '{}' not found", app_slug)))
}

fn find_param<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn parse_select(raw: Option<&str>, table: &TableSchema) -> Result<Vec<String>, BrevityError> {
    let Some(raw) = raw else {
        return Ok(table.columns.iter().map(|c| c.name.clone()).collect());
    };
    let mut out = Vec::new();
    for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if table.column(part).is_none() {
            return Err(BrevityError::Validation(format!(
                "unknown select column '{part}' on table '{}'",
                table.name
            )));
        }
        out.push(part.to_owned());
    }
    if out.is_empty() {
        return Err(BrevityError::Validation(
            "select list must not be empty".to_owned(),
        ));
    }
    Ok(out)
}

fn parse_order(
    raw: Option<&str>,
    table: &TableSchema,
) -> Result<Vec<(String, bool)>, BrevityError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (col, asc) = match part.rsplit_once('.') {
            Some((c, "asc")) => (c, true),
            Some((c, "desc")) => (c, false),
            Some((_, dir)) => {
                return Err(BrevityError::Validation(format!(
                    "invalid order direction '{dir}': expected asc or desc"
                )));
            }
            None => (part, true),
        };
        if table.column(col).is_none() {
            return Err(BrevityError::Validation(format!(
                "unknown order column '{col}' on table '{}'",
                table.name
            )));
        }
        out.push((col.to_owned(), asc));
    }
    Ok(out)
}

fn parse_limit(raw: Option<&str>) -> Result<i64, BrevityError> {
    match raw {
        None => Ok(DEFAULT_LIMIT),
        Some(v) => {
            let n: i64 = v
                .parse()
                .map_err(|_| BrevityError::Validation(format!("invalid limit '{v}'")))?;
            if !(1..=MAX_LIMIT).contains(&n) {
                return Err(BrevityError::Validation(format!(
                    "limit must be between 1 and {MAX_LIMIT}"
                )));
            }
            Ok(n)
        }
    }
}

fn parse_offset(raw: Option<&str>) -> Result<i64, BrevityError> {
    match raw {
        None => Ok(0),
        Some(v) => {
            let n: i64 = v
                .parse()
                .map_err(|_| BrevityError::Validation(format!("invalid offset '{v}'")))?;
            if n < 0 {
                return Err(BrevityError::Validation("offset must be >= 0".to_owned()));
            }
            Ok(n)
        }
    }
}

fn parse_filters(
    params: &[(String, String)],
    table: &TableSchema,
) -> Result<Vec<FilterClause>, BrevityError> {
    let mut out = Vec::new();
    for (k, v) in params {
        if matches!(
            k.as_str(),
            "tenant"
                | "select"
                | "order"
                | "limit"
                | "offset"
                | "allow_full_update"
                | "allow_full_delete"
        ) {
            continue;
        }
        let col = table.column(k).ok_or_else(|| {
            BrevityError::Validation(format!(
                "unknown filter column '{k}' on table '{}'",
                table.name
            ))
        })?;
        let op = parse_filter_op(v)?;
        out.push(FilterClause {
            column: col.clone(),
            op,
        });
    }
    Ok(out)
}

fn parse_filter_op(expr: &str) -> Result<FilterOp, BrevityError> {
    if expr == "is.null" {
        return Ok(FilterOp::IsNull);
    }
    if expr == "is.not_null" {
        return Ok(FilterOp::IsNotNull);
    }
    if let Some(rest) = expr.strip_prefix("eq.") {
        return Ok(FilterOp::Eq(rest.to_owned()));
    }
    if let Some(rest) = expr.strip_prefix("neq.") {
        return Ok(FilterOp::Neq(rest.to_owned()));
    }
    if let Some(rest) = expr.strip_prefix("gte.") {
        return Ok(FilterOp::Gte(rest.to_owned()));
    }
    if let Some(rest) = expr.strip_prefix("gt.") {
        return Ok(FilterOp::Gt(rest.to_owned()));
    }
    if let Some(rest) = expr.strip_prefix("lte.") {
        return Ok(FilterOp::Lte(rest.to_owned()));
    }
    if let Some(rest) = expr.strip_prefix("lt.") {
        return Ok(FilterOp::Lt(rest.to_owned()));
    }
    if let Some(rest) = expr.strip_prefix("ilike.") {
        return Ok(FilterOp::Ilike(rest.to_owned()));
    }
    if let Some(rest) = expr.strip_prefix("in.(").and_then(|s| s.strip_suffix(')')) {
        let items: Vec<String> = rest
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        if items.is_empty() {
            return Err(BrevityError::Validation(
                "in.(...) filter must not be empty".to_owned(),
            ));
        }
        return Ok(FilterOp::In(items));
    }
    Err(BrevityError::Validation(format!(
        "unsupported filter expression '{expr}'"
    )))
}

fn push_where<'a>(qb: &mut QueryBuilder<'a, Postgres>, filters: &'a [FilterClause]) {
    if filters.is_empty() {
        return;
    }
    qb.push(" WHERE ");
    for (idx, f) in filters.iter().enumerate() {
        if idx > 0 {
            qb.push(" AND ");
        }
        let col_ident = quote_ident(&f.column.name);
        let cast = format!("::text::{}", f.column.pg_type);
        match &f.op {
            FilterOp::Eq(v) => {
                qb.push(col_ident);
                qb.push(" = ");
                qb.push_bind(v.clone());
                qb.push(cast);
            }
            FilterOp::Neq(v) => {
                qb.push(col_ident);
                qb.push(" <> ");
                qb.push_bind(v.clone());
                qb.push(cast);
            }
            FilterOp::Gt(v) => {
                qb.push(col_ident);
                qb.push(" > ");
                qb.push_bind(v.clone());
                qb.push(cast);
            }
            FilterOp::Gte(v) => {
                qb.push(col_ident);
                qb.push(" >= ");
                qb.push_bind(v.clone());
                qb.push(cast);
            }
            FilterOp::Lt(v) => {
                qb.push(col_ident);
                qb.push(" < ");
                qb.push_bind(v.clone());
                qb.push(cast);
            }
            FilterOp::Lte(v) => {
                qb.push(col_ident);
                qb.push(" <= ");
                qb.push_bind(v.clone());
                qb.push(cast);
            }
            FilterOp::Ilike(v) => {
                qb.push(col_ident);
                qb.push("::text ILIKE ");
                qb.push_bind(v.clone());
            }
            FilterOp::In(items) => {
                qb.push(col_ident);
                qb.push(" IN (");
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        qb.push(", ");
                    }
                    qb.push_bind(item.clone());
                    qb.push(cast.clone());
                }
                qb.push(")");
            }
            FilterOp::IsNull => {
                qb.push(col_ident);
                qb.push(" IS NULL");
            }
            FilterOp::IsNotNull => {
                qb.push(col_ident);
                qb.push(" IS NOT NULL");
            }
        }
    }
}

fn push_typed_json_bind(qb: &mut QueryBuilder<'_, Postgres>, val: &Value, pg_type: &str) {
    match val {
        Value::Null => {
            qb.push("NULL::");
            qb.push(pg_type.to_owned());
        }
        Value::String(s) => {
            qb.push_bind(s.clone());
            qb.push(format!("::text::{pg_type}"));
        }
        Value::Bool(b) => {
            qb.push_bind(b.to_string());
            qb.push(format!("::text::{pg_type}"));
        }
        Value::Number(n) => {
            qb.push_bind(n.to_string());
            qb.push(format!("::text::{pg_type}"));
        }
        Value::Array(_) | Value::Object(_) => {
            qb.push_bind(val.to_string());
            qb.push(format!("::text::{pg_type}"));
        }
    }
}
