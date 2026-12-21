use std::time::Duration;

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{
        Request, StatusCode,
        header::{AUTHORIZATION, CONTENT_TYPE},
    },
};
use rustwood_core::{
    accounts,
    config::{Config, HttpConfig},
    db, metrics,
    queue::DeliveryQueue,
    rate_limit::AuthLimiter,
};
use rustwood_server::{AppState, router};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const ADMIN_EMAIL: &str = "admin@example.test";
const ADMIN_PASSWORD: &str = "correct horse battery staple";
const MAILBOX_PASSWORD: &str = "another long mailbox password";

struct TestApp {
    _directory: TempDir,
    app: Router,
    pool: sqlx::AnyPool,
}

async fn test_app() -> TestApp {
    let directory = tempfile::tempdir().unwrap();
    let admin_dir = directory.path().join("admin");
    let assets_dir = admin_dir.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    std::fs::write(
        admin_dir.join("index.html"),
        "<!doctype html><title>Rustwood Admin Test Page</title>",
    )
    .unwrap();
    std::fs::write(assets_dir.join("app.js"), "console.log('rustwood-test');").unwrap();

    let config = Config {
        data_dir: directory.path().to_path_buf(),
        http: HttpConfig {
            admin_dir,
            ..HttpConfig::default()
        },
        ..Default::default()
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

async fn fetch_text(app: &Router, uri: &str) -> (StatusCode, String) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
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

async fn setup_and_login(app: &Router) -> String {
    let (status, _) = call(
        app,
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

    let (status, body) = call(
        app,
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
    body["token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn first_run_login_domain_and_mailbox_flow() {
    let test_app = test_app().await;

    let (status, body) = call(&test_app.app, "GET", "/healthz", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");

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

    let (status, body) = call(&test_app.app, "GET", "/api/v1/setup/status", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["setup_required"], false);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/setup",
        None,
        Some(json!({
            "email": "second@example.test",
            "password": ADMIN_PASSWORD
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "setup_completed");

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({
            "email": ADMIN_EMAIL,
            "password": "wrong password"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "authentication_failed");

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
    assert_eq!(body["admin"]["email"], ADMIN_EMAIL);
    let token = body["token"].as_str().unwrap().to_string();

    let (status, _) = call(&test_app.app, "GET", "/api/v1/me", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = call(&test_app.app, "GET", "/api/v1/me", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["email"], ADMIN_EMAIL);

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains",
        None,
        Some(json!({ "name": "example.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains",
        Some(&token),
        Some(json!({ "name": "Example.TEST." })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["name"], "example.test");

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains",
        Some(&token),
        Some(json!({ "name": "example.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/example.test/mailboxes",
        Some(&token),
        Some(json!({
            "local_part": "Sales.Team",
            "password": MAILBOX_PASSWORD,
            "display_name": "Sales Team",
            "quota_mb": 1024
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["email"], "sales.team@example.test");
    assert_eq!(body["quota_bytes"], 1024 * 1024 * 1024);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/example.test/mailboxes",
        Some(&token),
        Some(json!({
            "local_part": "sales.team",
            "password": MAILBOX_PASSWORD
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "conflict");

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/missing.test/mailboxes",
        Some(&token),
        Some(json!({
            "local_part": "sales",
            "password": MAILBOX_PASSWORD
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/example.test/mailboxes",
        Some(&token),
        Some(json!({
            "local_part": "sales",
            "password": "short"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, body) = call(
        &test_app.app,
        "GET",
        "/api/v1/mailboxes",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 1);

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/auth/logout",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _) = call(&test_app.app, "GET", "/api/v1/me", Some(&token), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn mailbox_lifecycle_endpoints_work() {
    let test_app = test_app().await;

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/setup",
        None,
        Some(json!({ "email": ADMIN_EMAIL, "password": ADMIN_PASSWORD })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({ "email": ADMIN_EMAIL, "password": ADMIN_PASSWORD })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token = body["token"].as_str().unwrap().to_string();

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains",
        Some(&token),
        Some(json!({ "name": "example.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/example.test/mailboxes",
        Some(&token),
        Some(json!({
            "local_part": "demo",
            "password": MAILBOX_PASSWORD,
            "display_name": null,
            "quota_mb": null
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let mailbox_id = body["id"].as_str().unwrap().to_string();

    let (status, body) = call(
        &test_app.app,
        "PATCH",
        &format!("/api/v1/mailboxes/{mailbox_id}"),
        Some(&token),
        Some(json!({
            "display_name": "Demo Team",
            "quota_mb": 512,
            "active": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["display_name"], "Demo Team");
    assert_eq!(body["quota_bytes"], 512 * 1024 * 1024);
    assert_eq!(body["active"], false);
    assert!(
        accounts::authenticate_mailbox(&test_app.pool, "demo@example.test", MAILBOX_PASSWORD)
            .await
            .unwrap()
            .is_none()
    );

    let new_password = "a replacement long mailbox password";
    let (status, _) = call(
        &test_app.app,
        "POST",
        &format!("/api/v1/mailboxes/{mailbox_id}/password"),
        Some(&token),
        Some(json!({ "password": new_password })),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = call(
        &test_app.app,
        "PATCH",
        &format!("/api/v1/mailboxes/{mailbox_id}"),
        Some(&token),
        Some(json!({
            "display_name": "Demo Team",
            "quota_mb": null,
            "active": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["quota_bytes"], Value::Null);
    assert_eq!(body["active"], true);
    assert!(
        accounts::authenticate_mailbox(&test_app.pool, "demo@example.test", new_password)
            .await
            .unwrap()
            .is_some()
    );

    let (status, _) = call(
        &test_app.app,
        "DELETE",
        &format!("/api/v1/mailboxes/{mailbox_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = call(
        &test_app.app,
        "GET",
        "/api/v1/mailboxes",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.as_array().unwrap().is_empty());

    let (status, _) = call(
        &test_app.app,
        "DELETE",
        "/api/v1/domains/example.test",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = call(&test_app.app, "GET", "/api/v1/domains", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn connection_info_reports_listener_settings() {
    let test_app = test_app().await;

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/setup",
        None,
        Some(json!({ "email": ADMIN_EMAIL, "password": ADMIN_PASSWORD })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({ "email": ADMIN_EMAIL, "password": ADMIN_PASSWORD })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token = body["token"].as_str().unwrap().to_string();

    let (status, body) = call(
        &test_app.app,
        "GET",
        "/api/v1/connection",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["hostname"], "localhost");
    assert_eq!(body["tls_configured"], false);
    assert_eq!(body["imap"]["listener_port"], 1143);
    assert_eq!(body["imap"]["implicit_tls_port"], Value::Null);
    assert_eq!(body["imap"]["starttls_available"], false);
    assert_eq!(body["imap"]["standard_starttls_port"], 143);
    assert_eq!(body["imap"]["standard_implicit_tls_port"], 993);
    assert_eq!(body["smtp"]["listener_port"], 2587);
    assert_eq!(body["smtp"]["implicit_tls_port"], Value::Null);
    assert_eq!(body["smtp"]["starttls_available"], false);
    assert_eq!(body["smtp"]["standard_starttls_port"], 587);
    assert_eq!(body["smtp"]["standard_implicit_tls_port"], 465);
    assert_eq!(body["admin"]["http_port"], 8081);
    assert_eq!(body["admin"]["https_port"], Value::Null);
    assert_eq!(body["admin"]["https_active"], false);
}

#[tokio::test]
async fn setup_rejects_invalid_password() {
    let test_app = test_app().await;

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/setup",
        None,
        Some(json!({
            "email": ADMIN_EMAIL,
            "password": "short"
        })),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "validation_error");
}

#[tokio::test]
async fn dkim_key_can_be_generated_and_dns_record_retrieved() {
    let test_app = test_app().await;

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/setup",
        None,
        Some(json!({ "email": ADMIN_EMAIL, "password": ADMIN_PASSWORD })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({ "email": ADMIN_EMAIL, "password": ADMIN_PASSWORD })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token = body["token"].as_str().unwrap().to_string();

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains",
        Some(&token),
        Some(json!({ "name": "example.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = call(
        &test_app.app,
        "GET",
        "/api/v1/domains/example.test/dkim",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["configured"], false);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/example.test/dkim",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["configured"], true);
    assert_eq!(body["domain"], "example.test");
    let selector = body["selector"].as_str().unwrap();
    assert!(selector.starts_with("mc"));
    assert!(
        body["dns_name"]
            .as_str()
            .unwrap()
            .ends_with(".example.test")
    );
    assert!(
        body["dns_record"]
            .as_str()
            .unwrap()
            .starts_with("v=DKIM1; k=rsa; p=")
    );
    assert!(body.get("private_key").is_none());

    let (status, body) = call(
        &test_app.app,
        "GET",
        "/api/v1/domains/example.test/dkim",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["configured"], true);
    assert_eq!(body["selector"], selector);

    let (status, body) = call(
        &test_app.app,
        "GET",
        "/api/v1/domains/example.test/dns",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["domain"], "example.test");
    assert_eq!(body["mail_hostname"], "localhost");
    assert_eq!(body["mx_priority"], 10);
    assert_eq!(body["spf_record"], "v=spf1 mx ~all");
    assert_eq!(body["dmarc_name"], "_dmarc.example.test");
    assert_eq!(body["dmarc_record"], "v=DMARC1; p=none");
    assert_eq!(body["ptr_target"], "localhost");
    assert_eq!(body["dkim"]["configured"], true);
    assert_eq!(body["dkim"]["selector"], selector);
    assert!(body["dkim"].get("private_key").is_none());

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/missing.test/dkim",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = call(
        &test_app.app,
        "GET",
        "/api/v1/domains/missing.test/dns",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/example.test/dns/verify",
        Some(&token),
        Some(json!({ "ipv4": "not-an-ip" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/missing.test/dns/verify",
        Some(&token),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn queue_api_reports_stats_and_failed_deliveries() {
    let test_app = test_app().await;

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/setup",
        None,
        Some(json!({ "email": ADMIN_EMAIL, "password": ADMIN_PASSWORD })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({ "email": ADMIN_EMAIL, "password": ADMIN_PASSWORD })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token = body["token"].as_str().unwrap().to_string();

    let (status, body) = call(&test_app.app, "GET", "/api/v1/queue", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["stats"]["pending"], 0);
    assert_eq!(body["stats"]["failed"], 0);
    assert_eq!(body["failed"].as_array().unwrap().len(), 0);

    let queue = DeliveryQueue::new(test_app.pool.clone(), test_app._directory.path());
    queue
        .enqueue(
            None,
            "sender@example.test",
            b"Subject: queue api\r\n\r\nbody",
            &["missing@remote.test".to_string()],
        )
        .await
        .unwrap();
    let claimed = queue
        .claim_next(Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    queue
        .mark_failed(&claimed.recipient_id, "remote server rejected recipient")
        .await
        .unwrap();

    let (status, body) = call(&test_app.app, "GET", "/api/v1/queue", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["stats"]["pending"], 0);
    assert_eq!(body["stats"]["failed"], 1);
    assert_eq!(body["stats"]["messages"], 1);
    let failed = body["failed"].as_array().unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0]["recipient"], "missing@remote.test");
    assert_eq!(failed[0]["sender"], "sender@example.test");
    assert_eq!(failed[0]["attempts"], 1);
    assert_eq!(failed[0]["last_error"], "remote server rejected recipient");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["status"], "failed");
    assert_eq!(entries[0]["recipient"], "missing@remote.test");
    assert!(entries[0]["size_bytes"].as_i64().unwrap() > 0);
    assert_eq!(body["stats"]["active"], 0);
    assert_eq!(body["stats"]["deferred"], 0);
    assert!(body["stats"]["bytes"].as_i64().unwrap() > 0);
    let recipient_id = entries[0]["recipient_id"].as_str().unwrap().to_string();

    let (status, _) = call(
        &test_app.app,
        "POST",
        &format!("/api/v1/queue/{recipient_id}/retry"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = call(&test_app.app, "GET", "/api/v1/queue", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["stats"]["pending"], 1);
    assert_eq!(body["stats"]["active"], 1);
    assert_eq!(body["stats"]["failed"], 0);
    assert_eq!(body["entries"][0]["status"], "pending");

    let claimed = queue
        .claim_next(Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    queue
        .mark_retry(
            &claimed.recipient_id,
            "2999-01-01T00:00:00.000Z",
            "421 retry",
        )
        .await
        .unwrap();
    let (status, body) = call(&test_app.app, "GET", "/api/v1/queue", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["stats"]["active"], 0);
    assert_eq!(body["stats"]["deferred"], 1);
    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/queue/flush",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["flushed"], 1);

    let (status, _) = call(
        &test_app.app,
        "DELETE",
        &format!("/api/v1/queue/{recipient_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = call(&test_app.app, "GET", "/api/v1/queue", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["stats"]["messages"], 0);
    assert_eq!(body["entries"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn stats_api_reports_server_and_traffic_data() {
    let test_app = test_app().await;

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/setup",
        None,
        Some(json!({ "email": ADMIN_EMAIL, "password": ADMIN_PASSWORD })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({ "email": ADMIN_EMAIL, "password": ADMIN_PASSWORD })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token = body["token"].as_str().unwrap().to_string();

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains",
        Some(&token),
        Some(json!({ "name": "example.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/example.test/mailboxes",
        Some(&token),
        Some(json!({
            "local_part": "demo",
            "password": MAILBOX_PASSWORD,
            "display_name": "Demo",
            "quota_mb": 1024
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    metrics::record(&test_app.pool, metrics::SUBMITTED_MESSAGES, 1)
        .await
        .unwrap();
    metrics::record(&test_app.pool, metrics::DELIVERED_MESSAGES, 3)
        .await
        .unwrap();
    metrics::record(&test_app.pool, metrics::FAILED_DELIVERIES, 1)
        .await
        .unwrap();

    let (status, body) = call(&test_app.app, "GET", "/api/v1/stats", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["hostname"], "localhost");
    assert_eq!(body["database"], "sqlite");
    assert_eq!(body["tls_configured"], false);
    assert_eq!(body["queue_enabled"], true);
    assert_eq!(body["domains"], 1);
    assert_eq!(body["mailboxes"], 1);
    assert_eq!(body["active_mailboxes"], 1);
    assert_eq!(body["messages"], 0);
    assert_eq!(body["storage_bytes"], 0);
    assert_eq!(body["quota_bytes"], 1024 * 1024 * 1024);
    assert_eq!(body["dkim_configured"], 0);
    assert_eq!(body["traffic_24h"]["submitted_messages"], 1);
    assert_eq!(body["traffic_24h"]["delivered_messages"], 3);
    assert_eq!(body["traffic_24h"]["failed_deliveries"], 1);
    assert_eq!(body["delivery_rate_24h"], 75.0);
    assert_eq!(body["hourly"].as_array().unwrap().len(), 12);
    assert!(body["version"].is_string());
    assert!(body["generated_at"].is_string());
    assert_eq!(body["queue"]["pending"], 0);
    assert_eq!(body["queue"]["messages"], 0);
    assert_eq!(body["queue"]["bytes"], 0);
}

#[tokio::test]
async fn routing_api_manages_aliases_forwarding_and_catch_all() {
    let test_app = test_app().await;

    let (status, _) = call(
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

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains",
        Some(&token),
        Some(json!({ "name": "example.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/example.test/mailboxes",
        Some(&token),
        Some(json!({
            "local_part": "sales",
            "password": MAILBOX_PASSWORD
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let sales_id = body["id"].as_str().unwrap().to_string();

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/example.test/mailboxes",
        Some(&token),
        Some(json!({
            "local_part": "support",
            "password": MAILBOX_PASSWORD
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let support_id = body["id"].as_str().unwrap().to_string();

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/aliases",
        None,
        Some(json!({
            "domain": "example.test",
            "local_part": "info",
            "target_mailbox_id": sales_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/aliases",
        Some(&token),
        Some(json!({
            "domain": "example.test",
            "local_part": "info",
            "target_mailbox_id": sales_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["address"], "info@example.test");
    assert_eq!(body["target"], "sales@example.test");
    assert_eq!(body["target_type"], "mailbox");
    let mailbox_alias_id = body["id"].as_str().unwrap().to_string();

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/aliases",
        Some(&token),
        Some(json!({
            "domain": "example.test",
            "local_part": "partners",
            "target_email": "partner@external.test"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["target_type"], "external");
    let external_alias_id = body["id"].as_str().unwrap().to_string();

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/aliases",
        Some(&token),
        Some(json!({
            "domain": "example.test",
            "local_part": "bad",
            "target_email": "support@example.test"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/aliases",
        Some(&token),
        Some(json!({
            "domain": "example.test",
            "local_part": "bad",
            "target_mailbox_id": sales_id,
            "target_email": "both@external.test"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/forwarding",
        Some(&token),
        Some(json!({
            "mailbox_id": sales_id,
            "target_email": "archive@external.test",
            "keep_copy": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["mailbox_email"], "sales@example.test");
    assert_eq!(body["keep_copy"], true);
    let forwarding_id = body["id"].as_str().unwrap().to_string();

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/forwarding",
        Some(&token),
        Some(json!({
            "mailbox_id": sales_id,
            "target_email": "support@example.test",
            "keep_copy": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, body) = call(
        &test_app.app,
        "PUT",
        "/api/v1/domains/example.test/catch-all",
        Some(&token),
        Some(json!({ "mailbox_id": support_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["domain"], "example.test");
    assert_eq!(body["mailbox_email"], "support@example.test");

    let (status, body) = call(&test_app.app, "GET", "/api/v1/routing", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["aliases"].as_array().unwrap().len(), 2);
    assert_eq!(body["forwarding"].as_array().unwrap().len(), 1);
    assert_eq!(body["catch_alls"].as_array().unwrap().len(), 1);
    assert_eq!(body["catch_alls"][0]["domain"], "example.test");
    assert_eq!(
        body["catch_alls"][0]["mailbox_email"],
        "support@example.test"
    );

    let (status, body) = call(&test_app.app, "GET", "/api/v1/aliases", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 2);

    let (status, body) = call(
        &test_app.app,
        "GET",
        "/api/v1/forwarding",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 1);

    let (status, _) = call(
        &test_app.app,
        "DELETE",
        &format!("/api/v1/aliases/{mailbox_alias_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(
        &test_app.app,
        "DELETE",
        &format!("/api/v1/aliases/{external_alias_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(
        &test_app.app,
        "DELETE",
        &format!("/api/v1/forwarding/{forwarding_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, body) = call(
        &test_app.app,
        "PUT",
        "/api/v1/domains/example.test/catch-all",
        Some(&token),
        Some(json!({ "mailbox_id": null })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["mailbox_id"].is_null());

    let (status, body) = call(&test_app.app, "GET", "/api/v1/routing", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["aliases"].as_array().unwrap().len(), 0);
    assert_eq!(body["forwarding"].as_array().unwrap().len(), 0);
    assert!(body["catch_alls"][0]["mailbox_id"].is_null());
}

#[tokio::test]
async fn invite_registration_flow_is_invite_only() {
    let test_app = test_app().await;

    let (status, _) = call(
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
    let admin_token = body["token"].as_str().unwrap().to_string();

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains",
        Some(&admin_token),
        Some(json!({ "name": "example.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/invites",
        None,
        Some(json!({ "domain": "example.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/invites",
        Some(&admin_token),
        Some(json!({
            "domain": "example.test",
            "email": "person@example.test",
            "note": "Welcome to Rustwood",
            "quota_mb": 1024,
            "expires_in_hours": 24
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["status"], "pending");
    assert_eq!(body["email"], "person@example.test");
    assert_eq!(body["quota_bytes"], 1024 * 1024 * 1024);
    let invite_id = body["id"].as_str().unwrap().to_string();
    let invite_token = body["token"].as_str().unwrap().to_string();

    let (status, body) = call(
        &test_app.app,
        "GET",
        "/api/v1/invites",
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 1);
    assert!(body[0].get("token").is_none());
    assert_eq!(body[0]["status"], "pending");

    let (status, body) = call(
        &test_app.app,
        "GET",
        &format!("/api/v1/registration/invites/{invite_token}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["domain"], "example.test");
    assert_eq!(body["status"], "pending");
    assert!(body.get("used_by_email").is_none());

    let (status, body) = call(
        &test_app.app,
        "POST",
        &format!("/api/v1/registration/invites/{invite_token}/accept"),
        None,
        Some(json!({
            "local_part": "alice",
            "display_name": "Alice Example",
            "password": MAILBOX_PASSWORD
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["email"], "alice@example.test");
    assert_eq!(body["display_name"], "Alice Example");

    let (status, _) = call(
        &test_app.app,
        "POST",
        &format!("/api/v1/registration/invites/{invite_token}/accept"),
        None,
        Some(json!({
            "local_part": "bob",
            "password": MAILBOX_PASSWORD
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, body) = call(
        &test_app.app,
        "GET",
        "/api/v1/invites",
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body[0]["status"], "used");
    assert_eq!(body[0]["used_by_email"], "alice@example.test");

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/invites",
        Some(&admin_token),
        Some(json!({ "domain": "example.test", "expires_in_hours": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let revoke_id = body["id"].as_str().unwrap().to_string();
    let revoke_token = body["token"].as_str().unwrap().to_string();

    let (status, _) = call(
        &test_app.app,
        "DELETE",
        &format!("/api/v1/invites/{revoke_id}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, body) = call(
        &test_app.app,
        "GET",
        &format!("/api/v1/registration/invites/{revoke_token}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "revoked");

    let (status, _) = call(
        &test_app.app,
        "POST",
        &format!("/api/v1/registration/invites/{revoke_token}/accept"),
        None,
        Some(json!({
            "local_part": "revoked",
            "password": MAILBOX_PASSWORD
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, _) = call(
        &test_app.app,
        "GET",
        &format!("/api/v1/registration/invites/{invite_id}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, body) = call(
        &test_app.app,
        "GET",
        "/api/v1/mailboxes",
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.as_array()
            .unwrap()
            .iter()
            .any(|mailbox| mailbox["email"] == "alice@example.test")
    );
}

#[tokio::test]
async fn admin_login_is_rate_limited_after_repeated_failures() {
    let test_app = test_app().await;

    let (status, _) = call(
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

    for _ in 0..5 {
        let (status, _) = call(
            &test_app.app,
            "POST",
            "/api/v1/auth/login",
            None,
            Some(json!({
                "email": ADMIN_EMAIL,
                "password": "wrong password"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({
            "email": ADMIN_EMAIL,
            "password": "wrong password"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "rate_limited");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("try again")
    );

    let (status, _) = call(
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
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn admin_password_and_session_management_work() {
    let test_app = test_app().await;
    let token1 = setup_and_login(&test_app.app).await;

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
    let token2 = body["token"].as_str().unwrap().to_string();

    let (status, body) = call(
        &test_app.app,
        "GET",
        "/api/v1/sessions",
        Some(&token1),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let sessions = body.as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    assert_eq!(
        sessions
            .iter()
            .filter(|session| session["current"] == true)
            .count(),
        1
    );

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/me/password",
        Some(&token1),
        Some(json!({
            "current_password": "wrong password",
            "new_password": "a new long admin password"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "current_password_invalid");

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/me/password",
        Some(&token1),
        Some(json!({
            "current_password": ADMIN_PASSWORD,
            "new_password": "a new long admin password"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _) = call(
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
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({
            "email": ADMIN_EMAIL,
            "password": "a new long admin password"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token3 = body["token"].as_str().unwrap().to_string();

    let (status, _) = call(&test_app.app, "GET", "/api/v1/me", Some(&token2), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = call(&test_app.app, "GET", "/api/v1/me", Some(&token1), None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = call(
        &test_app.app,
        "GET",
        "/api/v1/sessions",
        Some(&token1),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let session_to_revoke = body
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["current"] == false)
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (status, _) = call(
        &test_app.app,
        "DELETE",
        &format!("/api/v1/sessions/{session_to_revoke}"),
        Some(&token1),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(&test_app.app, "GET", "/api/v1/me", Some(&token3), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = call(&test_app.app, "GET", "/api/v1/audit", Some(&token1), None).await;
    assert_eq!(status, StatusCode::OK);
    let actions = body
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|event| event["action"].as_str())
        .collect::<Vec<_>>();
    assert!(actions.contains(&"auth.login"));
    assert!(actions.contains(&"admin.password_changed"));
}

#[tokio::test]
async fn app_passwords_authenticate_and_can_be_revoked() {
    let test_app = test_app().await;
    let token = setup_and_login(&test_app.app).await;

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains",
        Some(&token),
        Some(json!({ "name": "example.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/example.test/mailboxes",
        Some(&token),
        Some(json!({
            "local_part": "sales",
            "password": MAILBOX_PASSWORD
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let mailbox_id = body["id"].as_str().unwrap().to_string();

    let (status, body) = call(
        &test_app.app,
        "POST",
        &format!("/api/v1/mailboxes/{mailbox_id}/app-passwords"),
        Some(&token),
        Some(json!({ "label": "Phone" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["label"], "Phone");
    let app_password_id = body["id"].as_str().unwrap().to_string();
    let secret = body["secret"].as_str().unwrap().to_string();
    assert!(secret.starts_with(body["password_prefix"].as_str().unwrap()));
    assert!(body.get("secret").is_some());

    let authenticated =
        accounts::authenticate_mailbox(&test_app.pool, "sales@example.test", &secret)
            .await
            .unwrap();
    assert!(authenticated.is_some());

    let (status, body) = call(
        &test_app.app,
        "GET",
        &format!("/api/v1/mailboxes/{mailbox_id}/app-passwords"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 1);
    assert!(body[0].get("secret").is_none());
    assert!(body[0]["last_used_at"].is_string());

    let (status, _) = call(
        &test_app.app,
        "DELETE",
        &format!("/api/v1/mailboxes/{mailbox_id}/app-passwords/{app_password_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let authenticated =
        accounts::authenticate_mailbox(&test_app.pool, "sales@example.test", &secret)
            .await
            .unwrap();
    assert!(authenticated.is_none());
}

#[tokio::test]
async fn domain_and_mailbox_retention_overrides_work() {
    let test_app = test_app().await;
    let token = setup_and_login(&test_app.app).await;

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains",
        Some(&token),
        Some(json!({ "name": "example.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = call(
        &test_app.app,
        "PUT",
        "/api/v1/domains/example.test/retention",
        Some(&token),
        Some(json!({
            "retention_trash_days": 7,
            "retention_spam_days": 14
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["retention_trash_days"], 7);
    assert_eq!(body["retention_spam_days"], 14);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/example.test/mailboxes",
        Some(&token),
        Some(json!({
            "local_part": "sales",
            "password": MAILBOX_PASSWORD
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let mailbox_id = body["id"].as_str().unwrap().to_string();

    let (status, body) = call(
        &test_app.app,
        "PUT",
        &format!("/api/v1/mailboxes/{mailbox_id}/retention"),
        Some(&token),
        Some(json!({
            "retention_trash_days": 3,
            "retention_spam_days": null
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["retention_trash_days"], 3);
    assert_eq!(body["retention_spam_days"], Value::Null);

    let (status, body) = call(
        &test_app.app,
        "PUT",
        &format!("/api/v1/mailboxes/{mailbox_id}/retention"),
        Some(&token),
        Some(json!({
            "retention_trash_days": -1,
            "retention_spam_days": null
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "validation_error");
}

#[tokio::test]
async fn folder_retention_overrides_work() {
    let test_app = test_app().await;
    let token = setup_and_login(&test_app.app).await;

    let (status, _) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains",
        Some(&token),
        Some(json!({ "name": "example.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/domains/example.test/mailboxes",
        Some(&token),
        Some(json!({
            "local_part": "sales",
            "password": MAILBOX_PASSWORD
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let mailbox_id = body["id"].as_str().unwrap().to_string();

    let (status, body) = call(
        &test_app.app,
        "GET",
        &format!("/api/v1/mailboxes/{mailbox_id}/folders"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let archive = body
        .as_array()
        .unwrap()
        .iter()
        .find(|folder| folder["name"] == "Archive")
        .unwrap();
    let folder_id = archive["id"].as_str().unwrap().to_string();
    assert_eq!(archive["retention_days"], Value::Null);

    let (status, body) = call(
        &test_app.app,
        "PUT",
        &format!("/api/v1/mailboxes/{mailbox_id}/folders/{folder_id}/retention"),
        Some(&token),
        Some(json!({ "retention_days": 2 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["retention_days"], 2);

    let (status, body) = call(
        &test_app.app,
        "PUT",
        &format!("/api/v1/mailboxes/{mailbox_id}/folders/{folder_id}/retention"),
        Some(&token),
        Some(json!({ "retention_days": -1 })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "validation_error");
}

#[tokio::test]
async fn connectivity_diagnostics_return_probe_results() {
    let test_app = test_app().await;
    let token = setup_and_login(&test_app.app).await;

    let (status, body) = call(
        &test_app.app,
        "POST",
        "/api/v1/diagnostics/connectivity",
        Some(&token),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let results = body["results"].as_array().unwrap();
    assert!(results.iter().any(|probe| probe["key"] == "smtp_inbound"));
    assert!(results.iter().any(|probe| probe["key"] == "imap"));
    assert!(results.iter().any(|probe| probe["key"] == "admin_http"));
    assert!(results.iter().any(|probe| probe["key"] == "dns_hostname"));
    assert!(
        results
            .iter()
            .any(|probe| probe["key"] == "domain_mx" && probe["status"] == "skipped")
    );
}

#[tokio::test]
async fn prometheus_metrics_are_exposed() {
    let test_app = test_app().await;
    let response = test_app
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(text.contains("rustwood_up 1"));
    assert!(text.contains("rustwood_domains"));
    assert!(text.contains("rustwood_queue_pending"));
    assert!(text.contains("rustwood_tls_configured"));
}

#[tokio::test]
async fn admin_interface_and_assets_are_served() {
    let test_app = test_app().await;

    let (status, index) = fetch_text(&test_app.app, "/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(index.contains("Rustwood Admin Test Page"));

    let (status, index) = fetch_text(&test_app.app, "/admin").await;
    assert_eq!(status, StatusCode::OK);
    assert!(index.contains("Rustwood Admin Test Page"));

    let (status, index) = fetch_text(&test_app.app, "/signup").await;
    assert_eq!(status, StatusCode::OK);
    assert!(index.contains("Rustwood Admin Test Page"));

    let (status, asset) = fetch_text(&test_app.app, "/assets/app.js").await;
    assert_eq!(status, StatusCode::OK);
    assert!(asset.contains("rustwood-test"));

    let (status, _) = fetch_text(&test_app.app, "/assets/missing.js").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn openapi_document_is_served() {
    let test_app = test_app().await;

    let (status, body) = fetch_text(&test_app.app, "/api/openapi.json").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("Rustwood Mail Server API"));
    assert!(body.contains("/api/v1/stats"));
    assert!(body.contains("/api/v1/queue/{recipient_id}/retry"));
    assert!(body.contains("/api/v1/domains/{domain}/dns/verify"));
    assert!(body.contains("/api/v1/invites"));
    assert!(body.contains("/api/v1/registration/invites/{token}/accept"));
    assert!(body.contains("/api/v1/routing"));
    assert!(body.contains("/api/v1/domains/{domain}/catch-all"));
    assert!(body.contains("/api/v1/me/password"));
    assert!(body.contains("/api/v1/sessions"));
    assert!(body.contains("/api/v1/audit"));
    assert!(body.contains("/api/v1/mailboxes/{id}/app-passwords"));
    assert!(body.contains("/api/v1/domains/{domain}/retention"));
    assert!(body.contains("/api/v1/mailboxes/{id}/retention"));
    assert!(body.contains("/api/v1/diagnostics/connectivity"));
    assert!(body.contains("\"RetentionUpdateRequest\""));
    assert!(body.contains("\"ConnectivityReport\""));
    assert!(body.contains("\"TlsHealth\""));
    assert!(body.contains("\"AuditEvent\""));
    assert!(body.contains("\"CreatedAppPassword\""));
}
