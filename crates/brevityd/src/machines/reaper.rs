use std::time::Duration;

use sqlx::PgPool;

use brevity_core::error::BrevityError;

pub async fn reconcile_online_on_startup(pool: &PgPool) -> Result<(), BrevityError> {
    sqlx::query(
        "UPDATE machines \
         SET status = 'offline', disconnected_at = COALESCE(disconnected_at, now()) \
         WHERE status = 'online'",
    )
    .execute(pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("machine startup reconcile failed: {e}")))?;
    Ok(())
}

pub async fn reap_expired_ephemeral(pool: &PgPool) -> Result<u64, BrevityError> {
    let res = sqlx::query(
        "DELETE FROM machines \
         WHERE ephemeral = true \
           AND status = 'offline' \
           AND disconnected_at IS NOT NULL \
           AND disconnected_at <= now() - make_interval(secs => ephemeral_grace_secs)",
    )
    .execute(pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("ephemeral reaper failed: {e}")))?;
    Ok(res.rows_affected())
}

pub fn spawn_ephemeral_reaper(pool: PgPool, interval: Duration) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(interval);
        loop {
            tick.tick().await;
            if let Err(err) = reap_expired_ephemeral(&pool).await {
                tracing::warn!("ephemeral machine reaper error: {err}");
            }
        }
    });
}
