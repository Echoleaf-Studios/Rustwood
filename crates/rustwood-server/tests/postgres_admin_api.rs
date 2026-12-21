use std::{env, time::Duration};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{
        Request, StatusCode,
        header::{AUTHORIZATION, CONTENT_TYPE},
    },
};
use rustwood_core::{
    config::{Config, DatabaseConfig, DatabaseDriver},
    db,
    mailstore::{FLAG_DELETED, FLAG_SEEN, MessageStore},
    queue::DeliveryQueue,
    rate_limit::AuthLimiter,
};
use rustwood_server::{AppState, router};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use tempfile::TempDir;
use tower::ServiceExt;
use url::Url;
use uuid::Uuid;

const ADMIN_EMAIL: &str = "postgres-admin@example.test";
const ADMIN_PASSWORD: &str = "correct horse battery staple";
const MAILBOX_PASSWORD: &str = "another long mailbox password";

struct TestApp {
    _directory: TempDir,
    app: Router,
    pool: sqlx::AnyPool,
}

async fn test_app(database_url: &str) -> TestApp {
    let directory = tempfile::tempdir().unwrap();
    let config = Config {
        data_dir: directory.path().to_path_buf(),
        database: DatabaseConfig {
            driver: DatabaseDriver::Postgres,
            path: None,
            url: Some(database_url.to_string()),
        },
        ..Config::default()
    };

    let pool = db::connect(&config).await.unwrap();
    let app = router(AppState {
        pool: pool.clone(),
        config,
        auth_limiter: AuthLimiter::default(),
    });

    TestApp {
        _directory: directory,
        app,
        pool,
    }
}

async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);

    if let Some(token) = token {
        builder = builder.header(AUTHORIZATION, format!("Bearer {token}"));
    }

    let request_body = match body {
        Some(value) => {
            builder = builder.header(CONTENT_TYPE, "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };

    let response = app
        .clone()
        .oneshot(builder.body(request_body).unwrap())
        .await
        .unwrap();

    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };

    (status, body)
}

#[tokio::test]
async fn postgres_admin_api_flow() {
    let admin_url = match env::var("RUSTWOOD_TEST_POSTGRES_URL")
        .or_else(|_| env::var("MAILCORE_TEST_POSTGRES_URL"))
    {
        Ok(url) if !url.trim().is_empty() => url,
        _ => {
            eprintln!("skipping PostgreSQL test: RUSTWOOD_TEST_POSTGRES_URL is not set");
            return;
        }
    };

    let admin_url = Url::parse(&admin_url).expect("valid PostgreSQL test URL");
    let database_name = format!("rustwood_test_{}", Uuid::new_v4().simple());

    let admin_pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(admin_url.as_str())
        .await
        .expect("connect to PostgreSQL maintenance database");

    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE DATABASE \"{database_name}\""
    )))
    .execute(&admin_pool)
    .await
    .expect("create temporary PostgreSQL test database");

    let mut test_url = admin_url.clone();
    test_url.set_path(&format!("/{database_name}"));

    let test_app = test_app(test_url.as_str()).await;

    let (status, body) = call(&test_app.app, "GET", "/api/v1/setup/status", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["setup_required"], true);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/setup",
        None,
        Some(json!({
            "email": ADMIN_EMAIL,
            "password": ADMIN_PASSWORD
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["email"], ADMIN_EMAIL);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({
            "email": ADMIN_EMAIL,
            "password": ADMIN_PASSWORD
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token = body["token"].as_str().unwrap().to_string();

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains",
        Some(&token),
        Some(json!({ "name": "example.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["name"], "example.test");

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains",
        Some(&token),
        Some(json!({ "name": "example.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "conflict");

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/example.test/mailboxes",
        Some(&token),
        Some(json!({
            "local_part": "sales",
            "password": MAILBOX_PASSWORD,
            "quota_mb": 1024
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["email"], "sales@example.test");
    assert_eq!(body["quota_bytes"], 1024 * 1024 * 1024);
    let mailbox_id = body["id"].as_str().unwrap().to_string();

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/invites",
        Some(&token),
        Some(json!({
            "domain": "example.test",
            "quota_mb": 64,
            "expires_in_hours": 24
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let invite_token = body["token"].as_str().unwrap().to_string();

    let (status, body) = call(
        &test_app.app,
        "POST",
        &format!("/api/v1/registration/invites/{invite_token}/accept"),
        None,
        Some(json!({
            "local_part": "invited",
            "password": MAILBOX_PASSWORD
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["email"], "invited@example.test");
    assert_eq!(body["quota_bytes"], 64 * 1024 * 1024);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/aliases",
        Some(&token),
        Some(json!({
            "domain": "example.test",
            "local_part": "info",
            "target_mailbox_id": mailbox_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["target"], "sales@example.test");

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/forwarding",
        Some(&token),
        Some(json!({
            "mailbox_id": mailbox_id,
            "target_email": "archive@external.test",
            "keep_copy": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = call(
        &test_app.app,
        "PUT",
        "/api/v1/domains/example.test/catch-all",
        Some(&token),
        Some(json!({ "mailbox_id": mailbox_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["mailbox_email"], "sales@example.test");

    let (status, body) = call(&test_app.app, "GET", "/api/v1/routing", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["aliases"].as_array().unwrap().len(), 1);
    assert_eq!(body["forwarding"].as_array().unwrap().len(), 1);
    assert_eq!(body["catch_alls"][0]["mailbox_email"], "sales@example.test");

    let generated = rustwood_core::dkim::generate_dkim_key(&test_app.pool, "example.test")
        .await
        .unwrap();
    assert_eq!(
        rustwood_core::dkim::get_dkim_key(&test_app.pool, "example.test")
            .await
            .unwrap()
            .unwrap()
            .selector,
        generated.selector
    );

    let store = MessageStore::new(test_app.pool.clone(), test_app._directory.path());
    assert_eq!(store.initialize_missing_folders().await.unwrap(), 0);
    let folders = store.list_folders(&mailbox_id).await.unwrap();
    assert_eq!(folders.len(), 6);
    assert_eq!(
        store
            .list_subscribed_folders(&mailbox_id)
            .await
            .unwrap()
            .len(),
        6
    );
    let inbox = folders
        .iter()
        .find(|folder| folder.name == "INBOX")
        .expect("default INBOX folder");

    let message = store
        .append_message(
            &mailbox_id,
            &inbox.id,
            b"Subject: postgres storage\r\n\r\nbody",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(message.uid, 1);

    let flags = store
        .add_flags(&message.id, &[FLAG_SEEN.to_string()])
        .await
        .unwrap();
    assert_eq!(flags, vec![FLAG_SEEN.to_string()]);

    let fetched = store
        .get_message(&mailbox_id, &inbox.id, message.uid)
        .await
        .unwrap();
    assert_eq!(fetched.flags, flags);

    store
        .add_flags(&message.id, &[FLAG_DELETED.to_string()])
        .await
        .unwrap();
    assert_eq!(
        store.expunge_deleted(&mailbox_id, &inbox.id).await.unwrap(),
        vec![message.uid]
    );
    assert!(!test_app._directory.path().join(&message.blob_path).exists());

    let queue = DeliveryQueue::new(test_app.pool.clone(), test_app._directory.path());
    queue
        .enqueue(
            Some(&mailbox_id),
            "sales@example.test",
            b"Subject: postgres queue\r\n\r\nqueued body",
            &["recipient@remote.test".to_string()],
        )
        .await
        .unwrap();
    let claimed = queue
        .claim_next(Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claimed.recipient, "recipient@remote.test");
    queue.mark_delivered(&claimed.recipient_id).await.unwrap();
    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM queue_messages")
        .fetch_one(&test_app.pool)
        .await
        .unwrap();
    assert_eq!(remaining, 0);

    let (status, body) = call(
        &test_app.app,
        "GET",
        "/api/v1/mailboxes",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mailboxes = body.as_array().unwrap();
    assert_eq!(mailboxes.len(), 2);
    assert!(
        mailboxes
            .iter()
            .any(|mailbox| mailbox["email"] == "invited@example.test")
    );

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/auth/logout",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    test_app.pool.close().await;

    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE \"{database_name}\" WITH (FORCE)"
    )))
    .execute(&admin_pool)
    .await
    .expect("drop temporary PostgreSQL test database");

    admin_pool.close().await;
}
