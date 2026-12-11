use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use brevity_core::error::BrevityError;

use crate::control::auth::Principal;
use crate::machines::MachineApiError;

pub const VALID_SURFACES: [&str; 5] = ["all", "screen", "browser", "exec", "fs"];

#[derive(Debug, Clone, Serialize)]
pub struct LeaseView {
    pub machine_id: Uuid,
    pub surface: String,
    pub holder_token_id: Option<Uuid>,
    pub holder_user_id: Option<Uuid>,
    pub holder_agent_id: String,
    pub reason: String,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct AcquireLeaseRequest {
    #[serde(default = "default_surface")]
    pub surface: String,
    #[serde(default = "default_ttl_secs")]
    pub ttl_secs: i64,
    #[serde(default)]
    pub reason: String,
}

fn default_surface() -> String {
    "all".to_owned()
}

fn default_ttl_secs() -> i64 {
    300
}

pub fn validate_surface(raw: &str) -> Result<&'static str, BrevityError> {
    VALID_SURFACES
        .into_iter()
        .find(|s| *s == raw)
        .ok_or_else(|| {
            BrevityError::Validation(format!(
                "invalid lease surface '{raw}': expected one of all, screen, browser, exec, fs"
            ))
        })
}

pub fn caller_identity(
    principal: &Principal,
) -> Result<(Option<Uuid>, Option<Uuid>, String), BrevityError> {
    match principal {
        Principal::Token(tok) => Ok((Some(tok.id), tok.user_id, tok.agent_id.clone())),
        Principal::User { user_id, email } => Ok((None, Some(*user_id), email.clone())),
        Principal::RootAdmin {
            user_id: Some(user_id),
        } => Ok((None, Some(*user_id), "root-admin".to_owned())),
        Principal::RootAdmin { user_id: None } => Err(BrevityError::Validation(
            "acquiring a lease requires a user session or agent token".to_owned(),
        )),
    }
}

fn same_holder(
    row_token_id: Option<Uuid>,
    row_user_id: Option<Uuid>,
    caller_token_id: Option<Uuid>,
    caller_user_id: Option<Uuid>,
) -> bool {
    if caller_token_id.is_some() {
        return row_token_id == caller_token_id;
    }
    row_token_id.is_none() && row_user_id == caller_user_id
}

pub async fn acquire_lease(
    pool: &PgPool,
    machine_id: Uuid,
    principal: &Principal,
    surface_raw: &str,
    ttl_secs: i64,
    reason: &str,
) -> Result<LeaseView, MachineApiError> {
    let surface = validate_surface(surface_raw.trim())?;
    let clamped_ttl = ttl_secs.clamp(10, 3600);
    let (caller_token_id, caller_user_id, caller_agent_id) = caller_identity(principal)?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| BrevityError::Internal(format!("lease tx begin failed: {e}")))?;

    let exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM machines WHERE id = $1 FOR UPDATE")
            .bind(machine_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| BrevityError::Internal(format!("machine lock failed: {e}")))?;
    if exists.is_none() {
        return Err(BrevityError::NotFound("machine not found".to_owned()).into());
    }

    sqlx::query("DELETE FROM machine_leases WHERE machine_id = $1 AND expires_at <= now()")
        .bind(machine_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| BrevityError::Internal(format!("lease expire prune failed: {e}")))?;

    let active_rows = sqlx::query(
        "SELECT surface, holder_token_id, holder_user_id, holder_agent_id, expires_at \
         FROM machine_leases WHERE machine_id = $1 AND expires_at > now()",
    )
    .bind(machine_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| BrevityError::Internal(format!("lease lookup failed: {e}")))?;

    for row in &active_rows {
        let row_surface: String = row.get("surface");
        let row_token: Option<Uuid> = row.get("holder_token_id");
        let row_user: Option<Uuid> = row.get("holder_user_id");
        let conflicts = surface == "all" || row_surface == "all" || row_surface == surface;
        if conflicts && !same_holder(row_token, row_user, caller_token_id, caller_user_id) {
            return Err(MachineApiError::Leased {
                surface: row_surface,
                holder_agent_id: row.get("holder_agent_id"),
                expires_at: row.get("expires_at"),
            });
        }
    }

    let expires_at = Utc::now() + Duration::seconds(clamped_ttl);
    let row = sqlx::query(
        "INSERT INTO machine_leases \
         (machine_id, surface, holder_token_id, holder_user_id, holder_agent_id, reason, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (machine_id, surface) DO UPDATE \
         SET holder_token_id = EXCLUDED.holder_token_id, \
             holder_user_id = EXCLUDED.holder_user_id, \
             holder_agent_id = EXCLUDED.holder_agent_id, \
             reason = EXCLUDED.reason, \
             expires_at = EXCLUDED.expires_at \
         RETURNING machine_id, surface, holder_token_id, holder_user_id, holder_agent_id, reason, expires_at, created_at",
    )
    .bind(machine_id)
    .bind(surface)
    .bind(caller_token_id)
    .bind(caller_user_id)
    .bind(&caller_agent_id)
    .bind(reason.trim())
    .bind(expires_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| BrevityError::Internal(format!("lease upsert failed: {e}")))?;

    tx.commit()
        .await
        .map_err(|e| BrevityError::Internal(format!("lease tx commit failed: {e}")))?;

    Ok(row_to_lease_view(&row))
}

pub async fn list_leases(pool: &PgPool, machine_id: Uuid) -> Result<Vec<LeaseView>, BrevityError> {
    let rows = sqlx::query(
        "SELECT machine_id, surface, holder_token_id, holder_user_id, holder_agent_id, reason, expires_at, created_at \
         FROM machine_leases \
         WHERE machine_id = $1 AND expires_at > now() \
         ORDER BY surface ASC",
    )
    .bind(machine_id)
    .fetch_all(pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("list leases failed: {e}")))?;

    Ok(rows.iter().map(row_to_lease_view).collect())
}

pub async fn release_lease(
    pool: &PgPool,
    machine_id: Uuid,
    principal: &Principal,
    can_force: bool,
    surface_raw: &str,
    force: bool,
) -> Result<(), MachineApiError> {
    let surface = validate_surface(surface_raw.trim())?;
    let row = sqlx::query(
        "SELECT holder_token_id, holder_user_id, holder_agent_id, expires_at \
         FROM machine_leases \
         WHERE machine_id = $1 AND surface = $2 AND expires_at > now()",
    )
    .bind(machine_id)
    .bind(surface)
    .fetch_optional(pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("lease fetch failed: {e}")))?;

    let Some(row) = row else {
        return Err(BrevityError::NotFound(format!("active lease '{surface}' not found")).into());
    };

    let row_token: Option<Uuid> = row.get("holder_token_id");
    let row_user: Option<Uuid> = row.get("holder_user_id");
    let is_holder = match caller_identity(principal) {
        Ok((ct, cu, _)) => same_holder(row_token, row_user, ct, cu),
        Err(_) => false,
    };

    if !(is_holder || force && can_force) {
        return Err(BrevityError::Forbidden(
            "only the lease holder or a tenant owner with force=true can release this lease"
                .to_owned(),
        )
        .into());
    }

    sqlx::query("DELETE FROM machine_leases WHERE machine_id = $1 AND surface = $2")
        .bind(machine_id)
        .bind(surface)
        .execute(pool)
        .await
        .map_err(|e| BrevityError::Internal(format!("lease delete failed: {e}")))?;

    Ok(())
}

pub async fn check_lease_conflict(
    pool: &PgPool,
    machine_id: Uuid,
    principal: &Principal,
    surface: &str,
) -> Result<(), MachineApiError> {
    let rows = sqlx::query(
        "SELECT surface, holder_token_id, holder_user_id, holder_agent_id, expires_at \
         FROM machine_leases \
         WHERE machine_id = $1 AND expires_at > now() AND surface IN ('all', $2)",
    )
    .bind(machine_id)
    .bind(surface)
    .fetch_all(pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("lease conflict check failed: {e}")))?;

    if rows.is_empty() {
        return Ok(());
    }
    let (caller_token, caller_user) = match caller_identity(principal) {
        Ok((ct, cu, _)) => (ct, cu),
        Err(_) => (None, None),
    };
    for row in rows {
        let row_token: Option<Uuid> = row.get("holder_token_id");
        let row_user: Option<Uuid> = row.get("holder_user_id");
        if !same_holder(row_token, row_user, caller_token, caller_user) {
            return Err(MachineApiError::Leased {
                surface: row.get("surface"),
                holder_agent_id: row.get("holder_agent_id"),
                expires_at: row.get("expires_at"),
            });
        }
    }
    Ok(())
}

fn row_to_lease_view(row: &sqlx::postgres::PgRow) -> LeaseView {
    LeaseView {
        machine_id: row.get("machine_id"),
        surface: row.get("surface"),
        holder_token_id: row.get("holder_token_id"),
        holder_user_id: row.get("holder_user_id"),
        holder_agent_id: row.get("holder_agent_id"),
        reason: row.get("reason"),
        expires_at: row.get("expires_at"),
        created_at: row.get("created_at"),
    }
}
