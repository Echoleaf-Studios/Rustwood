use chrono::{Duration, SecondsFormat, Utc};
use sqlx::{AnyPool, FromRow};
use uuid::Uuid;

use crate::{
    accounts::{create_mailbox_in_transaction, fetch_mailbox_by_id},
    auth::{generate_session_token, hash_password, hash_token},
    db::map_unique_violation,
    error::CoreError,
    models::{Invite, Mailbox},
    validation::{
        normalize_display_name, normalize_domain, normalize_email, normalize_local_part,
        validate_password,
    },
};

const MAX_INVITE_HOURS: i64 = 720;
const MAX_INVITE_NOTE_CHARS: usize = 500;
const TOKEN_PREFIX_CHARS: usize = 8;

#[derive(Debug)]
pub struct CreatedInvite {
    pub invite: Invite,
    pub token: String,
}

#[derive(FromRow)]
struct InviteRow {
    id: String,
    domain: String,
    email: Option<String>,
    note: Option<String>,
    quota_bytes: Option<i64>,
    token_prefix: String,
    expires_at: String,
    used_at: Option<String>,
    revoked_at: Option<String>,
    used_by_email: Option<String>,
    created_by: String,
    created_at: String,
}

impl InviteRow {
    fn into_invite(self, now: &str) -> Invite {
        let status = invite_status(
            self.used_at.as_deref(),
            self.revoked_at.as_deref(),
            &self.expires_at,
            now,
        );
        Invite {
            id: self.id,
            domain: self.domain,
            email: self.email,
            note: self.note,
            quota_bytes: self.quota_bytes,
            token_prefix: self.token_prefix,
            expires_at: self.expires_at,
            used_at: self.used_at,
            revoked_at: self.revoked_at,
            used_by_email: self.used_by_email,
            created_by: self.created_by,
            created_at: self.created_at,
            status,
        }
    }
}

#[derive(FromRow)]
struct InviteAcceptRow {
    id: String,
    domain_id: String,
    domain: String,
    quota_bytes: Option<i64>,
    expires_at: String,
    used_at: Option<String>,
    revoked_at: Option<String>,
}

fn now_timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn invite_status(
    used_at: Option<&str>,
    revoked_at: Option<&str>,
    expires_at: &str,
    now: &str,
) -> String {
    if used_at.is_some() {
        "used".to_string()
    } else if revoked_at.is_some() {
        "revoked".to_string()
    } else if expires_at <= now {
        "expired".to_string()
    } else {
        "pending".to_string()
    }
}

fn normalize_optional_email(email: Option<&str>) -> Result<Option<String>, CoreError> {
    match email.map(str::trim).filter(|value| !value.is_empty()) {
        Some(email) => Ok(Some(normalize_email(email)?)),
        None => Ok(None),
    }
}

fn normalize_note(note: Option<&str>) -> Result<Option<String>, CoreError> {
    let Some(note) = note else {
        return Ok(None);
    };
    let note = note.trim();
    if note.is_empty() {
        return Ok(None);
    }
    if note.chars().count() > MAX_INVITE_NOTE_CHARS {
        return Err(CoreError::Validation(format!(
            "invite note must not exceed {MAX_INVITE_NOTE_CHARS} characters"
        )));
    }
    Ok(Some(note.to_string()))
}

fn validate_expiry(expires_in_hours: i64) -> Result<(), CoreError> {
    if !(1..=MAX_INVITE_HOURS).contains(&expires_in_hours) {
        return Err(CoreError::Validation(format!(
            "invite expiry must be between 1 and {MAX_INVITE_HOURS} hours"
        )));
    }
    Ok(())
}

pub async fn create_invite(
    pool: &AnyPool,
    domain: &str,
    email: Option<&str>,
    note: Option<&str>,
    quota_bytes: Option<i64>,
    expires_in_hours: i64,
    created_by: &str,
) -> Result<CreatedInvite, CoreError> {
    let domain = normalize_domain(domain)?;
    let email = normalize_optional_email(email)?;
    let note = normalize_note(note)?;

    if quota_bytes.is_some_and(|value| value <= 0) {
        return Err(CoreError::Validation(
            "quota must be greater than zero when specified".to_string(),
        ));
    }
    validate_expiry(expires_in_hours)?;

    let domain_id = sqlx::query_scalar::<_, String>("SELECT id FROM domains WHERE name = $1")
        .bind(&domain)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::NotFound("domain".to_string()))?;

    let (token, token_hash) = generate_session_token();
    let token_prefix = token.chars().take(TOKEN_PREFIX_CHARS).collect::<String>();
    let id = Uuid::new_v4().to_string();
    let now = Utc::now();
    let created_at = now.to_rfc3339_opts(SecondsFormat::Millis, true);
    let expires_at =
        (now + Duration::hours(expires_in_hours)).to_rfc3339_opts(SecondsFormat::Millis, true);

    sqlx::query(
        "INSERT INTO invites
         (id, domain_id, email, note, quota_bytes, token_hash, token_prefix, expires_at, created_by, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(&id)
    .bind(&domain_id)
    .bind(email)
    .bind(note)
    .bind(quota_bytes)
    .bind(&token_hash)
    .bind(&token_prefix)
    .bind(&expires_at)
    .bind(created_by)
    .bind(&created_at)
    .execute(pool)
    .await
    .map_err(|error| map_unique_violation(error, "invite could not be created"))?;

    let invite = fetch_invite_by_id(pool, &id).await?;
    Ok(CreatedInvite { invite, token })
}

pub async fn list_invites(pool: &AnyPool) -> Result<Vec<Invite>, CoreError> {
    let now = now_timestamp();
    let rows = sqlx::query_as::<_, InviteRow>(
        "SELECT i.id, d.name AS domain, i.email, i.note, i.quota_bytes, i.token_prefix,
                i.expires_at, i.used_at, i.revoked_at, i.used_by_email, i.created_by, i.created_at
         FROM invites i
         JOIN domains d ON d.id = i.domain_id
         ORDER BY CASE
                    WHEN i.used_at IS NULL AND i.revoked_at IS NULL AND i.expires_at > $1 THEN 0
                    ELSE 1
                  END,
                  i.created_at DESC",
    )
    .bind(&now)
    .fetch_all(pool)
    .await?;

    Ok(rows.into_iter().map(|row| row.into_invite(&now)).collect())
}

pub async fn find_invite_by_token(pool: &AnyPool, token: &str) -> Result<Invite, CoreError> {
    let token = token.trim();
    if token.is_empty() {
        return Err(CoreError::NotFound("invite".to_string()));
    }

    let now = now_timestamp();
    let token_hash = hash_token(token);
    let row = sqlx::query_as::<_, InviteRow>(
        "SELECT i.id, d.name AS domain, i.email, i.note, i.quota_bytes, i.token_prefix,
                i.expires_at, i.used_at, i.revoked_at, i.used_by_email, i.created_by, i.created_at
         FROM invites i
         JOIN domains d ON d.id = i.domain_id
         WHERE i.token_hash = $1",
    )
    .bind(&token_hash)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| CoreError::NotFound("invite".to_string()))?;

    Ok(row.into_invite(&now))
}

pub async fn revoke_invite(pool: &AnyPool, id: &str) -> Result<Invite, CoreError> {
    let now = now_timestamp();
    let result = sqlx::query(
        "UPDATE invites
         SET revoked_at = $1
         WHERE id = $2 AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(&now)
    .bind(id)
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        let invite = fetch_invite_by_id(pool, id).await?;
        let message = if invite.used_at.is_some() {
            "invite was already used"
        } else {
            "invite is already revoked"
        };
        return Err(CoreError::Conflict(message.to_string()));
    }

    fetch_invite_by_id(pool, id).await
}

pub async fn accept_invite(
    pool: &AnyPool,
    token: &str,
    local_part: &str,
    display_name: Option<&str>,
    password: &str,
) -> Result<Mailbox, CoreError> {
    let token = token.trim();
    if token.is_empty() {
        return Err(CoreError::NotFound("invite".to_string()));
    }

    let local_part = normalize_local_part(local_part)?;
    let display_name = normalize_display_name(display_name)?;
    validate_password(password)?;
    let password_hash = hash_password(password)?;
    let token_hash = hash_token(token);
    let now = now_timestamp();

    let mut transaction = pool.begin().await?;
    let row = sqlx::query_as::<_, InviteAcceptRow>(
        "SELECT i.id, i.domain_id, d.name AS domain, i.quota_bytes, i.expires_at,
                i.used_at, i.revoked_at
         FROM invites i
         JOIN domains d ON d.id = i.domain_id
         WHERE i.token_hash = $1",
    )
    .bind(&token_hash)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or_else(|| CoreError::NotFound("invite".to_string()))?;

    if row.used_at.is_some() {
        return Err(CoreError::Conflict(
            "invite has already been used".to_string(),
        ));
    }
    if row.revoked_at.is_some() {
        return Err(CoreError::Conflict("invite has been revoked".to_string()));
    }
    if row.expires_at.as_str() <= now.as_str() {
        return Err(CoreError::Conflict("invite has expired".to_string()));
    }

    let email = format!("{local_part}@{}", row.domain);
    let claimed = sqlx::query(
        "UPDATE invites
         SET used_at = $1, used_by_email = $2
         WHERE id = $3
           AND used_at IS NULL
           AND revoked_at IS NULL
           AND expires_at > $1",
    )
    .bind(&now)
    .bind(&email)
    .bind(&row.id)
    .execute(&mut *transaction)
    .await?;

    if claimed.rows_affected() == 0 {
        return Err(CoreError::Conflict(
            "invite is no longer available".to_string(),
        ));
    }

    let mailbox_id = create_mailbox_in_transaction(
        &mut transaction,
        &row.domain_id,
        &local_part,
        &password_hash,
        display_name.as_deref(),
        row.quota_bytes,
    )
    .await?;
    transaction.commit().await?;

    fetch_mailbox_by_id(pool, &mailbox_id).await
}

async fn fetch_invite_by_id(pool: &AnyPool, id: &str) -> Result<Invite, CoreError> {
    let now = now_timestamp();
    let row = sqlx::query_as::<_, InviteRow>(
        "SELECT i.id, d.name AS domain, i.email, i.note, i.quota_bytes, i.token_prefix,
                i.expires_at, i.used_at, i.revoked_at, i.used_by_email, i.created_by, i.created_at
         FROM invites i
         JOIN domains d ON d.id = i.domain_id
         WHERE i.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| CoreError::NotFound("invite".to_string()))?;

    Ok(row.into_invite(&now))
}

#[cfg(test)]
mod tests {
    use crate::{
        accounts,
        config::Config,
        db,
        error::CoreError,
        invites::{
            accept_invite, create_invite, find_invite_by_token, list_invites, revoke_invite,
        },
    };

    const ADMIN_PASSWORD: &str = "correct horse battery staple";
    const MAILBOX_PASSWORD: &str = "another long mailbox password";

    async fn test_pool() -> (tempfile::TempDir, sqlx::AnyPool, String, String) {
        let directory = tempfile::tempdir().unwrap();
        let config = Config {
            data_dir: directory.path().to_path_buf(),
            ..Config::default()
        };
        let pool = db::connect(&config).await.unwrap();
        let admin = accounts::create_first_admin(&pool, "admin@example.test", ADMIN_PASSWORD)
            .await
            .unwrap();
        let domain = accounts::create_domain(&pool, "example.test")
            .await
            .unwrap();
        (directory, pool, admin.id, domain.name)
    }

    #[tokio::test]
    async fn invite_lifecycle_creates_a_mailbox_once() {
        let (_directory, pool, admin_id, domain) = test_pool().await;
        let created = create_invite(
            &pool,
            &domain,
            Some("person@example.test"),
            Some("Welcome to Rustwood"),
            Some(1024 * 1024),
            24,
            &admin_id,
        )
        .await
        .unwrap();

        assert_eq!(created.invite.status, "pending");
        assert_eq!(created.invite.email.as_deref(), Some("person@example.test"));
        assert_eq!(created.invite.token_prefix.len(), 8);
        assert!(!created.token.is_empty());

        let listed = list_invites(&pool).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].domain, domain);

        let looked_up = find_invite_by_token(&pool, &created.token).await.unwrap();
        assert_eq!(looked_up.id, created.invite.id);
        assert_eq!(looked_up.status, "pending");

        let mailbox = accept_invite(
            &pool,
            &created.token,
            "alice",
            Some("Alice Example"),
            MAILBOX_PASSWORD,
        )
        .await
        .unwrap();
        assert_eq!(mailbox.email, "alice@example.test");
        assert_eq!(mailbox.display_name.as_deref(), Some("Alice Example"));
        assert_eq!(mailbox.quota_bytes, Some(1024 * 1024));

        let reused = accept_invite(&pool, &created.token, "bob", None, MAILBOX_PASSWORD).await;
        assert!(matches!(reused, Err(CoreError::Conflict(_))));

        let after = find_invite_by_token(&pool, &created.token).await.unwrap();
        assert_eq!(after.status, "used");
        assert_eq!(after.used_by_email.as_deref(), Some("alice@example.test"));

        pool.close().await;
    }

    #[tokio::test]
    async fn revoked_and_expired_invites_cannot_be_accepted() {
        let (_directory, pool, admin_id, domain) = test_pool().await;
        let revoked = create_invite(&pool, &domain, None, None, None, 24, &admin_id)
            .await
            .unwrap();
        let revoked_after = revoke_invite(&pool, &revoked.invite.id).await.unwrap();
        assert_eq!(revoked_after.status, "revoked");
        let rejected =
            accept_invite(&pool, &revoked.token, "revoked", None, MAILBOX_PASSWORD).await;
        assert!(matches!(rejected, Err(CoreError::Conflict(_))));

        let expired = create_invite(&pool, &domain, None, None, None, 1, &admin_id)
            .await
            .unwrap();
        sqlx::query("UPDATE invites SET expires_at = $1 WHERE id = $2")
            .bind("2000-01-01T00:00:00.000Z")
            .bind(&expired.invite.id)
            .execute(&pool)
            .await
            .unwrap();
        let rejected =
            accept_invite(&pool, &expired.token, "expired", None, MAILBOX_PASSWORD).await;
        assert!(matches!(rejected, Err(CoreError::Conflict(_))));

        let expired_info = find_invite_by_token(&pool, &expired.token).await.unwrap();
        assert_eq!(expired_info.status, "expired");

        pool.close().await;
    }
}
