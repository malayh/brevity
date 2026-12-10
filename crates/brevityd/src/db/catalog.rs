use std::collections::HashMap;
use std::time::Duration;

use moka::future::Cache;
use serde::Serialize;
use sqlx::{PgPool, Row};

use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, TenantUid};

#[derive(Debug, Clone, Serialize)]
pub struct ColumnSchema {
    pub name: String,
    pub pg_type: String,
    pub nullable: bool,
    pub has_default: bool,
    pub is_primary_key: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct IndexSchema {
    pub name: String,
    pub unique: bool,
    pub definition: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TableSchema {
    pub name: String,
    pub columns: Vec<ColumnSchema>,
    pub primary_key: Vec<String>,
    pub indexes: Vec<IndexSchema>,
}

impl TableSchema {
    pub fn column(&self, name: &str) -> Option<&ColumnSchema> {
        self.columns.iter().find(|c| c.name == name)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SchemaCatalog {
    pub app: String,
    pub schema_version: i64,
    pub tables: Vec<TableSchema>,
}

impl SchemaCatalog {
    pub fn table(&self, name: &str) -> Option<&TableSchema> {
        self.tables.iter().find(|t| t.name == name)
    }
}

#[derive(Clone)]
pub struct CatalogCache {
    cache: Cache<(String, String, i64), SchemaCatalog>,
}

impl CatalogCache {
    pub fn new() -> Self {
        let cache = Cache::builder()
            .max_capacity(1024)
            .time_to_live(Duration::from_secs(300))
            .build();
        Self { cache }
    }

    pub async fn get_or_introspect(
        &self,
        pool: &PgPool,
        tenant_uid: &TenantUid,
        app: &AppSlug,
        schema_version: i64,
    ) -> Result<SchemaCatalog, BrevityError> {
        let key = (
            tenant_uid.as_str().to_owned(),
            app.as_str().to_owned(),
            schema_version,
        );
        if let Some(cached) = self.cache.get(&key).await {
            return Ok(cached);
        }

        let catalog = introspect_schema(pool, app, schema_version).await?;
        self.cache.insert(key, catalog.clone()).await;
        Ok(catalog)
    }
}

impl Default for CatalogCache {
    fn default() -> Self {
        Self::new()
    }
}

async fn introspect_schema(
    pool: &PgPool,
    app: &AppSlug,
    schema_version: i64,
) -> Result<SchemaCatalog, BrevityError> {
    let table_rows = sqlx::query(
        "SELECT c.oid, c.relname \
         FROM pg_class c \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 \
           AND c.relkind IN ('r', 'p', 'v', 'm') \
           AND c.relname <> '_brevity_migrations' \
         ORDER BY c.relname ASC",
    )
    .bind(app.as_str())
    .fetch_all(pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("catalog table query failed: {e}")))?;

    let col_rows = sqlx::query(
        "SELECT c.relname AS table_name, \
                a.attname AS col_name, \
                format_type(a.atttypid, a.atttypmod) AS pg_type, \
                NOT a.attnotnull AS nullable, \
                a.atthasdef AS has_default, \
                COALESCE(i.indisprimary, false) AS is_pk \
         FROM pg_class c \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
         LEFT JOIN pg_index i ON i.indrelid = c.oid AND i.indisprimary AND a.attnum = ANY(i.indkey) \
         WHERE n.nspname = $1 \
           AND c.relkind IN ('r', 'p', 'v', 'm') \
           AND c.relname <> '_brevity_migrations' \
         ORDER BY c.relname ASC, a.attnum ASC",
    )
    .bind(app.as_str())
    .fetch_all(pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("catalog column query failed: {e}")))?;

    let idx_rows = sqlx::query(
        "SELECT t.relname AS table_name, \
                i.relname AS index_name, \
                ix.indisunique AS is_unique, \
                pg_get_indexdef(ix.indexrelid) AS index_def \
         FROM pg_class t \
         JOIN pg_namespace n ON n.oid = t.relnamespace \
         JOIN pg_index ix ON ix.indrelid = t.oid \
         JOIN pg_class i ON i.oid = ix.indexrelid \
         WHERE n.nspname = $1 \
           AND t.relname <> '_brevity_migrations' \
         ORDER BY t.relname ASC, i.relname ASC",
    )
    .bind(app.as_str())
    .fetch_all(pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("catalog index query failed: {e}")))?;

    let mut cols_by_table: HashMap<String, Vec<ColumnSchema>> = HashMap::new();
    for r in col_rows {
        let tname: String = r.get("table_name");
        cols_by_table.entry(tname).or_default().push(ColumnSchema {
            name: r.get("col_name"),
            pg_type: r.get("pg_type"),
            nullable: r.get("nullable"),
            has_default: r.get("has_default"),
            is_primary_key: r.get("is_pk"),
        });
    }

    let mut idxs_by_table: HashMap<String, Vec<IndexSchema>> = HashMap::new();
    for r in idx_rows {
        let tname: String = r.get("table_name");
        idxs_by_table.entry(tname).or_default().push(IndexSchema {
            name: r.get("index_name"),
            unique: r.get("is_unique"),
            definition: r.get("index_def"),
        });
    }

    let mut tables = Vec::with_capacity(table_rows.len());
    for r in table_rows {
        let name: String = r.get("relname");
        let columns = cols_by_table.remove(&name).unwrap_or_default();
        let primary_key = columns
            .iter()
            .filter(|c| c.is_primary_key)
            .map(|c| c.name.clone())
            .collect();
        let indexes = idxs_by_table.remove(&name).unwrap_or_default();
        tables.push(TableSchema {
            name,
            columns,
            primary_key,
            indexes,
        });
    }

    Ok(SchemaCatalog {
        app: app.as_str().to_owned(),
        schema_version,
        tables,
    })
}
