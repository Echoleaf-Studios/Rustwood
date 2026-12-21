use std::{
    net::{IpAddr, Ipv4Addr},
    sync::OnceLock,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, FromRequestParts, State},
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, RETRY_AFTER},
        request::Parts,
    },
    response::{Html, IntoResponse, Response},
    routing::{delete, get, patch, post, put},
};
use chrono::{SecondsFormat, Utc};
use rustwood_core::{
    accounts, app_passwords, audit, dkim,
    error::CoreError,
    invites,
    mailstore::MessageStore,
    metrics::{self, TrafficHour, TrafficTotals},
    models::{
        Admin, AdminSessionInfo, Alias, AppPassword, AuditEvent, CatchAll, CreatedAppPassword,
        Domain, Folder, ForwardingRule, Invite, Mailbox, RoutingSnapshot,
    },
    queue::{DeliveryQueue, FailedDelivery, QueueEntry, QueueStats},
    routing,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tower_http::services::ServeDir;

use crate::{
    AppState,
    connectivity::{self, ConnectivityReport},
    dns_check,
    https::PeerAddr,
    tls_health::{self, TlsHealth},
};

const ADMIN_NOT_BUILT_HTML: &str = r#"<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>Rustwood Admin</title>
    <style>
      body { font-family: system-ui, -apple-system, "Segoe UI", sans-serif; background: #101c2c; color: #e6eef8; margin: 0; }
      main { max-width: 640px; margin: 0 auto; padding: 64px 24px; }
      h1 { font-size: 28px; margin: 0 0 16px; }
      p { line-height: 1.6; color: #b8c6d9; }
      pre { background: #0a121d; border: 1px solid #24344a; border-radius: 10px; padding: 16px; overflow: auto; }
    </style>
  </head>
  <body>
    <main>
      <h1>The admin interface is not built</h1>
      <p>Rustwood is running, but its TypeScript admin assets were not found. Build them once:</p>
      <pre>cd admin
npm install
npm run build</pre>
      <p>Then reload this page. The JSON API under <code>/api/v1</code> is available now.</p>
    </main>
  </body>
</html>"#;

pub fn router(state: AppState) -> Router {
    let admin_dir = state.config.http.admin_dir.clone();

    Router::new()
        .route("/", get(admin_index))
        .route("/admin", get(admin_index))
        .route("/admin/", get(admin_index))
        .route("/signup", get(admin_index))
        .route("/signup/", get(admin_index))
        .nest_service("/assets", ServeDir::new(admin_dir.join("assets")))
        .route("/healthz", get(health))
        .route("/metrics", get(prometheus_metrics))
        .route("/api/openapi.json", get(openapi_json))
        .route("/api/v1/setup/status", get(setup_status))
        .route("/api/v1/setup", post(setup))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/me", get(me))
        .route("/api/v1/me/password", post(change_password))
        .route("/api/v1/sessions", get(list_sessions))
        .route("/api/v1/sessions/{id}", delete(revoke_session))
        .route("/api/v1/audit", get(list_audit))
        .route("/api/v1/domains", get(list_domains).post(create_domain))
        .route("/api/v1/domains/{domain}", delete(delete_domain))
        .route(
            "/api/v1/domains/{domain}/retention",
            put(set_domain_retention),
        )
        .route(
            "/api/v1/domains/{domain}/dkim",
            get(get_dkim).post(generate_dkim),
        )
        .route("/api/v1/domains/{domain}/dns", get(get_dns_setup))
        .route("/api/v1/domains/{domain}/dns/verify", post(verify_dns))
        .route("/api/v1/mailboxes", get(list_mailboxes))
        .route(
            "/api/v1/mailboxes/{id}",
            patch(update_mailbox).delete(delete_mailbox),
        )
        .route(
            "/api/v1/mailboxes/{id}/password",
            post(reset_mailbox_password),
        )
        .route(
            "/api/v1/mailboxes/{id}/retention",
            put(set_mailbox_retention),
        )
        .route("/api/v1/mailboxes/{id}/folders", get(list_mailbox_folders))
        .route(
            "/api/v1/mailboxes/{id}/folders/{folder_id}/retention",
            put(set_folder_retention),
        )
        .route(
            "/api/v1/mailboxes/{id}/app-passwords",
            get(list_app_passwords).post(create_app_password),
        )
        .route(
            "/api/v1/mailboxes/{id}/app-passwords/{password_id}",
            delete(delete_app_password),
        )
        .route("/api/v1/domains/{domain}/mailboxes", post(create_mailbox))
        .route("/api/v1/domains/{domain}/catch-all", put(set_catch_all))
        .route("/api/v1/aliases", get(list_aliases).post(create_alias))
        .route("/api/v1/aliases/{id}", delete(delete_alias))
        .route(
            "/api/v1/forwarding",
            get(list_forwarding).post(create_forwarding),
        )
        .route("/api/v1/forwarding/{id}", delete(delete_forwarding))
        .route("/api/v1/routing", get(get_routing))
        .route("/api/v1/invites", get(list_invites).post(create_invite))
        .route("/api/v1/invites/{id}", delete(revoke_invite))
        .route(
            "/api/v1/registration/invites/{token}",
            get(get_registration_invite),
        )
        .route(
            "/api/v1/registration/invites/{token}/accept",
            post(accept_registration_invite),
        )
        .route("/api/v1/queue", get(get_queue))
        .route("/api/v1/queue/flush", post(flush_deferred_queue))
        .route(
            "/api/v1/queue/{recipient_id}/retry",
            post(retry_queue_recipient),
        )
        .route(
            "/api/v1/queue/{recipient_id}",
            delete(delete_queue_recipient),
        )
        .route("/api/v1/stats", get(get_stats))
        .route("/api/v1/diagnostics/connectivity", post(run_connectivity))
        .route("/api/v1/connection", get(get_connection))
        .with_state(state)
}

struct ClientIp(IpAddr);

impl<S> FromRequestParts<S> for ClientIp
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let ip = parts
            .extensions
            .get::<ConnectInfo<PeerAddr>>()
            .map(|info| info.0.0.ip())
            .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        Ok(Self(ip))
    }
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Debug, Serialize)]
struct ErrorDetail {
    code: &'static str,
    message: String,
}

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    retry_after_seconds: Option<u64>,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            retry_after_seconds: None,
        }
    }

    fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "authentication_failed",
            "invalid credentials or session",
        )
    }

    fn conflict(message: &str) -> Self {
        Self::new(StatusCode::CONFLICT, "conflict", message)
    }

    fn validation(message: &str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "validation_error", message)
    }

    fn rate_limited(retry_after_seconds: u64) -> Self {
        let mut error = Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            format!(
                "too many failed authentication attempts; try again in {retry_after_seconds} seconds"
            ),
        );
        error.retry_after_seconds = Some(retry_after_seconds);
        error
    }
}

impl From<CoreError> for ApiError {
    fn from(error: CoreError) -> Self {
        match error {
            CoreError::Validation(message) => {
                Self::new(StatusCode::BAD_REQUEST, "validation_error", message)
            }
            CoreError::Authentication => Self::unauthorized(),
            CoreError::NotFound(_) => {
                Self::new(StatusCode::NOT_FOUND, "not_found", "resource not found")
            }
            CoreError::Conflict(message) => Self::conflict(&message),
            CoreError::SetupCompleted => Self::new(
                StatusCode::CONFLICT,
                "setup_completed",
                "initial setup has already been completed",
            ),
            other => {
                tracing::error!(error = %other, "internal API error");
                Self::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal_error",
                    "internal server error",
                )
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (
            self.status,
            Json(ErrorBody {
                error: ErrorDetail {
                    code: self.code,
                    message: self.message,
                },
            }),
        )
            .into_response();

        if let Some(seconds) = self.retry_after_seconds
            && let Ok(value) = HeaderValue::from_str(&seconds.to_string())
        {
            response.headers_mut().insert(RETRY_AFTER, value);
        }

        response
    }
}

#[derive(Debug, Serialize)]
struct SetupStatusResponse {
    setup_required: bool,
}

#[derive(Debug, Deserialize)]
struct SetupRequest {
    email: String,
    password: String,
}

#[derive(Debug, Deserialize)]
struct LoginRequest {
    email: String,
    password: String,
}

#[derive(Debug, Deserialize)]
struct ChangePasswordRequest {
    current_password: String,
    new_password: String,
}

#[derive(Debug, Deserialize)]
struct CreateAppPasswordRequest {
    label: String,
}

#[derive(Debug, Serialize)]
struct LoginResponse {
    token: String,
    expires_at: String,
    admin: Admin,
}

async fn prometheus_metrics(State(state): State<AppState>) -> Result<Response, ApiError> {
    let queue = DeliveryQueue::new(state.pool.clone(), state.config.data_dir.clone());
    let queue_stats = queue.stats().await?;
    let domains: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM domains")
        .fetch_one(&state.pool)
        .await
        .map_err(CoreError::Database)?;
    let mailboxes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mailboxes")
        .fetch_one(&state.pool)
        .await
        .map_err(CoreError::Database)?;
    let active_mailboxes: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM mailboxes WHERE active = 1")
            .fetch_one(&state.pool)
            .await
            .map_err(CoreError::Database)?;
    let messages: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages")
        .fetch_one(&state.pool)
        .await
        .map_err(CoreError::Database)?;
    let storage_bytes: i64 =
        sqlx::query_scalar("SELECT CAST(COALESCE(SUM(size_bytes), 0) AS BIGINT) FROM messages")
            .fetch_one(&state.pool)
            .await
            .map_err(CoreError::Database)?;
    let tls = tls_health::inspect(&state.config.tls);
    let traffic = metrics::totals(&state.pool, 24).await?;

    let mut out = String::new();
    out.push_str("# HELP rustwood_up Whether Rustwood is running.\n");
    out.push_str("# TYPE rustwood_up gauge\n");
    out.push_str("rustwood_up 1\n");
    out.push_str("# HELP rustwood_uptime_seconds Process uptime in seconds.\n");
    out.push_str("# TYPE rustwood_uptime_seconds gauge\n");
    out.push_str(&format!("rustwood_uptime_seconds {}\n", uptime_seconds()));
    out.push_str(
        "# HELP rustwood_tls_configured Whether TLS certificate and key are configured.\n",
    );
    out.push_str("# TYPE rustwood_tls_configured gauge\n");
    out.push_str(&format!(
        "rustwood_tls_configured {}\n",
        if tls.configured { 1 } else { 0 }
    ));
    if let Some(days) = tls.days_remaining {
        out.push_str("# HELP rustwood_tls_certificate_days_remaining Days until the configured certificate expires.\n");
        out.push_str("# TYPE rustwood_tls_certificate_days_remaining gauge\n");
        out.push_str(&format!("rustwood_tls_certificate_days_remaining {days}\n"));
    }
    out.push_str("# HELP rustwood_domains Number of hosted domains.\n");
    out.push_str("# TYPE rustwood_domains gauge\n");
    out.push_str(&format!("rustwood_domains {domains}\n"));
    out.push_str("# HELP rustwood_mailboxes Number of mailboxes.\n");
    out.push_str("# TYPE rustwood_mailboxes gauge\n");
    out.push_str(&format!("rustwood_mailboxes {mailboxes}\n"));
    out.push_str("# HELP rustwood_active_mailboxes Number of active mailboxes.\n");
    out.push_str("# TYPE rustwood_active_mailboxes gauge\n");
    out.push_str(&format!("rustwood_active_mailboxes {active_mailboxes}\n"));
    out.push_str("# HELP rustwood_messages Number of stored messages.\n");
    out.push_str("# TYPE rustwood_messages gauge\n");
    out.push_str(&format!("rustwood_messages {messages}\n"));
    out.push_str("# HELP rustwood_storage_bytes Stored message bytes.\n");
    out.push_str("# TYPE rustwood_storage_bytes gauge\n");
    out.push_str(&format!("rustwood_storage_bytes {storage_bytes}\n"));
    out.push_str(
        "# HELP rustwood_queue_pending Queued delivery recipients waiting for a first attempt.\n",
    );
    out.push_str("# TYPE rustwood_queue_pending gauge\n");
    out.push_str(&format!("rustwood_queue_pending {}\n", queue_stats.pending));
    out.push_str("# HELP rustwood_queue_deferred Queued recipients deferred for retry.\n");
    out.push_str("# TYPE rustwood_queue_deferred gauge\n");
    out.push_str(&format!(
        "rustwood_queue_deferred {}\n",
        queue_stats.deferred
    ));
    out.push_str("# HELP rustwood_queue_failed Permanently failed queued recipients.\n");
    out.push_str("# TYPE rustwood_queue_failed gauge\n");
    out.push_str(&format!("rustwood_queue_failed {}\n", queue_stats.failed));
    out.push_str("# HELP rustwood_delivered_24h Messages delivered in the last 24 hours.\n");
    out.push_str("# TYPE rustwood_delivered_24h gauge\n");
    out.push_str(&format!(
        "rustwood_delivered_24h {}\n",
        traffic.delivered_messages
    ));
    out.push_str("# HELP rustwood_failed_deliveries_24h Delivery failures in the last 24 hours.\n");
    out.push_str("# TYPE rustwood_failed_deliveries_24h gauge\n");
    out.push_str(&format!(
        "rustwood_failed_deliveries_24h {}\n",
        traffic.failed_deliveries
    ));

    let mut response = Response::new(Body::from(out));
    response.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
    );
    Ok(response)
}

async fn run_connectivity(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ConnectivityRequest>,
) -> Result<Json<ConnectivityReport>, ApiError> {
    require_admin(&state, &headers).await?;
    Ok(Json(
        connectivity::run(&state.config, request.domain.as_deref()).await,
    ))
}

#[derive(Debug, Deserialize)]
struct CreateDomainRequest {
    name: String,
}

#[derive(Debug, Deserialize)]
struct CreateMailboxRequest {
    local_part: String,
    password: String,
    display_name: Option<String>,
    quota_mb: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct UpdateMailboxRequest {
    display_name: Option<String>,
    quota_mb: Option<u64>,
    active: bool,
}

#[derive(Debug, Deserialize)]
struct ResetMailboxPasswordRequest {
    password: String,
}

#[derive(Debug, Deserialize)]
struct RetentionUpdateRequest {
    retention_trash_days: Option<i64>,
    retention_spam_days: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct FolderRetentionUpdateRequest {
    retention_days: Option<i64>,
}

#[derive(Debug, Deserialize, Default)]
struct ConnectivityRequest {
    domain: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CreateInviteRequest {
    domain: String,
    email: Option<String>,
    note: Option<String>,
    quota_mb: Option<u64>,
    expires_in_hours: Option<u64>,
}

#[derive(Debug, Serialize)]
struct CreateInviteResponse {
    #[serde(flatten)]
    invite: Invite,
    token: String,
}

#[derive(Debug, Serialize)]
struct RegistrationInviteResponse {
    domain: String,
    email: Option<String>,
    note: Option<String>,
    quota_bytes: Option<i64>,
    expires_at: String,
    status: String,
}

impl From<Invite> for RegistrationInviteResponse {
    fn from(invite: Invite) -> Self {
        Self {
            domain: invite.domain,
            email: invite.email,
            note: invite.note,
            quota_bytes: invite.quota_bytes,
            expires_at: invite.expires_at,
            status: invite.status,
        }
    }
}

#[derive(Debug, Deserialize)]
struct AcceptInviteRequest {
    local_part: String,
    display_name: Option<String>,
    password: String,
}

#[derive(Debug, Deserialize)]
struct CreateAliasRequest {
    domain: String,
    local_part: String,
    target_mailbox_id: Option<String>,
    target_email: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CreateForwardingRequest {
    mailbox_id: String,
    target_email: String,
    keep_copy: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct SetCatchAllRequest {
    mailbox_id: Option<String>,
}

fn quota_bytes_from_mb(quota_mb: Option<u64>) -> Result<Option<i64>, ApiError> {
    match quota_mb {
        Some(quota_mb) if quota_mb > 0 => {
            let bytes = quota_mb
                .checked_mul(1024 * 1024)
                .and_then(|value| i64::try_from(value).ok())
                .ok_or_else(|| ApiError::validation("quota is too large"))?;
            Ok(Some(bytes))
        }
        Some(_) => Err(ApiError::validation("quota_mb must be greater than zero")),
        None => Ok(None),
    }
}

async fn admin_index(State(state): State<AppState>) -> Response {
    let index_path = state.config.http.admin_dir.join("index.html");

    match tokio::fs::read_to_string(&index_path).await {
        Ok(html) => ([(CACHE_CONTROL, "no-store")], Html(html)).into_response(),
        Err(error) => {
            tracing::warn!(
                path = %index_path.display(),
                error = %error,
                "admin interface index is not available"
            );
            (StatusCode::SERVICE_UNAVAILABLE, Html(ADMIN_NOT_BUILT_HTML)).into_response()
        }
    }
}

async fn openapi_json() -> impl IntoResponse {
    (
        [(CONTENT_TYPE, "application/json")],
        include_str!("../openapi.json"),
    )
}

async fn health(State(state): State<AppState>) -> Response {
    match sqlx::query("SELECT 1").execute(&state.pool).await {
        Ok(_) => (StatusCode::OK, Json(json!({ "status": "ok" }))).into_response(),
        Err(error) => {
            tracing::error!(error = %error, "database health check failed");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "status": "unavailable" })),
            )
                .into_response()
        }
    }
}

async fn setup_status(
    State(state): State<AppState>,
) -> Result<Json<SetupStatusResponse>, ApiError> {
    Ok(Json(SetupStatusResponse {
        setup_required: accounts::setup_required(&state.pool).await?,
    }))
}

async fn setup(
    State(state): State<AppState>,
    Json(request): Json<SetupRequest>,
) -> Result<(StatusCode, Json<Admin>), ApiError> {
    if !accounts::setup_required(&state.pool).await? {
        return Err(CoreError::SetupCompleted.into());
    }

    let admin =
        accounts::create_first_admin(&state.pool, &request.email, &request.password).await?;

    audit::record(
        &state.pool,
        audit::AuditEventInput {
            actor_type: "system",
            actor_id: None,
            actor_label: Some("initial setup"),
            action: "admin.created",
            target_type: Some("admin"),
            target_id: Some(&admin.id),
            target_label: Some(&admin.email),
            client_ip: None,
            details: None,
        },
    )
    .await;

    Ok((StatusCode::CREATED, Json(admin)))
}

async fn login(
    State(state): State<AppState>,
    ClientIp(client_ip): ClientIp,
    Json(request): Json<LoginRequest>,
) -> Result<Json<LoginResponse>, ApiError> {
    let ip_text = client_ip.to_string();
    let account_label = request.email.trim().to_ascii_lowercase();
    let ip_key = format!("admin:ip:{ip_text}");
    let account_key = format!("admin:account:{account_label}");

    check_rate_limit(&state.auth_limiter, &ip_key)?;
    check_rate_limit(&state.auth_limiter, &account_key)?;

    let session = match accounts::login_admin(
        &state.pool,
        &request.email,
        &request.password,
        state.config.admin_session_ttl_hours,
    )
    .await
    {
        Ok(session) => {
            state.auth_limiter.record_success(&ip_key);
            state.auth_limiter.record_success(&account_key);
            session
        }
        Err(CoreError::Authentication) => {
            state.auth_limiter.record_failure(&ip_key);
            state.auth_limiter.record_failure(&account_key);
            tracing::warn!(
                client_ip = %client_ip,
                account = %account_key,
                "administrator login failed"
            );
            audit::record(
                &state.pool,
                audit::AuditEventInput {
                    actor_type: "anonymous",
                    actor_id: None,
                    actor_label: Some(&account_label),
                    action: "auth.login_failed",
                    target_type: Some("admin"),
                    target_id: None,
                    target_label: Some(&account_label),
                    client_ip: Some(&ip_text),
                    details: None,
                },
            )
            .await;
            return Err(ApiError::unauthorized());
        }
        Err(error) => return Err(error.into()),
    };

    let admin = accounts::authenticate_admin(&state.pool, &session.token).await?;
    audit::record(
        &state.pool,
        audit::AuditEventInput {
            actor_type: "admin",
            actor_id: Some(&admin.id),
            actor_label: Some(&admin.email),
            action: "auth.login",
            target_type: Some("admin"),
            target_id: Some(&admin.id),
            target_label: Some(&admin.email),
            client_ip: Some(&ip_text),
            details: None,
        },
    )
    .await;

    Ok(Json(LoginResponse {
        token: session.token,
        expires_at: session.expires_at,
        admin,
    }))
}

fn check_rate_limit(
    limiter: &rustwood_core::rate_limit::AuthLimiter,
    key: &str,
) -> Result<(), ApiError> {
    match limiter.check(key) {
        Ok(()) => Ok(()),
        Err(retry_after) => {
            let seconds = retry_after_seconds(retry_after);
            tracing::warn!(key = %key, retry_after_secs = seconds, "login rate limit active");
            Err(ApiError::rate_limited(seconds))
        }
    }
}

fn retry_after_seconds(duration: Duration) -> u64 {
    duration.as_secs().max(1)
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode, ApiError> {
    let token = bearer_token(&headers)?;
    let admin = accounts::authenticate_admin(&state.pool, token).await?;
    accounts::logout_admin(&state.pool, token).await?;
    record_admin_audit(&state, &admin, "auth.logout", None, None, None).await;
    Ok(StatusCode::NO_CONTENT)
}

async fn me(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Admin>, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    Ok(Json(admin))
}

async fn change_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    ClientIp(client_ip): ClientIp,
    Json(request): Json<ChangePasswordRequest>,
) -> Result<StatusCode, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let token = bearer_token(&headers)?.to_string();
    let ip_key = format!("admin-password:ip:{client_ip}");
    let account_key = format!("admin-password:account:{}", admin.id);
    check_rate_limit(&state.auth_limiter, &ip_key)?;
    check_rate_limit(&state.auth_limiter, &account_key)?;

    match accounts::change_admin_password(
        &state.pool,
        &admin.id,
        &request.current_password,
        &request.new_password,
        &token,
    )
    .await
    {
        Ok(()) => {
            state.auth_limiter.record_success(&ip_key);
            state.auth_limiter.record_success(&account_key);
            let ip = client_ip.to_string();
            audit::record(
                &state.pool,
                audit::AuditEventInput {
                    actor_type: "admin",
                    actor_id: Some(&admin.id),
                    actor_label: Some(&admin.email),
                    action: "admin.password_changed",
                    target_type: Some("admin"),
                    target_id: Some(&admin.id),
                    target_label: Some(&admin.email),
                    client_ip: Some(&ip),
                    details: None,
                },
            )
            .await;
            Ok(StatusCode::NO_CONTENT)
        }
        Err(CoreError::Authentication) => {
            state.auth_limiter.record_failure(&ip_key);
            state.auth_limiter.record_failure(&account_key);
            Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "current_password_invalid",
                "current password is incorrect",
            ))
        }
        Err(error) => Err(error.into()),
    }
}

async fn list_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<AdminSessionInfo>>, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let token = bearer_token(&headers)?;
    Ok(Json(
        accounts::list_admin_sessions(&state.pool, &admin.id, token).await?,
    ))
}

async fn revoke_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<StatusCode, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    accounts::revoke_admin_session(&state.pool, &admin.id, &id).await?;
    record_admin_audit(
        &state,
        &admin,
        "admin.session_revoked",
        Some("session"),
        Some(&id),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_audit(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<AuditEvent>>, ApiError> {
    require_admin(&state, &headers).await?;
    Ok(Json(audit::list(&state.pool, 200).await?))
}

async fn list_app_passwords(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(mailbox_id): axum::extract::Path<String>,
) -> Result<Json<Vec<AppPassword>>, ApiError> {
    require_admin(&state, &headers).await?;
    Ok(Json(
        app_passwords::list_app_passwords(&state.pool, &mailbox_id).await?,
    ))
}

async fn create_app_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(mailbox_id): axum::extract::Path<String>,
    Json(request): Json<CreateAppPasswordRequest>,
) -> Result<(StatusCode, Json<CreatedAppPassword>), ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let created =
        app_passwords::create_app_password(&state.pool, &mailbox_id, &request.label).await?;
    let label = created.password.label.clone();
    record_admin_audit(
        &state,
        &admin,
        "mailbox.app_password_created",
        Some("mailbox"),
        Some(&mailbox_id),
        Some(&label),
    )
    .await;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn delete_app_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path((mailbox_id, password_id)): axum::extract::Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    app_passwords::delete_app_password(&state.pool, &mailbox_id, &password_id).await?;
    record_admin_audit(
        &state,
        &admin,
        "mailbox.app_password_deleted",
        Some("mailbox"),
        Some(&mailbox_id),
        Some(&password_id),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn record_admin_audit(
    state: &AppState,
    admin: &Admin,
    action: &str,
    target_type: Option<&str>,
    target_id: Option<&str>,
    target_label: Option<&str>,
) {
    audit::record(
        &state.pool,
        audit::AuditEventInput {
            actor_type: "admin",
            actor_id: Some(&admin.id),
            actor_label: Some(&admin.email),
            action,
            target_type,
            target_id,
            target_label,
            client_ip: None,
            details: None,
        },
    )
    .await;
}

#[derive(Debug, Serialize)]
struct DkimResponse {
    configured: bool,
    domain: String,
    selector: Option<String>,
    dns_name: Option<String>,
    dns_record: Option<String>,
    created_at: Option<String>,
}

impl DkimResponse {
    fn from_key(key: dkim::DkimKey) -> Self {
        Self {
            configured: true,
            domain: key.domain.clone(),
            selector: Some(key.selector.clone()),
            dns_name: Some(key.dns_name()),
            dns_record: Some(key.dns_record()),
            created_at: Some(key.created_at),
        }
    }

    fn unconfigured(domain: String) -> Self {
        Self {
            configured: false,
            domain,
            selector: None,
            dns_name: None,
            dns_record: None,
            created_at: None,
        }
    }
}

async fn get_dkim(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(domain): axum::extract::Path<String>,
) -> Result<Json<DkimResponse>, ApiError> {
    require_admin(&state, &headers).await?;
    let response = match dkim::get_dkim_key(&state.pool, &domain).await? {
        Some(key) => DkimResponse::from_key(key),
        None => DkimResponse::unconfigured(domain),
    };
    Ok(Json(response))
}

async fn generate_dkim(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(domain): axum::extract::Path<String>,
) -> Result<(StatusCode, Json<DkimResponse>), ApiError> {
    require_admin(&state, &headers).await?;
    let key = dkim::generate_dkim_key(&state.pool, &domain).await?;
    Ok((StatusCode::CREATED, Json(DkimResponse::from_key(key))))
}

#[derive(Debug, Serialize)]
struct QueueResponse {
    stats: QueueStats,
    entries: Vec<QueueEntry>,
    failed: Vec<FailedDelivery>,
}

#[derive(Debug, Serialize)]
struct ConnectionInfo {
    hostname: String,
    tls_configured: bool,
    imap: ConnectionEndpoint,
    smtp: ConnectionEndpoint,
    admin: AdminConnectionInfo,
}

#[derive(Debug, Serialize)]
struct ConnectionEndpoint {
    listener_port: Option<u16>,
    implicit_tls_port: Option<u16>,
    starttls_available: bool,
    implicit_tls_active: bool,
    standard_starttls_port: u16,
    standard_implicit_tls_port: u16,
}

#[derive(Debug, Serialize)]
struct AdminConnectionInfo {
    http_port: u16,
    https_port: Option<u16>,
    https_active: bool,
}

async fn get_connection(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<ConnectionInfo>, ApiError> {
    require_admin(&state, &headers).await?;
    let tls_configured = state.config.tls.is_enabled();
    let imap_port = Some(state.config.imap.bind.port());
    let imaps_port = state.config.imap.imaps_bind.map(|bind| bind.port());
    let smtp_port = state.config.smtp.submission_bind.map(|bind| bind.port());
    let smtps_port = state.config.smtp.smtps_bind.map(|bind| bind.port());
    let https_port = state.config.http.https_bind.map(|bind| bind.port());

    Ok(Json(ConnectionInfo {
        hostname: state.config.hostname.clone(),
        tls_configured,
        imap: ConnectionEndpoint {
            listener_port: imap_port,
            implicit_tls_port: imaps_port,
            starttls_available: tls_configured && imap_port.is_some(),
            implicit_tls_active: tls_configured && imaps_port.is_some(),
            standard_starttls_port: 143,
            standard_implicit_tls_port: 993,
        },
        smtp: ConnectionEndpoint {
            listener_port: smtp_port,
            implicit_tls_port: smtps_port,
            starttls_available: tls_configured && smtp_port.is_some(),
            implicit_tls_active: tls_configured && smtps_port.is_some(),
            standard_starttls_port: 587,
            standard_implicit_tls_port: 465,
        },
        admin: AdminConnectionInfo {
            http_port: state.config.http.bind.port(),
            https_port,
            https_active: tls_configured && https_port.is_some(),
        },
    }))
}

async fn get_queue(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<QueueResponse>, ApiError> {
    require_admin(&state, &headers).await?;
    let queue = DeliveryQueue::new(state.pool.clone(), state.config.data_dir.clone());
    Ok(Json(QueueResponse {
        stats: queue.stats().await?,
        entries: queue.entries(200).await?,
        failed: queue.failed_deliveries(100).await?,
    }))
}

#[derive(Debug, Serialize)]
struct FlushResponse {
    flushed: u64,
}

async fn retry_queue_recipient(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(recipient_id): axum::extract::Path<String>,
) -> Result<StatusCode, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let queue = DeliveryQueue::new(state.pool.clone(), state.config.data_dir.clone());
    queue.retry_recipient(&recipient_id).await?;
    record_admin_audit(
        &state,
        &admin,
        "queue.retried",
        Some("queue_recipient"),
        Some(&recipient_id),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_queue_recipient(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(recipient_id): axum::extract::Path<String>,
) -> Result<StatusCode, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let queue = DeliveryQueue::new(state.pool.clone(), state.config.data_dir.clone());
    queue.delete_recipient(&recipient_id).await?;
    record_admin_audit(
        &state,
        &admin,
        "queue.recipient_deleted",
        Some("queue_recipient"),
        Some(&recipient_id),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn flush_deferred_queue(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<FlushResponse>, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let queue = DeliveryQueue::new(state.pool.clone(), state.config.data_dir.clone());
    let flushed = queue.flush_deferred().await?;
    record_admin_audit(
        &state,
        &admin,
        "queue.deferred_flushed",
        Some("queue"),
        None,
        Some(&flushed.to_string()),
    )
    .await;
    Ok(Json(FlushResponse { flushed }))
}

#[derive(Debug, Serialize)]
struct StatsResponse {
    version: String,
    hostname: String,
    database: String,
    uptime_seconds: u64,
    tls_configured: bool,
    tls_health: TlsHealth,
    retention_enabled: bool,
    retention_trash_days: i64,
    retention_spam_days: i64,
    queue_enabled: bool,
    domains: i64,
    mailboxes: i64,
    active_mailboxes: i64,
    messages: i64,
    storage_bytes: i64,
    quota_bytes: i64,
    dkim_configured: i64,
    queue: QueueStats,
    traffic_24h: TrafficTotals,
    delivery_rate_24h: Option<f64>,
    hourly: Vec<TrafficHour>,
    generated_at: String,
}

static STARTED_AT: OnceLock<Instant> = OnceLock::new();

fn uptime_seconds() -> u64 {
    STARTED_AT.get_or_init(Instant::now).elapsed().as_secs()
}

async fn get_stats(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<StatsResponse>, ApiError> {
    require_admin(&state, &headers).await?;
    let queue = DeliveryQueue::new(state.pool.clone(), state.config.data_dir.clone());
    let queue_stats = queue.stats().await?;

    let domains: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM domains")
        .fetch_one(&state.pool)
        .await
        .map_err(CoreError::Database)?;
    let mailboxes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mailboxes")
        .fetch_one(&state.pool)
        .await
        .map_err(CoreError::Database)?;
    let active_mailboxes: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM mailboxes WHERE active = 1")
            .fetch_one(&state.pool)
            .await
            .map_err(CoreError::Database)?;
    let messages: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages")
        .fetch_one(&state.pool)
        .await
        .map_err(CoreError::Database)?;
    let storage_bytes: i64 =
        sqlx::query_scalar("SELECT CAST(COALESCE(SUM(size_bytes), 0) AS BIGINT) FROM messages")
            .fetch_one(&state.pool)
            .await
            .map_err(CoreError::Database)?;
    let quota_bytes: i64 = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(quota_bytes), 0) AS BIGINT)
         FROM mailboxes
         WHERE quota_bytes IS NOT NULL",
    )
    .fetch_one(&state.pool)
    .await
    .map_err(CoreError::Database)?;
    let dkim_configured: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM dkim_keys")
        .fetch_one(&state.pool)
        .await
        .map_err(CoreError::Database)?;

    let traffic_24h = metrics::totals(&state.pool, 24).await?;
    let delivered = traffic_24h.delivered_messages;
    let failed = traffic_24h.failed_deliveries;
    let delivery_rate_24h = ((delivered + failed) > 0)
        .then_some((delivered as f64 * 100.0) / (delivered + failed) as f64);
    let hourly = metrics::hourly(&state.pool, 12).await?;

    Ok(Json(StatsResponse {
        version: env!("CARGO_PKG_VERSION").to_string(),
        hostname: state.config.hostname.clone(),
        database: state.config.database.driver.as_str().to_string(),
        uptime_seconds: uptime_seconds(),
        tls_configured: state.config.tls.is_enabled(),
        tls_health: tls_health::inspect(&state.config.tls),
        retention_enabled: state.config.retention.enabled,
        retention_trash_days: state.config.retention.trash_days,
        retention_spam_days: state.config.retention.spam_days,
        queue_enabled: state.config.queue.enabled,
        domains,
        mailboxes,
        active_mailboxes,
        messages,
        storage_bytes,
        quota_bytes,
        dkim_configured,
        queue: queue_stats,
        traffic_24h,
        delivery_rate_24h,
        hourly,
        generated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
    }))
}

#[derive(Debug, Deserialize)]
struct DnsVerifyRequest {
    ipv4: Option<String>,
    ipv6: Option<String>,
}

async fn verify_dns(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(domain): axum::extract::Path<String>,
    Json(request): Json<DnsVerifyRequest>,
) -> Result<Json<dns_check::DnsVerification>, ApiError> {
    require_admin(&state, &headers).await?;
    let domain = rustwood_core::validation::normalize_domain(&domain)?;
    if !accounts::domain_exists(&state.pool, &domain).await? {
        return Err(CoreError::NotFound("domain".to_string()).into());
    }

    let ipv4 = parse_optional_ip(request.ipv4.as_deref(), "ipv4")?;
    let ipv6 = parse_optional_ip(request.ipv6.as_deref(), "ipv6")?;
    let dkim = dkim::get_dkim_key(&state.pool, &domain).await?;
    let dkim = dkim.as_ref().map(|key| (key.dns_name(), key.dns_record()));
    let verification = dns_check::verify(
        &domain,
        &state.config.hostname,
        dkim.as_ref()
            .map(|(name, record)| (name.as_str(), record.as_str())),
        ipv4,
        ipv6,
    )
    .await?;
    Ok(Json(verification))
}

fn parse_optional_ip(value: Option<&str>, field: &str) -> Result<Option<IpAddr>, ApiError> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    value.parse().map(Some).map_err(|_| {
        let message = format!("{field} is not a valid IP address");
        ApiError::validation(&message)
    })
}

#[derive(Debug, Serialize)]
struct DnsSetupResponse {
    domain: String,
    mail_hostname: String,
    mx_priority: u16,
    spf_record: String,
    dmarc_name: String,
    dmarc_record: String,
    ptr_target: String,
    dkim: Option<DkimResponse>,
}

async fn get_dns_setup(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(domain): axum::extract::Path<String>,
) -> Result<Json<DnsSetupResponse>, ApiError> {
    require_admin(&state, &headers).await?;
    let domain = rustwood_core::validation::normalize_domain(&domain)?;
    if !accounts::domain_exists(&state.pool, &domain).await? {
        return Err(CoreError::NotFound("domain".to_string()).into());
    }

    let dkim = dkim::get_dkim_key(&state.pool, &domain)
        .await?
        .map(DkimResponse::from_key);
    Ok(Json(DnsSetupResponse {
        domain: domain.clone(),
        mail_hostname: state.config.hostname.clone(),
        mx_priority: 10,
        spf_record: "v=spf1 mx ~all".to_string(),
        dmarc_name: format!("_dmarc.{domain}"),
        dmarc_record: "v=DMARC1; p=none".to_string(),
        ptr_target: state.config.hostname.clone(),
        dkim,
    }))
}

async fn list_domains(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<Domain>>, ApiError> {
    require_admin(&state, &headers).await?;
    Ok(Json(accounts::list_domains(&state.pool).await?))
}

async fn create_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateDomainRequest>,
) -> Result<(StatusCode, Json<Domain>), ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let domain = accounts::create_domain(&state.pool, &request.name).await?;
    record_admin_audit(
        &state,
        &admin,
        "domain.created",
        Some("domain"),
        Some(&domain.id),
        Some(&domain.name),
    )
    .await;
    Ok((StatusCode::CREATED, Json(domain)))
}

async fn delete_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(domain): axum::extract::Path<String>,
) -> Result<StatusCode, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let store = MessageStore::new(state.pool.clone(), state.config.data_dir.clone());
    store.remove_domain(&domain).await?;
    record_admin_audit(
        &state,
        &admin,
        "domain.deleted",
        Some("domain"),
        None,
        Some(&domain),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_mailboxes(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<Mailbox>>, ApiError> {
    require_admin(&state, &headers).await?;
    Ok(Json(accounts::list_mailboxes(&state.pool).await?))
}

async fn set_domain_retention(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(domain): axum::extract::Path<String>,
    Json(request): Json<RetentionUpdateRequest>,
) -> Result<Json<Domain>, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let updated = accounts::set_domain_retention(
        &state.pool,
        &domain,
        request.retention_trash_days,
        request.retention_spam_days,
    )
    .await?;
    record_admin_audit(
        &state,
        &admin,
        "domain.retention_updated",
        Some("domain"),
        Some(&updated.id),
        Some(&updated.name),
    )
    .await;
    Ok(Json(updated))
}

async fn update_mailbox(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(request): Json<UpdateMailboxRequest>,
) -> Result<Json<Mailbox>, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let quota_bytes = quota_bytes_from_mb(request.quota_mb)?;
    let mailbox = accounts::update_mailbox(
        &state.pool,
        &id,
        request.display_name.as_deref(),
        quota_bytes,
        request.active,
    )
    .await?;
    record_admin_audit(
        &state,
        &admin,
        "mailbox.updated",
        Some("mailbox"),
        Some(&mailbox.id),
        Some(&mailbox.email),
    )
    .await;
    Ok(Json(mailbox))
}

async fn set_mailbox_retention(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(request): Json<RetentionUpdateRequest>,
) -> Result<Json<Mailbox>, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let updated = accounts::set_mailbox_retention(
        &state.pool,
        &id,
        request.retention_trash_days,
        request.retention_spam_days,
    )
    .await?;
    record_admin_audit(
        &state,
        &admin,
        "mailbox.retention_updated",
        Some("mailbox"),
        Some(&updated.id),
        Some(&updated.email),
    )
    .await;
    Ok(Json(updated))
}

async fn list_mailbox_folders(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<Vec<Folder>>, ApiError> {
    require_admin(&state, &headers).await?;
    let mailbox_exists = accounts::list_mailboxes(&state.pool)
        .await?
        .into_iter()
        .any(|mailbox| mailbox.id == id);
    if !mailbox_exists {
        return Err(CoreError::NotFound("mailbox".to_string()).into());
    }
    let store = MessageStore::new(state.pool.clone(), state.config.data_dir.clone());
    Ok(Json(store.list_folders(&id).await?))
}

async fn set_folder_retention(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path((mailbox_id, folder_id)): axum::extract::Path<(String, String)>,
    Json(request): Json<FolderRetentionUpdateRequest>,
) -> Result<Json<Folder>, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let store = MessageStore::new(state.pool.clone(), state.config.data_dir.clone());
    let updated = store
        .set_folder_retention(&mailbox_id, &folder_id, request.retention_days)
        .await?;
    record_admin_audit(
        &state,
        &admin,
        "folder.retention_updated",
        Some("folder"),
        Some(&updated.id),
        Some(&updated.name),
    )
    .await;
    Ok(Json(updated))
}

async fn reset_mailbox_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(request): Json<ResetMailboxPasswordRequest>,
) -> Result<StatusCode, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    accounts::set_mailbox_password(&state.pool, &id, &request.password).await?;
    record_admin_audit(
        &state,
        &admin,
        "mailbox.password_reset",
        Some("mailbox"),
        Some(&id),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_mailbox(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<StatusCode, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let store = MessageStore::new(state.pool.clone(), state.config.data_dir.clone());
    store.remove_mailbox(&id).await?;
    record_admin_audit(
        &state,
        &admin,
        "mailbox.deleted",
        Some("mailbox"),
        Some(&id),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn create_mailbox(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(domain): axum::extract::Path<String>,
    Json(request): Json<CreateMailboxRequest>,
) -> Result<(StatusCode, Json<Mailbox>), ApiError> {
    let admin = require_admin(&state, &headers).await?;

    let quota_bytes = quota_bytes_from_mb(request.quota_mb)?;

    let mailbox = accounts::create_mailbox(
        &state.pool,
        &domain,
        &request.local_part,
        &request.password,
        request.display_name.as_deref(),
        quota_bytes,
    )
    .await?;

    record_admin_audit(
        &state,
        &admin,
        "mailbox.created",
        Some("mailbox"),
        Some(&mailbox.id),
        Some(&mailbox.email),
    )
    .await;

    Ok((StatusCode::CREATED, Json(mailbox)))
}

async fn get_routing(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<RoutingSnapshot>, ApiError> {
    require_admin(&state, &headers).await?;
    Ok(Json(routing::routing_snapshot(&state.pool).await?))
}

async fn list_aliases(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<Alias>>, ApiError> {
    require_admin(&state, &headers).await?;
    Ok(Json(routing::list_aliases(&state.pool).await?))
}

async fn create_alias(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateAliasRequest>,
) -> Result<(StatusCode, Json<Alias>), ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let alias = routing::create_alias(
        &state.pool,
        &request.domain,
        &request.local_part,
        request.target_mailbox_id.as_deref(),
        request.target_email.as_deref(),
    )
    .await?;
    record_admin_audit(
        &state,
        &admin,
        "alias.created",
        Some("alias"),
        Some(&alias.id),
        Some(&alias.address),
    )
    .await;
    Ok((StatusCode::CREATED, Json(alias)))
}

async fn delete_alias(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<StatusCode, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    routing::delete_alias(&state.pool, &id).await?;
    record_admin_audit(
        &state,
        &admin,
        "alias.deleted",
        Some("alias"),
        Some(&id),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_forwarding(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<ForwardingRule>>, ApiError> {
    require_admin(&state, &headers).await?;
    Ok(Json(routing::list_forwarding_rules(&state.pool).await?))
}

async fn create_forwarding(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateForwardingRequest>,
) -> Result<(StatusCode, Json<ForwardingRule>), ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let rule = routing::create_forwarding_rule(
        &state.pool,
        &request.mailbox_id,
        &request.target_email,
        request.keep_copy.unwrap_or(true),
    )
    .await?;
    record_admin_audit(
        &state,
        &admin,
        "forwarding.created",
        Some("forwarding"),
        Some(&rule.id),
        Some(&rule.mailbox_email),
    )
    .await;
    Ok((StatusCode::CREATED, Json(rule)))
}

async fn delete_forwarding(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<StatusCode, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    routing::delete_forwarding_rule(&state.pool, &id).await?;
    record_admin_audit(
        &state,
        &admin,
        "forwarding.deleted",
        Some("forwarding"),
        Some(&id),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_catch_all(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(domain): axum::extract::Path<String>,
    Json(request): Json<SetCatchAllRequest>,
) -> Result<Json<CatchAll>, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let catch_all =
        routing::set_catch_all(&state.pool, &domain, request.mailbox_id.as_deref()).await?;
    record_admin_audit(
        &state,
        &admin,
        "catch_all.updated",
        Some("domain"),
        None,
        Some(&domain),
    )
    .await;
    Ok(Json(catch_all))
}

async fn list_invites(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<Invite>>, ApiError> {
    require_admin(&state, &headers).await?;
    Ok(Json(invites::list_invites(&state.pool).await?))
}

async fn create_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateInviteRequest>,
) -> Result<(StatusCode, Json<CreateInviteResponse>), ApiError> {
    let admin = require_admin(&state, &headers).await?;
    let quota_bytes = quota_bytes_from_mb(request.quota_mb)?;
    let expires_in_hours = request.expires_in_hours.unwrap_or(24 * 7);
    let expires_in_hours = i64::try_from(expires_in_hours)
        .map_err(|_| ApiError::validation("invite expiry is too large"))?;

    let created = invites::create_invite(
        &state.pool,
        &request.domain,
        request.email.as_deref(),
        request.note.as_deref(),
        quota_bytes,
        expires_in_hours,
        &admin.id,
    )
    .await?;

    record_admin_audit(
        &state,
        &admin,
        "invite.created",
        Some("invite"),
        Some(&created.invite.id),
        Some(&created.invite.domain),
    )
    .await;

    Ok((
        StatusCode::CREATED,
        Json(CreateInviteResponse {
            invite: created.invite,
            token: created.token,
        }),
    ))
}

async fn revoke_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<StatusCode, ApiError> {
    let admin = require_admin(&state, &headers).await?;
    invites::revoke_invite(&state.pool, &id).await?;
    record_admin_audit(
        &state,
        &admin,
        "invite.revoked",
        Some("invite"),
        Some(&id),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_registration_invite(
    State(state): State<AppState>,
    axum::extract::Path(token): axum::extract::Path<String>,
) -> Result<Json<RegistrationInviteResponse>, ApiError> {
    let invite = invites::find_invite_by_token(&state.pool, &token)
        .await
        .map_err(|error| match error {
            CoreError::NotFound(_) => ApiError::new(
                StatusCode::NOT_FOUND,
                "invite_not_found",
                "invitation not found",
            ),
            other => ApiError::from(other),
        })?;
    Ok(Json(RegistrationInviteResponse::from(invite)))
}

async fn accept_registration_invite(
    State(state): State<AppState>,
    axum::extract::Path(token): axum::extract::Path<String>,
    Json(request): Json<AcceptInviteRequest>,
) -> Result<(StatusCode, Json<Mailbox>), ApiError> {
    let mailbox = invites::accept_invite(
        &state.pool,
        &token,
        &request.local_part,
        request.display_name.as_deref(),
        &request.password,
    )
    .await
    .map_err(|error| match error {
        CoreError::NotFound(_) => ApiError::new(
            StatusCode::NOT_FOUND,
            "invite_not_found",
            "invitation not found",
        ),
        other => ApiError::from(other),
    })?;
    Ok((StatusCode::CREATED, Json(mailbox)))
}

fn bearer_token(headers: &HeaderMap) -> Result<&str, ApiError> {
    let header = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(ApiError::unauthorized)?;

    let mut parts = header.splitn(2, ' ');
    let scheme = parts.next().unwrap_or_default();
    let token = parts.next().unwrap_or_default().trim();

    if !scheme.eq_ignore_ascii_case("Bearer") || token.is_empty() {
        return Err(ApiError::unauthorized());
    }

    Ok(token)
}

async fn require_admin(state: &AppState, headers: &HeaderMap) -> Result<Admin, ApiError> {
    let token = bearer_token(headers)?;
    Ok(accounts::authenticate_admin(&state.pool, token).await?)
}
