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
    pub is_generated: bool,
    pub enum_values: Option<Vec<String>>,
    pub check_values: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IndexSchema {
    pub name: String,
    pub unique: bool,
    pub definition: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ForeignKeySchema {
    pub name: String,
    pub columns: Vec<String>,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    pub on_delete: String,
    pub on_update: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TableSchema {
    pub name: String,
    pub kind: String,
    pub row_estimate: i64,
    pub columns: Vec<ColumnSchema>,
    pub primary_key: Vec<String>,
    pub foreign_keys: Vec<ForeignKeySchema>,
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
        "SELECT c.oid, c.relname, c.relkind::text AS relkind, \
                GREATEST(c.reltuples::bigint, 0) AS row_estimate \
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
                COALESCE(i.indisprimary, false) AS is_pk, \
                (a.attgenerated <> '' OR a.attidentity <> '') AS is_generated, \
                CASE WHEN t.typtype = 'e' THEN \
                  ARRAY(SELECT e.enumlabel FROM pg_enum e WHERE e.enumtypid = t.oid ORDER BY e.enumsortorder) \
                ELSE NULL END AS enum_values \
         FROM pg_class c \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
         JOIN pg_type t ON t.oid = a.atttypid \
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

    let check_rows = sqlx::query(
        "SELECT c.relname AS table_name, \
                a.attname AS col_name, \
                pg_get_constraintdef(con.oid) AS con_def \
         FROM pg_constraint con \
         JOIN pg_class c ON c.oid = con.conrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = con.conkey[1] \
         WHERE n.nspname = $1 \
           AND con.contype = 'c' \
           AND array_length(con.conkey, 1) = 1 \
           AND c.relname <> '_brevity_migrations'",
    )
    .bind(app.as_str())
    .fetch_all(pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("catalog check query failed: {e}")))?;

    let mut checks_by_col: HashMap<(String, String), Vec<String>> = HashMap::new();
    for r in check_rows {
        let tname: String = r.get("table_name");
        let cname: String = r.get("col_name");
        let def: String = r.get("con_def");
        if let Some(vals) = parse_check_in_values(&def) {
            checks_by_col.insert((tname, cname), vals);
        }
    }

    let fk_rows = sqlx::query(
        "SELECT con.conname AS fk_name, \
                src.relname AS src_table, \
                ARRAY( \
                  SELECT a.attname \
                  FROM unnest(con.conkey) WITH ORDINALITY AS k(attnum, ord) \
                  JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.attnum \
                  ORDER BY k.ord \
                ) AS src_cols, \
                ref_ns.nspname AS ref_schema, \
                ref_cls.relname AS ref_table, \
                ARRAY( \
                  SELECT a.attname \
                  FROM unnest(con.confkey) WITH ORDINALITY AS k(attnum, ord) \
                  JOIN pg_attribute a ON a.attrelid = con.confrelid AND a.attnum = k.attnum \
                  ORDER BY k.ord \
                ) AS ref_cols, \
                con.confdeltype::text AS del_type, \
                con.confupdtype::text AS upd_type \
         FROM pg_constraint con \
         JOIN pg_class src ON src.oid = con.conrelid \
         JOIN pg_namespace src_ns ON src_ns.oid = src.relnamespace \
         JOIN pg_class ref_cls ON ref_cls.oid = con.confrelid \
         JOIN pg_namespace ref_ns ON ref_ns.oid = ref_cls.relnamespace \
         WHERE src_ns.nspname = $1 \
           AND con.contype = 'f' \
           AND src.relname <> '_brevity_migrations' \
         ORDER BY src.relname ASC, con.conname ASC",
    )
    .bind(app.as_str())
    .fetch_all(pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("catalog fk query failed: {e}")))?;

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
        let cname: String = r.get("col_name");
        let check_values = checks_by_col.remove(&(tname.clone(), cname.clone()));
        cols_by_table.entry(tname).or_default().push(ColumnSchema {
            name: cname,
            pg_type: r.get("pg_type"),
            nullable: r.get("nullable"),
            has_default: r.get("has_default"),
            is_primary_key: r.get("is_pk"),
            is_generated: r.get("is_generated"),
            enum_values: r.get("enum_values"),
            check_values,
        });
    }

    let mut fks_by_table: HashMap<String, Vec<ForeignKeySchema>> = HashMap::new();
    for r in fk_rows {
        let tname: String = r.get("src_table");
        let del: String = r.get("del_type");
        let upd: String = r.get("upd_type");
        fks_by_table
            .entry(tname)
            .or_default()
            .push(ForeignKeySchema {
                name: r.get("fk_name"),
                columns: r.get("src_cols"),
                ref_schema: r.get("ref_schema"),
                ref_table: r.get("ref_table"),
                ref_columns: r.get("ref_cols"),
                on_delete: fk_action_label(&del).to_owned(),
                on_update: fk_action_label(&upd).to_owned(),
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
        let relkind: String = r.get("relkind");
        let row_estimate: i64 = r.get("row_estimate");
        let kind = match relkind.as_str() {
            "v" => "view",
            "m" => "materialized_view",
            _ => "table",
        }
        .to_owned();
        let columns = cols_by_table.remove(&name).unwrap_or_default();
        let primary_key = columns
            .iter()
            .filter(|c| c.is_primary_key)
            .map(|c| c.name.clone())
            .collect();
        let foreign_keys = fks_by_table.remove(&name).unwrap_or_default();
        let indexes = idxs_by_table.remove(&name).unwrap_or_default();
        tables.push(TableSchema {
            name,
            kind,
            row_estimate,
            columns,
            primary_key,
            foreign_keys,
            indexes,
        });
    }

    Ok(SchemaCatalog {
        app: app.as_str().to_owned(),
        schema_version,
        tables,
    })
}

fn fk_action_label(code: &str) -> &'static str {
    match code {
        "c" => "CASCADE",
        "n" => "SET NULL",
        "d" => "SET DEFAULT",
        "r" => "RESTRICT",
        _ => "NO ACTION",
    }
}

fn parse_check_in_values(def: &str) -> Option<Vec<String>> {
    let slice = if let Some(idx) = def.find("ARRAY[") {
        let rest = &def[idx + 6..];
        let end = rest.find(']')?;
        &rest[..end]
    } else if let Some(idx) = def.to_ascii_uppercase().find(" IN (") {
        let rest = &def[idx + 5..];
        let end = rest.find(')')?;
        &rest[..end]
    } else {
        return None;
    };

    let mut values = Vec::new();
    let bytes = slice.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            i += 1;
            let mut val = String::new();
            while i < bytes.len() {
                if bytes[i] == b'\'' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                        val.push('\'');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                val.push(bytes[i] as char);
                i += 1;
            }
            values.push(val);
        } else {
            i += 1;
        }
    }
    if values.is_empty() {
        None
    } else {
        Some(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pg_check_array_values() {
        let def = "CHECK ((stage = ANY (ARRAY['lead'::text, 'qualified'::text, 'won'::text])))";
        assert_eq!(
            parse_check_in_values(def),
            Some(vec![
                "lead".to_owned(),
                "qualified".to_owned(),
                "won".to_owned()
            ])
        );
    }
}
