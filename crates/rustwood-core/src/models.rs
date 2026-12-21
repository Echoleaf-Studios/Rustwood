use serde::Serialize;
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Admin {
    pub id: String,
    pub email: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Domain {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub retention_trash_days: Option<i64>,
    pub retention_spam_days: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Mailbox {
    pub id: String,
    pub domain_id: String,
    pub domain: String,
    pub local_part: String,
    pub email: String,
    pub display_name: Option<String>,
    pub quota_bytes: Option<i64>,
    pub storage_bytes: i64,
    pub active: bool,
    pub last_login_at: Option<String>,
    pub created_at: String,
    pub retention_trash_days: Option<i64>,
    pub retention_spam_days: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Session {
    pub token: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminSessionInfo {
    pub id: String,
    pub created_at: String,
    pub expires_at: String,
    pub current: bool,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct AuditEvent {
    pub id: String,
    pub occurred_at: String,
    pub actor_type: String,
    pub actor_id: Option<String>,
    pub actor_label: Option<String>,
    pub action: String,
    pub target_type: Option<String>,
    pub target_id: Option<String>,
    pub target_label: Option<String>,
    pub client_ip: Option<String>,
    pub details: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppPassword {
    pub id: String,
    pub mailbox_id: String,
    pub label: String,
    pub password_prefix: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreatedAppPassword {
    #[serde(flatten)]
    pub password: AppPassword,
    pub secret: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Alias {
    pub id: String,
    pub domain: String,
    pub local_part: String,
    pub address: String,
    pub target_type: String,
    pub target: String,
    pub target_mailbox_id: Option<String>,
    pub target_mailbox_email: Option<String>,
    pub target_email: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ForwardingRule {
    pub id: String,
    pub mailbox_id: String,
    pub mailbox_email: String,
    pub target_email: String,
    pub keep_copy: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CatchAll {
    pub domain: String,
    pub mailbox_id: Option<String>,
    pub mailbox_email: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoutingSnapshot {
    pub aliases: Vec<Alias>,
    pub forwarding: Vec<ForwardingRule>,
    pub catch_alls: Vec<CatchAll>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Invite {
    pub id: String,
    pub domain: String,
    pub email: Option<String>,
    pub note: Option<String>,
    pub quota_bytes: Option<i64>,
    pub token_prefix: String,
    pub expires_at: String,
    pub used_at: Option<String>,
    pub revoked_at: Option<String>,
    pub used_by_email: Option<String>,
    pub created_by: String,
    pub created_at: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Folder {
    pub id: String,
    pub mailbox_id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub special_use: Option<String>,
    pub retention_days: Option<i64>,
    pub uid_validity: i64,
    pub uid_next: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Message {
    pub id: String,
    pub mailbox_id: String,
    pub folder_id: String,
    pub uid: i64,
    #[serde(skip_serializing)]
    pub blob_path: String,
    pub size_bytes: i64,
    pub internal_date: String,
    pub created_at: String,
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RecoveryReport {
    pub orphan_files_removed: usize,
    pub temporary_files_removed: usize,
    pub missing_blobs: Vec<String>,
}
