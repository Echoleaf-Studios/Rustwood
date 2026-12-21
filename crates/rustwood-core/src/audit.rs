use chrono::{SecondsFormat, Utc};
use sqlx::AnyPool;
use uuid::Uuid;

use crate::{error::CoreError, models::AuditEvent};

pub struct AuditEventInput<'a> {
    pub actor_type: &'a str,
    pub actor_id: Option<&'a str>,
    pub actor_label: Option<&'a str>,
    pub action: &'a str,
    pub target_type: Option<&'a str>,
    pub target_id: Option<&'a str>,
    pub target_label: Option<&'a str>,
    pub client_ip: Option<&'a str>,
    pub details: Option<&'a str>,
}

pub async fn record(pool: &AnyPool, input: AuditEventInput<'_>) {
    if let Err(error) = try_record(pool, input).await {
        tracing::warn!(error = %error, "failed to record audit event");
    }
}

async fn try_record(pool: &AnyPool, input: AuditEventInput<'_>) -> Result<(), CoreError> {
    let id = Uuid::new_v4().to_string();
    let occurred_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);

    sqlx::query(
        "INSERT INTO audit_events
         (id, occurred_at, actor_type, actor_id, actor_label, action,
          target_type, target_id, target_label, client_ip, details)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(&id)
    .bind(&occurred_at)
    .bind(input.actor_type)
    .bind(input.actor_id)
    .bind(input.actor_label)
    .bind(input.action)
    .bind(input.target_type)
    .bind(input.target_id)
    .bind(input.target_label)
    .bind(input.client_ip)
    .bind(input.details)
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn list(pool: &AnyPool, limit: i64) -> Result<Vec<AuditEvent>, CoreError> {
    let limit = limit.clamp(1, 500);
    Ok(sqlx::query_as::<_, AuditEvent>(
        "SELECT id, occurred_at, actor_type, actor_id, actor_label, action,
                target_type, target_id, target_label, client_ip, details
         FROM audit_events
         ORDER BY occurred_at DESC, id DESC
         LIMIT $1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?)
}
