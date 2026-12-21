use chrono::{SecondsFormat, Utc};
use sqlx::{AnyPool, FromRow};
use uuid::Uuid;

use crate::{
    auth::{generate_session_token, hash_token},
    error::CoreError,
    models::{AppPassword, CreatedAppPassword},
};

const MAX_LABEL_CHARS: usize = 100;
const PREFIX_CHARS: usize = 6;

#[derive(FromRow)]
struct AppPasswordRow {
    id: String,
    mailbox_id: String,
    label: String,
    password_prefix: String,
    created_at: String,
    last_used_at: Option<String>,
}

impl From<AppPasswordRow> for AppPassword {
    fn from(row: AppPasswordRow) -> Self {
        Self {
            id: row.id,
            mailbox_id: row.mailbox_id,
            label: row.label,
            password_prefix: row.password_prefix,
            created_at: row.created_at,
            last_used_at: row.last_used_at,
        }
    }
}

fn now_timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub async fn create_app_password(
    pool: &AnyPool,
    mailbox_id: &str,
    label: &str,
) -> Result<CreatedAppPassword, CoreError> {
    let label = label.trim();
    if label.is_empty() {
        return Err(CoreError::Validation(
            "app password label is required".to_string(),
        ));
    }
    if label.chars().count() > MAX_LABEL_CHARS {
        return Err(CoreError::Validation(format!(
            "app password label must not exceed {MAX_LABEL_CHARS} characters"
        )));
    }

    let active: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM mailboxes WHERE id = $1 AND active = 1")
            .bind(mailbox_id)
            .fetch_one(pool)
            .await?;
    if active == 0 {
        return Err(CoreError::Validation(
            "mailbox must exist and be active".to_string(),
        ));
    }

    let (secret, secret_hash) = generate_session_token();
    let prefix = secret.chars().take(PREFIX_CHARS).collect::<String>();
    let id = Uuid::new_v4().to_string();
    let created_at = now_timestamp();

    sqlx::query(
        "INSERT INTO app_passwords
         (id, mailbox_id, label, password_hash, password_prefix, created_at)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(&id)
    .bind(mailbox_id)
    .bind(label)
    .bind(&secret_hash)
    .bind(&prefix)
    .bind(&created_at)
    .execute(pool)
    .await?;

    Ok(CreatedAppPassword {
        password: AppPassword {
            id,
            mailbox_id: mailbox_id.to_string(),
            label: label.to_string(),
            password_prefix: prefix,
            created_at,
            last_used_at: None,
        },
        secret,
    })
}

pub async fn list_app_passwords(
    pool: &AnyPool,
    mailbox_id: &str,
) -> Result<Vec<AppPassword>, CoreError> {
    let mailbox_exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mailboxes WHERE id = $1")
        .bind(mailbox_id)
        .fetch_one(pool)
        .await?;
    if mailbox_exists == 0 {
        return Err(CoreError::NotFound("mailbox".to_string()));
    }

    let rows = sqlx::query_as::<_, AppPasswordRow>(
        "SELECT id, mailbox_id, label, password_prefix, created_at, last_used_at
         FROM app_passwords
         WHERE mailbox_id = $1
         ORDER BY created_at DESC",
    )
    .bind(mailbox_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(AppPassword::from).collect())
}

pub async fn delete_app_password(
    pool: &AnyPool,
    mailbox_id: &str,
    id: &str,
) -> Result<(), CoreError> {
    let result = sqlx::query("DELETE FROM app_passwords WHERE id = $1 AND mailbox_id = $2")
        .bind(id)
        .bind(mailbox_id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(CoreError::NotFound("app password".to_string()));
    }
    Ok(())
}

pub async fn verify_app_password(
    pool: &AnyPool,
    mailbox_id: &str,
    password: &str,
) -> Result<bool, CoreError> {
    if password.is_empty() {
        return Ok(false);
    }

    let secret_hash = hash_token(password);
    let id = sqlx::query_scalar::<_, String>(
        "SELECT id FROM app_passwords WHERE mailbox_id = $1 AND password_hash = $2",
    )
    .bind(mailbox_id)
    .bind(&secret_hash)
    .fetch_optional(pool)
    .await?;

    let Some(id) = id else {
        return Ok(false);
    };

    if let Err(error) = sqlx::query("UPDATE app_passwords SET last_used_at = $1 WHERE id = $2")
        .bind(now_timestamp())
        .bind(&id)
        .execute(pool)
        .await
    {
        tracing::warn!(app_password_id = %id, error = %error, "failed to record app password use");
    }
    Ok(true)
}
