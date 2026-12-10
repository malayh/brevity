pub mod http;
pub mod s3_gateway;
pub mod sigv4;
pub mod store;

use uuid::Uuid;

use brevity_core::auth::{has_capability, Capability};
use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, BucketName};

use crate::control::auth::Principal;
use crate::control::tenants::{check_tenant_access, resolve_tenant, TenantAccess, TenantView};
use crate::control::AppState;

pub async fn resolve_blob_context(
    state: &AppState,
    principal: &Principal,
    tenant_query: Option<&str>,
    app: &AppSlug,
    bucket: &BucketName,
    require_write: bool,
) -> Result<TenantView, BrevityError> {
    let tenant = match principal {
        Principal::Token(tok) => {
            let tenant = resolve_tenant(&state.control_pool, &tok.tenant_id.to_string()).await?;
            if let Some(requested) = tenant_query {
                let req_tenant = resolve_tenant(&state.control_pool, requested).await?;
                if req_tenant.id != tenant.id {
                    return Err(BrevityError::Forbidden(
                        "token does not belong to target tenant".to_owned(),
                    ));
                }
            }
            if !tok.app_scopes.allows(app) {
                return Err(BrevityError::Forbidden(format!(
                    "token is not scoped for app '{}'",
                    app
                )));
            }
            let needed = if require_write {
                Capability::BlobWrite
            } else {
                Capability::BlobRead
            };
            if !has_capability(&tok.capabilities, needed) {
                return Err(BrevityError::Forbidden(format!(
                    "{needed} capability required"
                )));
            }
            tenant
        }
        Principal::RootAdmin { .. } | Principal::User { .. } => {
            let ident = tenant_query.ok_or_else(|| {
                BrevityError::Validation(
                    "tenant query parameter is required when not using a runtime token".to_owned(),
                )
            })?;
            let tenant = resolve_tenant(&state.control_pool, ident).await?;
            let access = if require_write {
                TenantAccess::MemberWrite
            } else {
                TenantAccess::Read
            };
            check_tenant_access(&state.control_pool, principal, &tenant, access).await?;
            tenant
        }
    };

    verify_bucket_exists(&state.control_pool, tenant.id, app, bucket).await?;
    Ok(tenant)
}

pub async fn verify_bucket_exists(
    pool: &sqlx::PgPool,
    tenant_id: Uuid,
    app: &AppSlug,
    bucket: &BucketName,
) -> Result<(), BrevityError> {
    let exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT b.id \
         FROM app_buckets b \
         JOIN apps a ON a.id = b.app_id \
         WHERE a.tenant_id = $1 AND a.slug = $2 AND b.name = $3",
    )
    .bind(tenant_id)
    .bind(app.as_str())
    .bind(bucket.as_str())
    .fetch_optional(pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("bucket lookup failed: {e}")))?;

    if exists.is_none() {
        return Err(BrevityError::NotFound(format!(
            "bucket '{}' not found in app '{}'",
            bucket, app
        )));
    }
    Ok(())
}
