use chrono::{Duration, SecondsFormat, Utc};
use sqlx::{Any, AnyPool, FromRow, Transaction};
use uuid::Uuid;

use crate::{
    auth::{generate_session_token, hash_password, hash_token, verify_password},
    db::map_unique_violation,
    error::CoreError,
    models::{Admin, AdminSessionInfo, Domain, Mailbox, Session},
    validation::{
        normalize_display_name, normalize_domain, normalize_email, normalize_local_part,
        validate_password,
    },
};

const MAX_LOGIN_PASSWORD_BYTES: usize = 1024;

#[derive(FromRow)]
struct AdminWithPassword {
    id: String,
    password_hash: String,
}

#[derive(FromRow)]
struct MailboxWithPassword {
    id: String,
    password_hash: String,
}

#[derive(FromRow)]
struct MailboxRow {
    id: String,
    domain_id: String,
    domain: String,
    local_part: String,
    display_name: Option<String>,
    quota_bytes: Option<i64>,
    storage_bytes: i64,
    active: i64,
    last_login_at: Option<String>,
    created_at: String,
    retention_trash_days: Option<i64>,
    retention_spam_days: Option<i64>,
}

impl From<MailboxRow> for Mailbox {
    fn from(row: MailboxRow) -> Self {
        let email = format!("{}@{}", row.local_part, row.domain);
        Self {
            id: row.id,
            domain_id: row.domain_id,
            domain: row.domain,
            local_part: row.local_part,
            email,
            display_name: row.display_name,
            quota_bytes: row.quota_bytes,
            storage_bytes: row.storage_bytes,
            active: row.active != 0,
            last_login_at: row.last_login_at,
            created_at: row.created_at,
            retention_trash_days: row.retention_trash_days,
            retention_spam_days: row.retention_spam_days,
        }
    }
}

fn now_timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub async fn setup_required(pool: &AnyPool) -> Result<bool, CoreError> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM admins")
        .fetch_one(pool)
        .await?;
    Ok(count == 0)
}

pub async fn create_first_admin(
    pool: &AnyPool,
    email: &str,
    password: &str,
) -> Result<Admin, CoreError> {
    let email = normalize_email(email)?;
    validate_password(password)?;
    let password_hash = hash_password(password)?;
    let id = Uuid::new_v4().to_string();
    let created_at = now_timestamp();

    let result = sqlx::query(
        "INSERT INTO admins (id, email, password_hash, created_at)
         SELECT $1, $2, $3, $4
         WHERE NOT EXISTS (SELECT 1 FROM admins)",
    )
    .bind(&id)
    .bind(&email)
    .bind(&password_hash)
    .bind(&created_at)
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(CoreError::SetupCompleted);
    }

    fetch_admin_by_id(pool, &id).await
}

async fn fetch_admin_by_id(pool: &AnyPool, id: &str) -> Result<Admin, CoreError> {
    sqlx::query_as::<_, Admin>("SELECT id, email, created_at FROM admins WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .map_err(|error| match error {
            sqlx::Error::RowNotFound => CoreError::NotFound("administrator".to_string()),
            other => CoreError::Database(other),
        })
}

pub async fn login_admin(
    pool: &AnyPool,
    email: &str,
    password: &str,
    session_ttl_hours: u64,
) -> Result<Session, CoreError> {
    if password.is_empty() || password.len() > MAX_LOGIN_PASSWORD_BYTES {
        return Err(CoreError::Authentication);
    }

    let email = normalize_email(email).map_err(|_| CoreError::Authentication)?;
    let admin = sqlx::query_as::<_, AdminWithPassword>(
        "SELECT id, password_hash FROM admins WHERE email = $1",
    )
    .bind(&email)
    .fetch_optional(pool)
    .await?
    .ok_or(CoreError::Authentication)?;

    if !verify_password(password, &admin.password_hash) {
        return Err(CoreError::Authentication);
    }

    let now = now_timestamp();
    sqlx::query("DELETE FROM admin_sessions WHERE expires_at <= $1")
        .bind(&now)
        .execute(pool)
        .await?;

    let session_id = Uuid::new_v4().to_string();
    let (token, token_hash) = generate_session_token();
    let expires_at = (Utc::now() + Duration::hours(session_ttl_hours as i64))
        .to_rfc3339_opts(SecondsFormat::Millis, true);

    sqlx::query(
        "INSERT INTO admin_sessions (id, admin_id, token_hash, expires_at, created_at)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(&session_id)
    .bind(&admin.id)
    .bind(&token_hash)
    .bind(&expires_at)
    .bind(&now)
    .execute(pool)
    .await?;

    Ok(Session { token, expires_at })
}

pub async fn authenticate_admin(pool: &AnyPool, token: &str) -> Result<Admin, CoreError> {
    if token.is_empty() {
        return Err(CoreError::Authentication);
    }

    let token_hash = hash_token(token);
    let now = now_timestamp();

    sqlx::query_as::<_, Admin>(
        "SELECT a.id, a.email, a.created_at
         FROM admin_sessions s
         JOIN admins a ON a.id = s.admin_id
         WHERE s.token_hash = $1 AND s.expires_at > $2",
    )
    .bind(token_hash)
    .bind(now)
    .fetch_optional(pool)
    .await?
    .ok_or(CoreError::Authentication)
}

pub async fn logout_admin(pool: &AnyPool, token: &str) -> Result<(), CoreError> {
    if token.is_empty() {
        return Ok(());
    }

    sqlx::query("DELETE FROM admin_sessions WHERE token_hash = $1")
        .bind(hash_token(token))
        .execute(pool)
        .await?;

    Ok(())
}

#[derive(FromRow)]
struct AdminSessionRow {
    id: String,
    token_hash: String,
    created_at: String,
    expires_at: String,
}

pub async fn list_admin_sessions(
    pool: &AnyPool,
    admin_id: &str,
    current_token: &str,
) -> Result<Vec<AdminSessionInfo>, CoreError> {
    let current_hash = hash_token(current_token);
    let now = now_timestamp();
    let rows = sqlx::query_as::<_, AdminSessionRow>(
        "SELECT id, token_hash, created_at, expires_at
         FROM admin_sessions
         WHERE admin_id = $1 AND expires_at > $2
         ORDER BY created_at DESC",
    )
    .bind(admin_id)
    .bind(&now)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| AdminSessionInfo {
            id: row.id,
            created_at: row.created_at,
            expires_at: row.expires_at,
            current: row.token_hash == current_hash,
        })
        .collect())
}

pub async fn revoke_admin_session(
    pool: &AnyPool,
    admin_id: &str,
    session_id: &str,
) -> Result<(), CoreError> {
    let result = sqlx::query("DELETE FROM admin_sessions WHERE id = $1 AND admin_id = $2")
        .bind(session_id)
        .bind(admin_id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(CoreError::NotFound("session".to_string()));
    }
    Ok(())
}

pub async fn change_admin_password(
    pool: &AnyPool,
    admin_id: &str,
    current_password: &str,
    new_password: &str,
    current_token: &str,
) -> Result<(), CoreError> {
    if current_password.is_empty() || current_password.len() > MAX_LOGIN_PASSWORD_BYTES {
        return Err(CoreError::Authentication);
    }

    let current = sqlx::query_as::<_, AdminWithPassword>(
        "SELECT id, password_hash FROM admins WHERE id = $1",
    )
    .bind(admin_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| CoreError::NotFound("administrator".to_string()))?;
    if !verify_password(current_password, &current.password_hash) {
        return Err(CoreError::Authentication);
    }

    validate_password(new_password)?;
    let new_hash = hash_password(new_password)?;
    let current_hash = hash_token(current_token);

    let mut transaction = pool.begin().await?;
    sqlx::query("UPDATE admins SET password_hash = $1 WHERE id = $2")
        .bind(&new_hash)
        .bind(admin_id)
        .execute(&mut *transaction)
        .await?;
    sqlx::query(
        "DELETE FROM admin_sessions
         WHERE admin_id = $1 AND token_hash <> $2",
    )
    .bind(admin_id)
    .bind(&current_hash)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(())
}

pub async fn create_domain(pool: &AnyPool, name: &str) -> Result<Domain, CoreError> {
    let name = normalize_domain(name)?;
    let id = Uuid::new_v4().to_string();
    let created_at = now_timestamp();

    sqlx::query("INSERT INTO domains (id, name, created_at) VALUES ($1, $2, $3)")
        .bind(&id)
        .bind(&name)
        .bind(&created_at)
        .execute(pool)
        .await
        .map_err(|error| map_unique_violation(error, "domain already exists"))?;

    fetch_domain_by_id(pool, &id).await
}

async fn fetch_domain_by_id(pool: &AnyPool, id: &str) -> Result<Domain, CoreError> {
    sqlx::query_as::<_, Domain>(
        "SELECT id, name, created_at, retention_trash_days, retention_spam_days
         FROM domains WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .map_err(|error| match error {
        sqlx::Error::RowNotFound => CoreError::NotFound("domain".to_string()),
        other => CoreError::Database(other),
    })
}

async fn fetch_domain_by_name(pool: &AnyPool, name: &str) -> Result<Domain, CoreError> {
    sqlx::query_as::<_, Domain>(
        "SELECT id, name, created_at, retention_trash_days, retention_spam_days
         FROM domains WHERE name = $1",
    )
    .bind(name)
    .fetch_one(pool)
    .await
    .map_err(|error| match error {
        sqlx::Error::RowNotFound => CoreError::NotFound("domain".to_string()),
        other => CoreError::Database(other),
    })
}

pub async fn list_domains(pool: &AnyPool) -> Result<Vec<Domain>, CoreError> {
    Ok(sqlx::query_as::<_, Domain>(
        "SELECT id, name, created_at, retention_trash_days, retention_spam_days
             FROM domains ORDER BY name",
    )
    .fetch_all(pool)
    .await?)
}

fn validate_retention_days(days: Option<i64>) -> Result<(), CoreError> {
    if let Some(days) = days
        && !(0..=3650).contains(&days)
    {
        return Err(CoreError::Validation(
            "retention days must be between 0 and 3650".to_string(),
        ));
    }
    Ok(())
}

pub async fn set_domain_retention(
    pool: &AnyPool,
    domain: &str,
    trash_days: Option<i64>,
    spam_days: Option<i64>,
) -> Result<Domain, CoreError> {
    let domain = normalize_domain(domain)?;
    validate_retention_days(trash_days)?;
    validate_retention_days(spam_days)?;

    let result = sqlx::query(
        "UPDATE domains
         SET retention_trash_days = $1, retention_spam_days = $2
         WHERE name = $3",
    )
    .bind(trash_days)
    .bind(spam_days)
    .bind(&domain)
    .execute(pool)
    .await?;
    if result.rows_affected() == 0 {
        return Err(CoreError::NotFound("domain".to_string()));
    }

    fetch_domain_by_name(pool, &domain).await
}

pub async fn set_mailbox_retention(
    pool: &AnyPool,
    id: &str,
    trash_days: Option<i64>,
    spam_days: Option<i64>,
) -> Result<Mailbox, CoreError> {
    validate_retention_days(trash_days)?;
    validate_retention_days(spam_days)?;

    let result = sqlx::query(
        "UPDATE mailboxes
         SET retention_trash_days = $1, retention_spam_days = $2
         WHERE id = $3",
    )
    .bind(trash_days)
    .bind(spam_days)
    .bind(id)
    .execute(pool)
    .await?;
    if result.rows_affected() == 0 {
        return Err(CoreError::NotFound("mailbox".to_string()));
    }

    fetch_mailbox_by_id(pool, id).await
}

pub async fn create_mailbox(
    pool: &AnyPool,
    domain: &str,
    local_part: &str,
    password: &str,
    display_name: Option<&str>,
    quota_bytes: Option<i64>,
) -> Result<Mailbox, CoreError> {
    let domain = normalize_domain(domain)?;
    let local_part = normalize_local_part(local_part)?;
    validate_password(password)?;
    let display_name = normalize_display_name(display_name)?;

    if quota_bytes.is_some_and(|value| value <= 0) {
        return Err(CoreError::Validation(
            "quota must be greater than zero when specified".to_string(),
        ));
    }

    let domain_id = sqlx::query_scalar::<_, String>("SELECT id FROM domains WHERE name = $1")
        .bind(&domain)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::NotFound("domain".to_string()))?;

    let password_hash = hash_password(password)?;

    let mut transaction = pool.begin().await?;
    let id = create_mailbox_in_transaction(
        &mut transaction,
        &domain_id,
        &local_part,
        &password_hash,
        display_name.as_deref(),
        quota_bytes,
    )
    .await?;
    transaction.commit().await?;

    fetch_mailbox_by_id(pool, &id).await
}

pub(crate) async fn create_mailbox_in_transaction(
    transaction: &mut Transaction<'_, Any>,
    domain_id: &str,
    local_part: &str,
    password_hash: &str,
    display_name: Option<&str>,
    quota_bytes: Option<i64>,
) -> Result<String, CoreError> {
    let id = Uuid::new_v4().to_string();
    let created_at = now_timestamp();

    sqlx::query(
        "INSERT INTO mailboxes
         (id, domain_id, local_part, display_name, password_hash, quota_bytes, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(&id)
    .bind(domain_id)
    .bind(local_part)
    .bind(display_name)
    .bind(password_hash)
    .bind(quota_bytes)
    .bind(&created_at)
    .execute(&mut **transaction)
    .await
    .map_err(|error| map_unique_violation(error, "mailbox already exists"))?;

    crate::mailstore::create_default_folders(transaction, &id).await?;
    Ok(id)
}

pub async fn update_mailbox(
    pool: &AnyPool,
    id: &str,
    display_name: Option<&str>,
    quota_bytes: Option<i64>,
    active: bool,
) -> Result<Mailbox, CoreError> {
    let display_name = normalize_display_name(display_name)?;
    if quota_bytes.is_some_and(|value| value <= 0) {
        return Err(CoreError::Validation(
            "quota must be greater than zero when specified".to_string(),
        ));
    }

    let result = sqlx::query(
        "UPDATE mailboxes
         SET display_name = $1, quota_bytes = $2, active = $3
         WHERE id = $4",
    )
    .bind(display_name)
    .bind(quota_bytes)
    .bind(active)
    .bind(id)
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(CoreError::NotFound("mailbox".to_string()));
    }

    fetch_mailbox_by_id(pool, id).await
}

pub async fn set_mailbox_password(
    pool: &AnyPool,
    id: &str,
    password: &str,
) -> Result<(), CoreError> {
    validate_password(password)?;
    let password_hash = hash_password(password)?;
    let result = sqlx::query("UPDATE mailboxes SET password_hash = $1 WHERE id = $2")
        .bind(password_hash)
        .bind(id)
        .execute(pool)
        .await?;

    if result.rows_affected() == 0 {
        return Err(CoreError::NotFound("mailbox".to_string()));
    }

    Ok(())
}

pub async fn domain_exists(pool: &AnyPool, domain: &str) -> Result<bool, CoreError> {
    let domain = normalize_domain(domain)?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM domains WHERE name = $1")
        .bind(domain)
        .fetch_one(pool)
        .await?;
    Ok(count > 0)
}

pub async fn find_active_mailbox_by_email(
    pool: &AnyPool,
    email: &str,
) -> Result<Option<Mailbox>, CoreError> {
    let email = normalize_email(email)?;
    let (local_part, domain) = email
        .rsplit_once('@')
        .expect("normalized email always contains @");

    let mailbox_id = sqlx::query_scalar::<_, String>(
        "SELECT m.id
         FROM mailboxes m
         JOIN domains d ON d.id = m.domain_id
         WHERE m.local_part = $1 AND d.name = $2 AND m.active = 1",
    )
    .bind(local_part)
    .bind(domain)
    .fetch_optional(pool)
    .await?;

    match mailbox_id {
        Some(id) => fetch_mailbox_by_id(pool, &id).await.map(Some),
        None => Ok(None),
    }
}

pub async fn authenticate_mailbox(
    pool: &AnyPool,
    email: &str,
    password: &str,
) -> Result<Option<Mailbox>, CoreError> {
    if password.is_empty() || password.len() > MAX_LOGIN_PASSWORD_BYTES {
        return Ok(None);
    }

    let email = normalize_email(email).map_err(|_| CoreError::Authentication)?;
    let (local_part, domain) = email
        .rsplit_once('@')
        .expect("normalized email always contains @");

    let mailbox = sqlx::query_as::<_, MailboxWithPassword>(
        "SELECT m.id, m.password_hash
         FROM mailboxes m
         JOIN domains d ON d.id = m.domain_id
         WHERE m.local_part = $1 AND d.name = $2 AND m.active = 1",
    )
    .bind(local_part)
    .bind(domain)
    .fetch_optional(pool)
    .await?;

    let Some(mailbox) = mailbox else {
        return Ok(None);
    };

    if !verify_password(password, &mailbox.password_hash)
        && !crate::app_passwords::verify_app_password(pool, &mailbox.id, password).await?
    {
        return Ok(None);
    }

    if let Err(error) = sqlx::query("UPDATE mailboxes SET last_login_at = $1 WHERE id = $2")
        .bind(now_timestamp())
        .bind(&mailbox.id)
        .execute(pool)
        .await
    {
        tracing::warn!(
            mailbox_id = %mailbox.id,
            error = %error,
            "failed to record mailbox last login"
        );
    }

    fetch_mailbox_by_id(pool, &mailbox.id).await.map(Some)
}

pub(crate) async fn fetch_mailbox_by_id(pool: &AnyPool, id: &str) -> Result<Mailbox, CoreError> {
    let row = sqlx::query_as::<_, MailboxRow>(
        "SELECT m.id, m.domain_id, d.name AS domain, m.local_part, m.display_name,
                m.quota_bytes, m.active, m.last_login_at, m.created_at,
                m.retention_trash_days, m.retention_spam_days,
                CAST(COALESCE((
                    SELECT SUM(msg.size_bytes)
                    FROM messages msg
                    WHERE msg.mailbox_id = m.id
                ), 0) AS BIGINT) AS storage_bytes
         FROM mailboxes m
         JOIN domains d ON d.id = m.domain_id
         WHERE m.id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .map_err(|error| match error {
        sqlx::Error::RowNotFound => CoreError::NotFound("mailbox".to_string()),
        other => CoreError::Database(other),
    })?;

    Ok(row.into())
}

pub async fn list_mailboxes(pool: &AnyPool) -> Result<Vec<Mailbox>, CoreError> {
    let rows = sqlx::query_as::<_, MailboxRow>(
        "SELECT m.id, m.domain_id, d.name AS domain, m.local_part, m.display_name,
                m.quota_bytes, m.active, m.last_login_at, m.created_at,
                m.retention_trash_days, m.retention_spam_days,
                CAST(COALESCE((
                    SELECT SUM(msg.size_bytes)
                    FROM messages msg
                    WHERE msg.mailbox_id = m.id
                ), 0) AS BIGINT) AS storage_bytes
         FROM mailboxes m
         JOIN domains d ON d.id = m.domain_id
         ORDER BY d.name, m.local_part",
    )
    .fetch_all(pool)
    .await?;

    Ok(rows.into_iter().map(Mailbox::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADMIN_PASSWORD: &str = "correct horse battery staple";
    const MAILBOX_PASSWORD: &str = "another long mailbox password";

    async fn test_pool() -> (tempfile::TempDir, AnyPool) {
        let directory = tempfile::tempdir().unwrap();
        let config = crate::config::Config {
            data_dir: directory.path().to_path_buf(),
            ..Default::default()
        };
        let pool = crate::db::connect(&config).await.unwrap();
        (directory, pool)
    }

    #[tokio::test]
    async fn setup_can_only_create_the_first_admin() {
        let (_directory, pool) = test_pool().await;

        assert!(setup_required(&pool).await.unwrap());
        let admin = create_first_admin(&pool, "Admin@Example.Test", ADMIN_PASSWORD)
            .await
            .unwrap();
        assert_eq!(admin.email, "admin@example.test");
        assert!(!setup_required(&pool).await.unwrap());

        let error = create_first_admin(&pool, "second@example.test", ADMIN_PASSWORD)
            .await
            .unwrap_err();
        assert!(matches!(error, CoreError::SetupCompleted));

        pool.close().await;
    }

    #[tokio::test]
    async fn login_session_authentication_and_logout() {
        let (_directory, pool) = test_pool().await;
        create_first_admin(&pool, "admin@example.test", ADMIN_PASSWORD)
            .await
            .unwrap();

        let session = login_admin(&pool, "admin@example.test", ADMIN_PASSWORD, 12)
            .await
            .unwrap();
        let admin = authenticate_admin(&pool, &session.token).await.unwrap();
        assert_eq!(admin.email, "admin@example.test");

        logout_admin(&pool, &session.token).await.unwrap();
        let error = authenticate_admin(&pool, &session.token).await.unwrap_err();
        assert!(matches!(error, CoreError::Authentication));

        pool.close().await;
    }

    #[tokio::test]
    async fn login_rejects_wrong_credentials() {
        let (_directory, pool) = test_pool().await;
        create_first_admin(&pool, "admin@example.test", ADMIN_PASSWORD)
            .await
            .unwrap();

        assert!(matches!(
            login_admin(&pool, "admin@example.test", "wrong-password", 12).await,
            Err(CoreError::Authentication)
        ));
        assert!(matches!(
            login_admin(&pool, "missing@example.test", ADMIN_PASSWORD, 12).await,
            Err(CoreError::Authentication)
        ));

        pool.close().await;
    }

    #[tokio::test]
    async fn domains_and_mailboxes_are_normalized_and_unique() {
        let (_directory, pool) = test_pool().await;
        create_first_admin(&pool, "admin@example.test", ADMIN_PASSWORD)
            .await
            .unwrap();

        let domain = create_domain(&pool, "Example.TEST.").await.unwrap();
        assert_eq!(domain.name, "example.test");
        assert!(matches!(
            create_domain(&pool, "example.test").await,
            Err(CoreError::Conflict(_))
        ));

        let mailbox = create_mailbox(
            &pool,
            "example.test",
            "Sales.Team",
            MAILBOX_PASSWORD,
            Some(" Sales Team "),
            Some(1024 * 1024),
        )
        .await
        .unwrap();
        assert_eq!(mailbox.email, "sales.team@example.test");
        assert_eq!(mailbox.display_name.as_deref(), Some("Sales Team"));
        assert!(mailbox.active);

        assert!(matches!(
            create_mailbox(
                &pool,
                "example.test",
                "sales.team",
                MAILBOX_PASSWORD,
                None,
                None,
            )
            .await,
            Err(CoreError::Conflict(_))
        ));

        assert_eq!(list_domains(&pool).await.unwrap().len(), 1);
        assert_eq!(list_mailboxes(&pool).await.unwrap().len(), 1);

        pool.close().await;
    }

    #[tokio::test]
    async fn mailbox_settings_and_password_can_be_updated() {
        let (_directory, pool) = test_pool().await;
        create_first_admin(&pool, "admin@example.test", ADMIN_PASSWORD)
            .await
            .unwrap();
        create_domain(&pool, "example.test").await.unwrap();
        let mailbox = create_mailbox(&pool, "example.test", "sales", MAILBOX_PASSWORD, None, None)
            .await
            .unwrap();

        let updated = update_mailbox(
            &pool,
            &mailbox.id,
            Some("Sales Team"),
            Some(512 * 1024 * 1024),
            false,
        )
        .await
        .unwrap();
        assert_eq!(updated.display_name.as_deref(), Some("Sales Team"));
        assert_eq!(updated.quota_bytes, Some(512 * 1024 * 1024));
        assert!(!updated.active);
        assert!(
            authenticate_mailbox(&pool, "sales@example.test", MAILBOX_PASSWORD)
                .await
                .unwrap()
                .is_none()
        );

        set_mailbox_password(&pool, &mailbox.id, "a different long password")
            .await
            .unwrap();
        let updated = update_mailbox(&pool, &mailbox.id, Some("Sales Team"), None, true)
            .await
            .unwrap();
        assert!(updated.active);
        assert_eq!(updated.quota_bytes, None);
        assert!(
            authenticate_mailbox(&pool, "sales@example.test", MAILBOX_PASSWORD)
                .await
                .unwrap()
                .is_none()
        );
        let authenticated =
            authenticate_mailbox(&pool, "sales@example.test", "a different long password")
                .await
                .unwrap()
                .unwrap();
        assert_eq!(authenticated.id, mailbox.id);
        assert!(authenticated.last_login_at.is_some());
        assert_eq!(authenticated.storage_bytes, 0);

        pool.close().await;
    }
}
