use std::collections::BTreeMap;
use std::time::Instant;

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{Postgres, QueryBuilder, Row};

use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, TenantUid};

use crate::apply::TenantQuery;
use crate::control::audit::OwnedAuditEntry;
use crate::control::auth::Principal;
use crate::control::{ApiError, AppState};
use crate::db::catalog::TableSchema;
use crate::db::roles::resolve_effective_role;
use crate::db::{map_pg_error, quote_ident, resolve_db_context, set_tx_context};

const DEFAULT_LIMIT: i64 = 100;
const MAX_LIMIT: i64 = 1000;
const MAX_FILTER_DEPTH: usize = 4;
const DEFAULT_TIMEOUT_MS: u64 = 30_000;

#[derive(Debug, Deserialize)]
pub struct StructuredQueryRequest {
    pub select: Option<Vec<String>>,
    pub filter: Option<FilterNode>,
    pub search: Option<String>,
    #[serde(default)]
    pub sort: Vec<SortSpec>,
    pub group_by: Option<String>,
    #[serde(default)]
    pub aggregates: Vec<AggregateSpec>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    #[serde(default)]
    pub include_total: bool,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum FilterNode {
    Group {
        op: String,
        conditions: Vec<FilterNode>,
    },
    Condition {
        column: String,
        op: String,
        #[serde(default)]
        value: Value,
    },
}

#[derive(Debug, Deserialize)]
pub struct SortSpec {
    pub column: String,
    pub dir: Option<String>,
    pub nulls: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AggregateSpec {
    pub column: String,
    #[serde(rename = "fn")]
    pub func: String,
}

#[derive(Debug, Serialize)]
pub struct GroupBucket {
    pub value: Value,
    pub count: i64,
    pub aggregates: BTreeMap<String, Value>,
}

#[derive(Debug, Serialize)]
pub struct StructuredQueryResponse {
    pub rows: Vec<Value>,
    pub total: Option<i64>,
    pub aggregates: BTreeMap<String, Value>,
    pub groups: Option<Vec<GroupBucket>>,
}

#[derive(Debug, Deserialize)]
pub struct DistinctQuery {
    pub tenant: Option<String>,
    pub q: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct DistinctItem {
    pub value: Value,
    pub count: i64,
}

#[derive(Debug, Serialize)]
pub struct DistinctResponse {
    pub values: Vec<DistinctItem>,
}

pub async fn structured_query(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, table_name)): Path<(String, String)>,
    Query(query): Query<TenantQuery>,
    Json(req): Json<StructuredQueryRequest>,
) -> Result<Json<StructuredQueryResponse>, ApiError> {
    let start = Instant::now();
    let app_slug = AppSlug::parse(&app_param)?;
    let (tenant, scope, level) = resolve_db_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        Some(&app_slug),
        false,
    )
    .await?;
    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let schema_version: i64 =
        sqlx::query_scalar("SELECT schema_version FROM apps WHERE tenant_id = $1 AND slug = $2")
            .bind(tenant.id)
            .bind(app_slug.as_str())
            .fetch_optional(&state.control_pool)
            .await
            .map_err(|e| BrevityError::Internal(format!("schema version lookup failed: {e}")))?
            .ok_or_else(|| BrevityError::NotFound(format!("app '{}' not found", app_slug)))?;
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

    let select_cols = validate_select(&req.select, table)?;
    let limit = req.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let offset = req.offset.unwrap_or(0);
    if offset < 0 {
        return Err(BrevityError::Validation("offset must be >= 0".to_owned()).into());
    }
    if let Some(ref f) = req.filter {
        validate_filter(f, table, 0)?;
    }
    for s in &req.sort {
        if table.column(&s.column).is_none() {
            return Err(
                BrevityError::Validation(format!("unknown sort column '{}'", s.column)).into(),
            );
        }
    }
    if let Some(ref g) = req.group_by {
        if table.column(g).is_none() {
            return Err(BrevityError::Validation(format!("unknown group_by column '{g}'")).into());
        }
    }
    for a in &req.aggregates {
        validate_aggregate(a, table)?;
    }

    let search = req
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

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
    push_where_clause(&mut qb, table, req.filter.as_ref(), search)?;
    if !req.sort.is_empty() {
        qb.push(" ORDER BY ");
        for (idx, s) in req.sort.iter().enumerate() {
            if idx > 0 {
                qb.push(", ");
            }
            qb.push(quote_ident(&s.column));
            let dir = match s.dir.as_deref() {
                Some("desc") | Some("DESC") => " DESC",
                _ => " ASC",
            };
            qb.push(dir);
            if let Some(nulls) = s.nulls.as_deref() {
                if nulls.eq_ignore_ascii_case("first") {
                    qb.push(" NULLS FIRST");
                } else if nulls.eq_ignore_ascii_case("last") {
                    qb.push(" NULLS LAST");
                }
            }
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

    let total = if req.include_total {
        let mut cqb: QueryBuilder<'_, Postgres> = QueryBuilder::new("SELECT COUNT(*) FROM ");
        cqb.push(quote_ident(app_slug.as_str()));
        cqb.push(".");
        cqb.push(quote_ident(&table.name));
        push_where_clause(&mut cqb, table, req.filter.as_ref(), search)?;
        let count: i64 = cqb
            .build_query_scalar()
            .fetch_one(&mut *tx)
            .await
            .map_err(map_pg_error)?;
        Some(count)
    } else {
        None
    };

    let mut aggregates = BTreeMap::new();
    if !req.aggregates.is_empty() {
        let mut aqb: QueryBuilder<'_, Postgres> = QueryBuilder::new("SELECT jsonb_build_object(");
        for (idx, a) in req.aggregates.iter().enumerate() {
            if idx > 0 {
                aqb.push(", ");
            }
            let key = format!("{}:{}", a.column, a.func);
            aqb.push_bind(key);
            aqb.push(", ");
            aqb.push(agg_expr(a));
        }
        aqb.push(") AS agg_json FROM ");
        aqb.push(quote_ident(app_slug.as_str()));
        aqb.push(".");
        aqb.push(quote_ident(&table.name));
        push_where_clause(&mut aqb, table, req.filter.as_ref(), search)?;
        let val: Value = aqb
            .build()
            .fetch_one(&mut *tx)
            .await
            .map_err(map_pg_error)?
            .get("agg_json");
        if let Value::Object(map) = val {
            for (k, v) in map {
                aggregates.insert(k, v);
            }
        }
    }

    let groups = if let Some(ref group_col) = req.group_by {
        let mut gqb: QueryBuilder<'_, Postgres> = QueryBuilder::new("SELECT to_jsonb(");
        gqb.push(quote_ident(group_col));
        gqb.push(") AS g_val, COUNT(*) AS g_cnt");
        if !req.aggregates.is_empty() {
            gqb.push(", jsonb_build_object(");
            for (idx, a) in req.aggregates.iter().enumerate() {
                if idx > 0 {
                    gqb.push(", ");
                }
                let key = format!("{}:{}", a.column, a.func);
                gqb.push_bind(key);
                gqb.push(", ");
                gqb.push(agg_expr(a));
            }
            gqb.push(") AS g_agg");
        } else {
            gqb.push(", '{}'::jsonb AS g_agg");
        }
        gqb.push(" FROM ");
        gqb.push(quote_ident(app_slug.as_str()));
        gqb.push(".");
        gqb.push(quote_ident(&table.name));
        push_where_clause(&mut gqb, table, req.filter.as_ref(), search)?;
        gqb.push(" GROUP BY ");
        gqb.push(quote_ident(group_col));
        gqb.push(" ORDER BY g_cnt DESC LIMIT 200");

        let g_rows = gqb
            .build()
            .fetch_all(&mut *tx)
            .await
            .map_err(map_pg_error)?;
        let mut out = Vec::with_capacity(g_rows.len());
        for r in g_rows {
            let val: Option<Value> = r.get("g_val");
            let count: i64 = r.get("g_cnt");
            let agg_val: Value = r.get("g_agg");
            let mut map = BTreeMap::new();
            if let Value::Object(obj) = agg_val {
                for (k, v) in obj {
                    map.insert(k, v);
                }
            }
            out.push(GroupBucket {
                value: val.unwrap_or(Value::Null),
                count,
                aggregates: map,
            });
        }
        Some(out)
    } else {
        None
    };

    tx.commit().await.map_err(map_pg_error)?;

    state.audit_batcher.enqueue(OwnedAuditEntry {
        tenant_id: Some(tenant.id),
        user_id: principal.user_id(),
        agent_id: principal.agent_id().map(ToOwned::to_owned),
        token_id: principal.token_id(),
        app_slug: Some(app_slug.as_str().to_owned()),
        surface: "db_rest",
        action: "query".to_owned(),
        resource: table.name.clone(),
        status_code: 200,
        latency_ms: start.elapsed().as_millis() as i32,
        meta: json!({ "rows": rows.len() }),
    });

    Ok(Json(StructuredQueryResponse {
        rows,
        total,
        aggregates,
        groups,
    }))
}

pub async fn distinct_values(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, table_name, col_name)): Path<(String, String, String)>,
    Query(query): Query<DistinctQuery>,
) -> Result<Json<DistinctResponse>, ApiError> {
    let app_slug = AppSlug::parse(&app_param)?;
    let (tenant, scope, level) = resolve_db_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        Some(&app_slug),
        false,
    )
    .await?;
    let tenant_uid = TenantUid::parse(&tenant.uid)?;
    let schema_version: i64 =
        sqlx::query_scalar("SELECT schema_version FROM apps WHERE tenant_id = $1 AND slug = $2")
            .bind(tenant.id)
            .bind(app_slug.as_str())
            .fetch_optional(&state.control_pool)
            .await
            .map_err(|e| BrevityError::Internal(format!("schema version lookup failed: {e}")))?
            .ok_or_else(|| BrevityError::NotFound(format!("app '{}' not found", app_slug)))?;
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
    if table.column(&col_name).is_none() {
        return Err(BrevityError::NotFound(format!("column '{col_name}' not found")).into());
    }
    let limit = query.limit.unwrap_or(100).clamp(1, 200);

    let mut tx = pool.begin().await.map_err(map_pg_error)?;
    set_tx_context(&mut tx, tenant.id, &principal, DEFAULT_TIMEOUT_MS).await?;

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new("SELECT to_jsonb(");
    qb.push(quote_ident(&col_name));
    qb.push(") AS val, COUNT(*) AS cnt FROM ");
    qb.push(quote_ident(app_slug.as_str()));
    qb.push(".");
    qb.push(quote_ident(&table.name));
    if let Some(q) = query.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        qb.push(" WHERE ");
        qb.push(quote_ident(&col_name));
        qb.push("::text ILIKE ");
        qb.push_bind(format!("%{q}%"));
    }
    qb.push(" GROUP BY ");
    qb.push(quote_ident(&col_name));
    qb.push(" ORDER BY cnt DESC, val ASC LIMIT ");
    qb.push_bind(limit);

    let rows = qb.build().fetch_all(&mut *tx).await.map_err(map_pg_error)?;
    tx.commit().await.map_err(map_pg_error)?;

    let values = rows
        .into_iter()
        .map(|r| DistinctItem {
            value: r.get::<Option<Value>, _>("val").unwrap_or(Value::Null),
            count: r.get("cnt"),
        })
        .collect();

    Ok(Json(DistinctResponse { values }))
}

fn validate_select(
    select: &Option<Vec<String>>,
    table: &TableSchema,
) -> Result<Vec<String>, BrevityError> {
    let Some(cols) = select else {
        return Ok(table.columns.iter().map(|c| c.name.clone()).collect());
    };
    if cols.is_empty() {
        return Err(BrevityError::Validation(
            "select list must not be empty".to_owned(),
        ));
    }
    for col in cols {
        if table.column(col).is_none() {
            return Err(BrevityError::Validation(format!(
                "unknown select column '{col}'"
            )));
        }
    }
    Ok(cols.clone())
}

fn validate_filter(
    node: &FilterNode,
    table: &TableSchema,
    depth: usize,
) -> Result<(), BrevityError> {
    if depth > MAX_FILTER_DEPTH {
        return Err(BrevityError::Validation(format!(
            "filter nesting exceeds max depth {MAX_FILTER_DEPTH}"
        )));
    }
    match node {
        FilterNode::Group { op, conditions } => {
            if !op.eq_ignore_ascii_case("and") && !op.eq_ignore_ascii_case("or") {
                return Err(BrevityError::Validation(format!(
                    "unsupported group operator '{op}'"
                )));
            }
            for child in conditions {
                validate_filter(child, table, depth + 1)?;
            }
        }
        FilterNode::Condition { column, op, value } => {
            if table.column(column).is_none() {
                return Err(BrevityError::Validation(format!(
                    "unknown filter column '{column}'"
                )));
            }
            match op.as_str() {
                "eq" | "neq" | "gt" | "gte" | "lt" | "lte" | "contains" | "not_contains"
                | "starts_with" | "ends_with" | "is_null" | "is_not_null" => {}
                "in" | "not_in" => {
                    let Value::Array(arr) = value else {
                        return Err(BrevityError::Validation(format!(
                            "operator '{op}' requires an array value"
                        )));
                    };
                    if arr.is_empty() {
                        return Err(BrevityError::Validation(format!(
                            "operator '{op}' array must not be empty"
                        )));
                    }
                }
                _ => {
                    return Err(BrevityError::Validation(format!(
                        "unsupported filter operator '{op}'"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn validate_aggregate(agg: &AggregateSpec, table: &TableSchema) -> Result<(), BrevityError> {
    if table.column(&agg.column).is_none() {
        return Err(BrevityError::Validation(format!(
            "unknown aggregate column '{}'",
            agg.column
        )));
    }
    if !matches!(
        agg.func.as_str(),
        "count" | "count_empty" | "count_filled" | "count_unique" | "sum" | "avg" | "min" | "max"
    ) {
        return Err(BrevityError::Validation(format!(
            "unsupported aggregate function '{}'",
            agg.func
        )));
    }
    Ok(())
}

fn agg_expr(agg: &AggregateSpec) -> String {
    let col = quote_ident(&agg.column);
    match agg.func.as_str() {
        "count" => "COUNT(*)".to_owned(),
        "count_empty" => format!("COUNT(*) FILTER (WHERE {col} IS NULL OR {col}::text = '')"),
        "count_filled" => {
            format!("COUNT(*) FILTER (WHERE {col} IS NOT NULL AND {col}::text <> '')")
        }
        "count_unique" => format!("COUNT(DISTINCT {col})"),
        "sum" => format!("SUM({col})"),
        "avg" => format!("ROUND(AVG({col})::numeric, 2)"),
        "min" => format!("MIN({col})"),
        "max" => format!("MAX({col})"),
        _ => "COUNT(*)".to_owned(),
    }
}

fn push_where_clause(
    qb: &mut QueryBuilder<'_, Postgres>,
    table: &TableSchema,
    filter: Option<&FilterNode>,
    search: Option<&str>,
) -> Result<(), BrevityError> {
    let has_filter = filter.is_some_and(filter_has_clauses);
    let has_search = search.is_some() && !table.columns.is_empty();
    if !has_filter && !has_search {
        return Ok(());
    }
    qb.push(" WHERE ");
    let mut need_and = false;
    if has_filter {
        if let Some(f) = filter {
            push_filter_node(qb, table, f)?;
            need_and = true;
        }
    }
    if let Some(term) = search {
        let searchable: Vec<&str> = table
            .columns
            .iter()
            .filter(|c| !c.pg_type.starts_with("vector") && c.pg_type != "bytea")
            .map(|c| c.name.as_str())
            .collect();
        if !searchable.is_empty() {
            if need_and {
                qb.push(" AND ");
            }
            let pattern = format!("%{term}%");
            qb.push("(");
            for (idx, col) in searchable.iter().enumerate() {
                if idx > 0 {
                    qb.push(" OR ");
                }
                qb.push("COALESCE(");
                qb.push(quote_ident(col));
                qb.push("::text, '') ILIKE ");
                qb.push_bind(pattern.clone());
            }
            qb.push(")");
        }
    }
    Ok(())
}

fn filter_has_clauses(node: &FilterNode) -> bool {
    match node {
        FilterNode::Condition { .. } => true,
        FilterNode::Group { conditions, .. } => conditions.iter().any(filter_has_clauses),
    }
}

fn push_filter_node(
    qb: &mut QueryBuilder<'_, Postgres>,
    table: &TableSchema,
    node: &FilterNode,
) -> Result<(), BrevityError> {
    match node {
        FilterNode::Group { op, conditions } => {
            let active: Vec<&FilterNode> = conditions
                .iter()
                .filter(|c| filter_has_clauses(c))
                .collect();
            if active.is_empty() {
                qb.push("TRUE");
                return Ok(());
            }
            let joiner = if op.eq_ignore_ascii_case("or") {
                " OR "
            } else {
                " AND "
            };
            qb.push("(");
            for (idx, child) in active.iter().enumerate() {
                if idx > 0 {
                    qb.push(joiner);
                }
                push_filter_node(qb, table, child)?;
            }
            qb.push(")");
        }
        FilterNode::Condition { column, op, value } => {
            let col_schema = table
                .column(column)
                .ok_or_else(|| BrevityError::Validation(format!("unknown column '{column}'")))?;
            let ident = quote_ident(&col_schema.name);
            let cast = format!("::text::{}", col_schema.pg_type);
            match op.as_str() {
                "is_null" => {
                    qb.push(ident);
                    qb.push(" IS NULL");
                }
                "is_not_null" => {
                    qb.push(ident);
                    qb.push(" IS NOT NULL");
                }
                "eq" | "neq" | "gt" | "gte" | "lt" | "lte" => {
                    let sql_op = match op.as_str() {
                        "eq" => " = ",
                        "neq" => " <> ",
                        "gt" => " > ",
                        "gte" => " >= ",
                        "lt" => " < ",
                        _ => " <= ",
                    };
                    qb.push(ident);
                    qb.push(sql_op);
                    qb.push_bind(json_value_to_string(value));
                    qb.push(cast);
                }
                "contains" => {
                    qb.push("COALESCE(");
                    qb.push(ident);
                    qb.push("::text, '') ILIKE ");
                    qb.push_bind(format!("%{}%", json_value_to_string(value)));
                }
                "not_contains" => {
                    qb.push("COALESCE(");
                    qb.push(ident);
                    qb.push("::text, '') NOT ILIKE ");
                    qb.push_bind(format!("%{}%", json_value_to_string(value)));
                }
                "starts_with" => {
                    qb.push("COALESCE(");
                    qb.push(ident);
                    qb.push("::text, '') ILIKE ");
                    qb.push_bind(format!("{}%", json_value_to_string(value)));
                }
                "ends_with" => {
                    qb.push("COALESCE(");
                    qb.push(ident);
                    qb.push("::text, '') ILIKE ");
                    qb.push_bind(format!("%{}", json_value_to_string(value)));
                }
                "in" | "not_in" => {
                    let Value::Array(items) = value else {
                        return Err(BrevityError::Validation("expected array".to_owned()));
                    };
                    qb.push(ident);
                    qb.push(if op == "in" { " IN (" } else { " NOT IN (" });
                    for (idx, item) in items.iter().enumerate() {
                        if idx > 0 {
                            qb.push(", ");
                        }
                        qb.push_bind(json_value_to_string(item));
                        qb.push(cast.clone());
                    }
                    qb.push(")");
                }
                _ => {
                    return Err(BrevityError::Validation(format!(
                        "unsupported filter operator '{op}'"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn json_value_to_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}
