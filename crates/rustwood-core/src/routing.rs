use chrono::{SecondsFormat, Utc};
use sqlx::{AnyPool, FromRow};
use uuid::Uuid;

use crate::{
    db::map_unique_violation,
    error::CoreError,
    models::{Alias, CatchAll, ForwardingRule, RoutingSnapshot},
    validation::{normalize_domain, normalize_email, normalize_local_part},
};

#[derive(Debug, Clone)]
pub struct RouteMailbox {
    pub id: String,
    pub email: String,
}

#[derive(Debug, Clone)]
pub struct LocalRoute {
    pub mailboxes: Vec<RouteMailbox>,
    pub forward_targets: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum RecipientRoute {
    Local(LocalRoute),
    Remote,
    UnroutableLocal,
}

#[derive(FromRow)]
struct DomainRouteRow {
    id: String,
    catch_all_mailbox_id: Option<String>,
}

#[derive(FromRow)]
struct AliasTargetRow {
    target_mailbox_id: Option<String>,
    target_email: Option<String>,
}

#[derive(FromRow)]
struct RouteMailboxRow {
    id: String,
    local_part: String,
    domain: String,
    active: i64,
}

#[derive(FromRow)]
struct ForwardingTargetRow {
    target_email: String,
    keep_copy: i64,
}

#[derive(FromRow)]
struct AliasRow {
    id: String,
    domain: String,
    local_part: String,
    target_mailbox_id: Option<String>,
    target_mailbox_email: Option<String>,
    target_email: Option<String>,
    created_at: String,
}

#[derive(FromRow)]
struct ForwardingRow {
    id: String,
    mailbox_id: String,
    mailbox_email: String,
    target_email: String,
    keep_copy: i64,
    created_at: String,
}

#[derive(FromRow)]
struct CatchAllRow {
    domain: String,
    mailbox_id: Option<String>,
    mailbox_email: Option<String>,
}

fn now_timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn email_domain(email: &str) -> &str {
    email
        .rsplit_once('@')
        .map(|(_, domain)| domain)
        .unwrap_or_default()
}

async fn is_hosted_domain(pool: &AnyPool, domain: &str) -> Result<bool, CoreError> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM domains WHERE name = $1")
        .bind(domain)
        .fetch_one(pool)
        .await?;
    Ok(count > 0)
}

pub async fn resolve_recipient(pool: &AnyPool, address: &str) -> Result<RecipientRoute, CoreError> {
    let address = normalize_email(address)?;
    let (local_part, domain) = address
        .rsplit_once('@')
        .expect("normalized email always contains @");

    let domain_row = sqlx::query_as::<_, DomainRouteRow>(
        "SELECT id, catch_all_mailbox_id FROM domains WHERE name = $1",
    )
    .bind(domain)
    .fetch_optional(pool)
    .await?;

    let Some(domain_row) = domain_row else {
        return Ok(RecipientRoute::Remote);
    };

    let alias = sqlx::query_as::<_, AliasTargetRow>(
        "SELECT target_mailbox_id, target_email
         FROM aliases
         WHERE domain_id = $1 AND local_part = $2",
    )
    .bind(&domain_row.id)
    .bind(local_part)
    .fetch_optional(pool)
    .await?;

    if let Some(alias) = alias {
        if let Some(target_mailbox_id) = alias.target_mailbox_id {
            return route_mailbox_by_id(pool, &target_mailbox_id).await;
        }
        if let Some(target_email) = alias.target_email {
            if is_hosted_domain(pool, email_domain(&target_email)).await? {
                return Ok(RecipientRoute::UnroutableLocal);
            }
            return Ok(RecipientRoute::Local(LocalRoute {
                mailboxes: Vec::new(),
                forward_targets: vec![target_email],
            }));
        }
        return Ok(RecipientRoute::UnroutableLocal);
    }

    let mailbox = sqlx::query_as::<_, RouteMailboxRow>(
        "SELECT m.id, m.local_part, d.name AS domain, m.active
         FROM mailboxes m
         JOIN domains d ON d.id = m.domain_id
         WHERE m.domain_id = $1 AND m.local_part = $2",
    )
    .bind(&domain_row.id)
    .bind(local_part)
    .fetch_optional(pool)
    .await?;

    if let Some(mailbox) = mailbox {
        return route_mailbox_row(pool, mailbox).await;
    }

    if let Some(catch_all_mailbox_id) = domain_row.catch_all_mailbox_id {
        return route_mailbox_by_id(pool, &catch_all_mailbox_id).await;
    }

    Ok(RecipientRoute::UnroutableLocal)
}

async fn route_mailbox_by_id(
    pool: &AnyPool,
    mailbox_id: &str,
) -> Result<RecipientRoute, CoreError> {
    let mailbox = sqlx::query_as::<_, RouteMailboxRow>(
        "SELECT m.id, m.local_part, d.name AS domain, m.active
         FROM mailboxes m
         JOIN domains d ON d.id = m.domain_id
         WHERE m.id = $1",
    )
    .bind(mailbox_id)
    .fetch_optional(pool)
    .await?;

    match mailbox {
        Some(mailbox) => route_mailbox_row(pool, mailbox).await,
        None => Ok(RecipientRoute::UnroutableLocal),
    }
}

async fn route_mailbox_row(
    pool: &AnyPool,
    mailbox: RouteMailboxRow,
) -> Result<RecipientRoute, CoreError> {
    if mailbox.active == 0 {
        return Ok(RecipientRoute::UnroutableLocal);
    }

    let rules = sqlx::query_as::<_, ForwardingTargetRow>(
        "SELECT target_email, keep_copy
         FROM forwarding_rules
         WHERE mailbox_id = $1
         ORDER BY target_email",
    )
    .bind(&mailbox.id)
    .fetch_all(pool)
    .await?;

    let forward_targets = rules
        .iter()
        .map(|rule| rule.target_email.clone())
        .collect::<Vec<_>>();
    let deliver_local = rules.is_empty() || rules.iter().any(|rule| rule.keep_copy != 0);
    let mailboxes = if deliver_local {
        vec![RouteMailbox {
            email: format!("{}@{}", mailbox.local_part, mailbox.domain),
            id: mailbox.id,
        }]
    } else {
        Vec::new()
    };

    Ok(RecipientRoute::Local(LocalRoute {
        mailboxes,
        forward_targets,
    }))
}

pub async fn list_aliases(pool: &AnyPool) -> Result<Vec<Alias>, CoreError> {
    let rows = sqlx::query_as::<_, AliasRow>(
        "SELECT a.id, d.name AS domain, a.local_part, a.target_mailbox_id,
                CASE
                    WHEN a.target_mailbox_id IS NOT NULL
                    THEN tm.local_part || '@' || td.name
                    ELSE NULL
                END AS target_mailbox_email,
                a.target_email, a.created_at
         FROM aliases a
         JOIN domains d ON d.id = a.domain_id
         LEFT JOIN mailboxes tm ON tm.id = a.target_mailbox_id
         LEFT JOIN domains td ON td.id = tm.domain_id
         ORDER BY d.name, a.local_part",
    )
    .fetch_all(pool)
    .await?;

    Ok(rows.into_iter().map(alias_from_row).collect())
}

async fn fetch_alias_by_id(pool: &AnyPool, id: &str) -> Result<Alias, CoreError> {
    let row = sqlx::query_as::<_, AliasRow>(
        "SELECT a.id, d.name AS domain, a.local_part, a.target_mailbox_id,
                CASE
                    WHEN a.target_mailbox_id IS NOT NULL
                    THEN tm.local_part || '@' || td.name
                    ELSE NULL
                END AS target_mailbox_email,
                a.target_email, a.created_at
         FROM aliases a
         JOIN domains d ON d.id = a.domain_id
         LEFT JOIN mailboxes tm ON tm.id = a.target_mailbox_id
         LEFT JOIN domains td ON td.id = tm.domain_id
         WHERE a.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| CoreError::NotFound("alias".to_string()))?;

    Ok(alias_from_row(row))
}

fn alias_from_row(row: AliasRow) -> Alias {
    let target_type = if row.target_mailbox_id.is_some() {
        "mailbox"
    } else {
        "external"
    };
    let target = row
        .target_mailbox_email
        .clone()
        .or_else(|| row.target_email.clone())
        .unwrap_or_default();
    Alias {
        address: format!("{}@{}", row.local_part, row.domain),
        id: row.id,
        domain: row.domain,
        local_part: row.local_part,
        target_type: target_type.to_string(),
        target,
        target_mailbox_id: row.target_mailbox_id,
        target_mailbox_email: row.target_mailbox_email,
        target_email: row.target_email,
        created_at: row.created_at,
    }
}

pub async fn create_alias(
    pool: &AnyPool,
    domain: &str,
    local_part: &str,
    target_mailbox_id: Option<&str>,
    target_email: Option<&str>,
) -> Result<Alias, CoreError> {
    let domain = normalize_domain(domain)?;
    let local_part = normalize_local_part(local_part)?;
    let domain_id = sqlx::query_scalar::<_, String>("SELECT id FROM domains WHERE name = $1")
        .bind(&domain)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::NotFound("domain".to_string()))?;

    let mailbox_exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM mailboxes WHERE domain_id = $1 AND local_part = $2",
    )
    .bind(&domain_id)
    .bind(&local_part)
    .fetch_one(pool)
    .await?;
    if mailbox_exists > 0 {
        return Err(CoreError::Conflict(
            "mailbox with this address already exists".to_string(),
        ));
    }

    let target_mailbox = target_mailbox_id
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let target_external = target_email
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let (target_mailbox_id, target_email) = match (target_mailbox, target_external) {
        (Some(mailbox_id), None) => {
            let active: Option<String> = sqlx::query_scalar(
                "SELECT m.id
                 FROM mailboxes m
                 JOIN domains d ON d.id = m.domain_id
                 WHERE m.id = $1 AND m.active = 1",
            )
            .bind(mailbox_id)
            .fetch_optional(pool)
            .await?;
            if active.is_none() {
                return Err(CoreError::Validation(
                    "target mailbox must exist and be active".to_string(),
                ));
            }
            (Some(mailbox_id.to_string()), None)
        }
        (None, Some(email)) => {
            let email = normalize_email(email)?;
            if is_hosted_domain(pool, email_domain(&email)).await? {
                return Err(CoreError::Validation(
                    "alias target must be external; use a mailbox target for local routing"
                        .to_string(),
                ));
            }
            (None, Some(email))
        }
        _ => {
            return Err(CoreError::Validation(
                "alias must target exactly one mailbox or one external email address".to_string(),
            ));
        }
    };

    let id = Uuid::new_v4().to_string();
    let created_at = now_timestamp();
    sqlx::query(
        "INSERT INTO aliases (id, domain_id, local_part, target_mailbox_id, target_email, created_at)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(&id)
    .bind(&domain_id)
    .bind(&local_part)
    .bind(&target_mailbox_id)
    .bind(&target_email)
    .bind(&created_at)
    .execute(pool)
    .await
    .map_err(|error| map_unique_violation(error, "alias already exists"))?;

    fetch_alias_by_id(pool, &id).await
}

pub async fn delete_alias(pool: &AnyPool, id: &str) -> Result<(), CoreError> {
    let result = sqlx::query("DELETE FROM aliases WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(CoreError::NotFound("alias".to_string()));
    }
    Ok(())
}

pub async fn list_forwarding_rules(pool: &AnyPool) -> Result<Vec<ForwardingRule>, CoreError> {
    let rows = sqlx::query_as::<_, ForwardingRow>(
        "SELECT f.id, f.mailbox_id,
                m.local_part || '@' || d.name AS mailbox_email,
                f.target_email, f.keep_copy, f.created_at
         FROM forwarding_rules f
         JOIN mailboxes m ON m.id = f.mailbox_id
         JOIN domains d ON d.id = m.domain_id
         ORDER BY d.name, m.local_part, f.target_email",
    )
    .fetch_all(pool)
    .await?;

    Ok(rows.into_iter().map(forwarding_from_row).collect())
}

async fn fetch_forwarding_by_id(pool: &AnyPool, id: &str) -> Result<ForwardingRule, CoreError> {
    let row = sqlx::query_as::<_, ForwardingRow>(
        "SELECT f.id, f.mailbox_id,
                m.local_part || '@' || d.name AS mailbox_email,
                f.target_email, f.keep_copy, f.created_at
         FROM forwarding_rules f
         JOIN mailboxes m ON m.id = f.mailbox_id
         JOIN domains d ON d.id = m.domain_id
         WHERE f.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| CoreError::NotFound("forwarding rule".to_string()))?;

    Ok(forwarding_from_row(row))
}

fn forwarding_from_row(row: ForwardingRow) -> ForwardingRule {
    ForwardingRule {
        id: row.id,
        mailbox_id: row.mailbox_id,
        mailbox_email: row.mailbox_email,
        target_email: row.target_email,
        keep_copy: row.keep_copy != 0,
        created_at: row.created_at,
    }
}

pub async fn create_forwarding_rule(
    pool: &AnyPool,
    mailbox_id: &str,
    target_email: &str,
    keep_copy: bool,
) -> Result<ForwardingRule, CoreError> {
    let mailbox_exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM mailboxes m
         JOIN domains d ON d.id = m.domain_id
         WHERE m.id = $1 AND m.active = 1",
    )
    .bind(mailbox_id)
    .fetch_one(pool)
    .await?;
    if mailbox_exists == 0 {
        return Err(CoreError::Validation(
            "forwarding mailbox must exist and be active".to_string(),
        ));
    }

    let target_email = normalize_email(target_email)?;
    if is_hosted_domain(pool, email_domain(&target_email)).await? {
        return Err(CoreError::Validation(
            "forwarding target must be external; use an alias for local destinations".to_string(),
        ));
    }

    let id = Uuid::new_v4().to_string();
    let created_at = now_timestamp();
    sqlx::query(
        "INSERT INTO forwarding_rules (id, mailbox_id, target_email, keep_copy, created_at)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(&id)
    .bind(mailbox_id)
    .bind(&target_email)
    .bind(i64::from(keep_copy))
    .bind(&created_at)
    .execute(pool)
    .await
    .map_err(|error| map_unique_violation(error, "forwarding rule already exists"))?;

    fetch_forwarding_by_id(pool, &id).await
}

pub async fn delete_forwarding_rule(pool: &AnyPool, id: &str) -> Result<(), CoreError> {
    let result = sqlx::query("DELETE FROM forwarding_rules WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(CoreError::NotFound("forwarding rule".to_string()));
    }
    Ok(())
}

pub async fn list_catch_alls(pool: &AnyPool) -> Result<Vec<CatchAll>, CoreError> {
    let rows = sqlx::query_as::<_, CatchAllRow>(
        "SELECT d.name AS domain, d.catch_all_mailbox_id AS mailbox_id,
                CASE
                    WHEN d.catch_all_mailbox_id IS NOT NULL
                    THEN m.local_part || '@' || md.name
                    ELSE NULL
                END AS mailbox_email
         FROM domains d
         LEFT JOIN mailboxes m ON m.id = d.catch_all_mailbox_id
         LEFT JOIN domains md ON md.id = m.domain_id
         ORDER BY d.name",
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| CatchAll {
            domain: row.domain,
            mailbox_id: row.mailbox_id,
            mailbox_email: row.mailbox_email,
        })
        .collect())
}

async fn fetch_catch_all_by_domain(pool: &AnyPool, domain: &str) -> Result<CatchAll, CoreError> {
    let row = sqlx::query_as::<_, CatchAllRow>(
        "SELECT d.name AS domain, d.catch_all_mailbox_id AS mailbox_id,
                CASE
                    WHEN d.catch_all_mailbox_id IS NOT NULL
                    THEN m.local_part || '@' || md.name
                    ELSE NULL
                END AS mailbox_email
         FROM domains d
         LEFT JOIN mailboxes m ON m.id = d.catch_all_mailbox_id
         LEFT JOIN domains md ON md.id = m.domain_id
         WHERE d.name = $1",
    )
    .bind(domain)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| CoreError::NotFound("domain".to_string()))?;

    Ok(CatchAll {
        domain: row.domain,
        mailbox_id: row.mailbox_id,
        mailbox_email: row.mailbox_email,
    })
}

pub async fn set_catch_all(
    pool: &AnyPool,
    domain: &str,
    mailbox_id: Option<&str>,
) -> Result<CatchAll, CoreError> {
    let domain = normalize_domain(domain)?;
    if let Some(mailbox_id) = mailbox_id.map(str::trim).filter(|value| !value.is_empty()) {
        let active: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)
             FROM mailboxes m
             JOIN domains d ON d.id = m.domain_id
             WHERE m.id = $1 AND m.active = 1",
        )
        .bind(mailbox_id)
        .fetch_one(pool)
        .await?;
        if active == 0 {
            return Err(CoreError::Validation(
                "catch-all mailbox must exist and be active".to_string(),
            ));
        }
    }

    let mailbox_id = mailbox_id.map(str::trim).filter(|value| !value.is_empty());
    let result = sqlx::query("UPDATE domains SET catch_all_mailbox_id = $1 WHERE name = $2")
        .bind(mailbox_id)
        .bind(&domain)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(CoreError::NotFound("domain".to_string()));
    }

    fetch_catch_all_by_domain(pool, &domain).await
}

pub async fn routing_snapshot(pool: &AnyPool) -> Result<RoutingSnapshot, CoreError> {
    Ok(RoutingSnapshot {
        aliases: list_aliases(pool).await?,
        forwarding: list_forwarding_rules(pool).await?,
        catch_alls: list_catch_alls(pool).await?,
    })
}

#[cfg(test)]
mod tests {
    use crate::{
        accounts,
        config::Config,
        db,
        error::CoreError,
        routing::{
            RecipientRoute, create_alias, create_forwarding_rule, delete_alias,
            delete_forwarding_rule, resolve_recipient, routing_snapshot, set_catch_all,
        },
    };

    const ADMIN_PASSWORD: &str = "correct horse battery staple";
    const MAILBOX_PASSWORD: &str = "another long mailbox password";

    async fn fixture() -> (
        tempfile::TempDir,
        sqlx::AnyPool,
        crate::models::Mailbox,
        crate::models::Mailbox,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let config = Config {
            data_dir: directory.path().to_path_buf(),
            ..Config::default()
        };
        let pool = db::connect(&config).await.unwrap();
        accounts::create_first_admin(&pool, "admin@example.test", ADMIN_PASSWORD)
            .await
            .unwrap();
        accounts::create_domain(&pool, "example.test")
            .await
            .unwrap();
        accounts::create_domain(&pool, "other.test").await.unwrap();
        let sales =
            accounts::create_mailbox(&pool, "example.test", "sales", MAILBOX_PASSWORD, None, None)
                .await
                .unwrap();
        let support = accounts::create_mailbox(
            &pool,
            "example.test",
            "support",
            MAILBOX_PASSWORD,
            None,
            None,
        )
        .await
        .unwrap();
        (directory, pool, sales, support)
    }

    fn local_mailbox_emails(route: RecipientRoute) -> Vec<String> {
        match route {
            RecipientRoute::Local(route) => route
                .mailboxes
                .into_iter()
                .map(|mailbox| mailbox.email)
                .collect(),
            RecipientRoute::Remote => vec!["<remote>".to_string()],
            RecipientRoute::UnroutableLocal => vec!["<unroutable>".to_string()],
        }
    }

    #[tokio::test]
    async fn aliases_catch_all_and_external_targets_resolve() {
        let (_directory, pool, sales, support) = fixture().await;

        let alias = create_alias(&pool, "example.test", "info", Some(&sales.id), None)
            .await
            .unwrap();
        assert_eq!(alias.address, "info@example.test");
        assert_eq!(alias.target, "sales@example.test");
        assert_eq!(alias.target_type, "mailbox");

        let route = resolve_recipient(&pool, "info@example.test").await.unwrap();
        assert_eq!(local_mailbox_emails(route), vec!["sales@example.test"]);

        let external = create_alias(
            &pool,
            "example.test",
            "partners",
            None,
            Some("partner@external.test"),
        )
        .await
        .unwrap();
        assert_eq!(external.target, "partner@external.test");
        let route = resolve_recipient(&pool, "partners@example.test")
            .await
            .unwrap();
        match route {
            RecipientRoute::Local(route) => {
                assert!(route.mailboxes.is_empty());
                assert_eq!(route.forward_targets, vec!["partner@external.test"]);
            }
            other => panic!("expected local external route, got {other:?}"),
        }

        let catch_all = set_catch_all(&pool, "example.test", Some(&support.id))
            .await
            .unwrap();
        assert_eq!(
            catch_all.mailbox_email.as_deref(),
            Some("support@example.test")
        );
        let route = resolve_recipient(&pool, "unknown@example.test")
            .await
            .unwrap();
        assert_eq!(local_mailbox_emails(route), vec!["support@example.test"]);

        assert!(matches!(
            resolve_recipient(&pool, "unknown@remote.test")
                .await
                .unwrap(),
            RecipientRoute::Remote
        ));

        let snapshot = routing_snapshot(&pool).await.unwrap();
        assert_eq!(snapshot.aliases.len(), 2);
        assert_eq!(snapshot.catch_alls.len(), 2);
        assert_eq!(
            snapshot
                .catch_alls
                .iter()
                .find(|item| item.domain == "example.test")
                .unwrap()
                .mailbox_email
                .as_deref(),
            Some("support@example.test")
        );

        delete_alias(&pool, &alias.id).await.unwrap();
        let route = resolve_recipient(&pool, "info@example.test").await.unwrap();
        assert_eq!(local_mailbox_emails(route), vec!["support@example.test"]);

        pool.close().await;
    }

    #[tokio::test]
    async fn forwarding_keep_copy_and_duplicate_checks_work() {
        let (_directory, pool, sales, _support) = fixture().await;

        let forwarded = create_forwarding_rule(&pool, &sales.id, "archive@external.test", true)
            .await
            .unwrap();
        assert!(forwarded.keep_copy);
        let route = resolve_recipient(&pool, "sales@example.test")
            .await
            .unwrap();
        match route {
            RecipientRoute::Local(route) => {
                assert_eq!(
                    route
                        .mailboxes
                        .iter()
                        .map(|mailbox| mailbox.email.as_str())
                        .collect::<Vec<_>>(),
                    vec!["sales@example.test"]
                );
                assert_eq!(route.forward_targets, vec!["archive@external.test"]);
            }
            other => panic!("expected local forwarding route, got {other:?}"),
        }

        create_forwarding_rule(&pool, &sales.id, "only@external.test", false)
            .await
            .unwrap();
        let route = resolve_recipient(&pool, "sales@example.test")
            .await
            .unwrap();
        match route {
            RecipientRoute::Local(route) => {
                assert_eq!(route.mailboxes.len(), 1);
                assert_eq!(
                    route.forward_targets,
                    vec!["archive@external.test", "only@external.test"]
                );
            }
            other => panic!("expected local forwarding route, got {other:?}"),
        }

        let duplicate =
            create_forwarding_rule(&pool, &sales.id, "archive@external.test", true).await;
        assert!(matches!(duplicate, Err(CoreError::Conflict(_))));

        let local_target =
            create_forwarding_rule(&pool, &sales.id, "support@example.test", true).await;
        assert!(matches!(local_target, Err(CoreError::Validation(_))));

        delete_forwarding_rule(&pool, &forwarded.id).await.unwrap();
        let route = resolve_recipient(&pool, "sales@example.test")
            .await
            .unwrap();
        match route {
            RecipientRoute::Local(route) => {
                assert_eq!(route.forward_targets, vec!["only@external.test"]);
            }
            other => panic!("expected local forwarding route, got {other:?}"),
        }

        pool.close().await;
    }
}
