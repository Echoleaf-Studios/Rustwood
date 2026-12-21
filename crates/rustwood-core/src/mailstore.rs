use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Component, Path, PathBuf},
};

use chrono::{SecondsFormat, Utc};
use sqlx::{Any, AnyPool, FromRow, Transaction};
use tokio::{fs, io::AsyncWriteExt};
use uuid::Uuid;
use walkdir::WalkDir;

use crate::{
    db::map_unique_violation,
    error::CoreError,
    models::{Folder, Message, RecoveryReport},
    validation::normalize_domain,
};

pub const FLAG_SEEN: &str = "\\Seen";
pub const FLAG_ANSWERED: &str = "\\Answered";
pub const FLAG_FLAGGED: &str = "\\Flagged";
pub const FLAG_DELETED: &str = "\\Deleted";
pub const FLAG_DRAFT: &str = "\\Draft";

#[derive(Debug, Clone)]
pub struct RetentionPurge {
    pub folder_id: String,
    pub folder_name: String,
    pub special_use: Option<String>,
    pub retention_days: i64,
    pub removed: usize,
}

const SYSTEM_FLAGS: [(&str, &str); 5] = [
    ("\\seen", FLAG_SEEN),
    ("\\answered", FLAG_ANSWERED),
    ("\\flagged", FLAG_FLAGGED),
    ("\\deleted", FLAG_DELETED),
    ("\\draft", FLAG_DRAFT),
];

const DEFAULT_FOLDERS: [(&str, Option<&str>); 6] = [
    ("INBOX", None),
    ("Sent", Some("sent")),
    ("Drafts", Some("drafts")),
    ("Archive", Some("archive")),
    ("Spam", Some("junk")),
    ("Trash", Some("trash")),
];

#[derive(Debug, Clone)]
pub struct MessageStore {
    pool: AnyPool,
    root: PathBuf,
}

#[derive(Debug, FromRow)]
struct MessageRow {
    id: String,
    mailbox_id: String,
    folder_id: String,
    uid: i64,
    blob_path: String,
    size_bytes: i64,
    internal_date: String,
    created_at: String,
}

impl MessageRow {
    fn into_message(self, flags: Vec<String>) -> Message {
        Message {
            id: self.id,
            mailbox_id: self.mailbox_id,
            folder_id: self.folder_id,
            uid: self.uid,
            blob_path: self.blob_path,
            size_bytes: self.size_bytes,
            internal_date: self.internal_date,
            created_at: self.created_at,
            flags,
        }
    }
}

#[derive(Debug, FromRow)]
struct DeletedMessageRow {
    uid: i64,
    blob_path: String,
}

struct NewMessage<'a> {
    id: &'a str,
    mailbox_id: &'a str,
    folder_id: &'a str,
    blob_path: &'a str,
    size_bytes: i64,
    internal_date: &'a str,
    created_at: &'a str,
    flags: &'a [String],
}

struct ScanResult {
    present: HashSet<String>,
    orphan_files_removed: usize,
    temporary_files_removed: usize,
}

fn now_timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn new_uid_validity() -> i64 {
    let candidate = Uuid::new_v4().as_u128() as u32;
    if candidate == 0 {
        1
    } else {
        i64::from(candidate)
    }
}

pub fn normalize_flags(flags: &[String]) -> Result<Vec<String>, CoreError> {
    let mut normalized = Vec::new();
    let mut seen = HashSet::new();

    for flag in flags {
        let flag = flag.trim();
        if flag.is_empty() {
            return Err(CoreError::Validation(
                "message flag must not be empty".to_string(),
            ));
        }

        let canonical = if flag.starts_with('\\') {
            let lowercase = flag.to_ascii_lowercase();
            SYSTEM_FLAGS
                .iter()
                .find(|(name, _)| *name == lowercase)
                .map(|(_, canonical)| (*canonical).to_string())
                .ok_or_else(|| {
                    CoreError::Validation(format!(
                        "unsupported system flag {flag:?}; \\Recent is server-managed and is not stored"
                    ))
                })?
        } else {
            if flag.len() > 64
                || !flag.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'$' | b'.' | b'_' | b'-' | b'+')
                })
            {
                return Err(CoreError::Validation(format!(
                    "invalid message keyword {flag:?}"
                )));
            }
            flag.to_ascii_lowercase()
        };

        if seen.insert(canonical.clone()) {
            normalized.push(canonical);
        }
    }

    normalized.sort();
    Ok(normalized)
}

fn normalize_folder_name(input: &str) -> Result<String, CoreError> {
    let name = input.trim();
    if name.is_empty() || name.len() > 255 {
        return Err(CoreError::Validation(
            "folder name must be between 1 and 255 bytes".to_string(),
        ));
    }

    if name.chars().any(char::is_control) {
        return Err(CoreError::Validation(
            "folder name must not contain control characters".to_string(),
        ));
    }

    Ok(name.to_string())
}

impl MessageStore {
    pub fn new(pool: AnyPool, root: impl Into<PathBuf>) -> Self {
        Self {
            pool,
            root: root.into(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub async fn recover(&self) -> Result<RecoveryReport, CoreError> {
        let messages_root = self.root.join("messages");
        let temporary_root = self.root.join("tmp");
        fs::create_dir_all(&messages_root).await?;
        fs::create_dir_all(&temporary_root).await?;

        let referenced: HashSet<String> = sqlx::query_scalar("SELECT blob_path FROM messages")
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .collect();

        let root = self.root.clone();
        let referenced_for_scan = referenced.clone();
        let scan = tokio::task::spawn_blocking(move || scan_store(&root, &referenced_for_scan))
            .await
            .map_err(|error| CoreError::Io(io::Error::other(error)))??;

        let mut missing_blobs: Vec<String> =
            referenced.difference(&scan.present).cloned().collect();
        missing_blobs.sort();

        for blob in &missing_blobs {
            tracing::warn!(blob_path = %blob, "message metadata exists but the blob file is missing");
        }

        Ok(RecoveryReport {
            orphan_files_removed: scan.orphan_files_removed,
            temporary_files_removed: scan.temporary_files_removed,
            missing_blobs,
        })
    }

    pub async fn remove_mailbox(&self, mailbox_id: &str) -> Result<usize, CoreError> {
        let blob_paths: Vec<String> =
            sqlx::query_scalar("SELECT blob_path FROM messages WHERE mailbox_id = $1")
                .bind(mailbox_id)
                .fetch_all(&self.pool)
                .await?;

        let result = sqlx::query("DELETE FROM mailboxes WHERE id = $1")
            .bind(mailbox_id)
            .execute(&self.pool)
            .await?;
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound("mailbox".to_string()));
        }

        for blob_path in &blob_paths {
            if let Err(error) = fs::remove_file(self.root.join(blob_path)).await
                && error.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!(
                    blob_path = %blob_path,
                    error = %error,
                    "failed to remove message file for deleted mailbox"
                );
            }
        }

        let mailbox_root = self.root.join("messages").join(mailbox_id);
        if let Err(error) = fs::remove_dir_all(&mailbox_root).await
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(
                path = %mailbox_root.display(),
                error = %error,
                "failed to remove mailbox message directory"
            );
        }

        Ok(blob_paths.len())
    }

    pub async fn remove_domain(&self, domain: &str) -> Result<usize, CoreError> {
        let domain = normalize_domain(domain)?;
        let mailbox_ids: Vec<String> = sqlx::query_scalar(
            "SELECT m.id
             FROM mailboxes m
             JOIN domains d ON d.id = m.domain_id
             WHERE d.name = $1",
        )
        .bind(&domain)
        .fetch_all(&self.pool)
        .await?;

        let mut removed_messages = 0;
        for mailbox_id in &mailbox_ids {
            removed_messages += self.remove_mailbox(mailbox_id).await?;
        }

        let result = sqlx::query("DELETE FROM domains WHERE name = $1")
            .bind(&domain)
            .execute(&self.pool)
            .await?;
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound("domain".to_string()));
        }

        Ok(removed_messages)
    }

    pub async fn initialize_missing_folders(&self) -> Result<usize, CoreError> {
        let mailbox_ids: Vec<String> = sqlx::query_scalar(
            "SELECT m.id
             FROM mailboxes m
             WHERE NOT EXISTS (SELECT 1 FROM folders f WHERE f.mailbox_id = m.id)
             ORDER BY m.created_at",
        )
        .fetch_all(&self.pool)
        .await?;

        let initialized = mailbox_ids.len();
        for mailbox_id in mailbox_ids {
            let mut transaction = self.pool.begin().await?;
            create_default_folders(&mut transaction, &mailbox_id).await?;
            transaction.commit().await?;
        }

        Ok(initialized)
    }

    pub async fn list_folders(&self, mailbox_id: &str) -> Result<Vec<Folder>, CoreError> {
        Ok(sqlx::query_as::<_, Folder>(
            "SELECT id, mailbox_id, parent_id, name, special_use, retention_days,
                    uid_validity, uid_next, created_at
             FROM folders
             WHERE mailbox_id = $1
             ORDER BY CASE WHEN name = 'INBOX' THEN 0 ELSE 1 END, name",
        )
        .bind(mailbox_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn list_subscribed_folders(
        &self,
        mailbox_id: &str,
    ) -> Result<Vec<Folder>, CoreError> {
        Ok(sqlx::query_as::<_, Folder>(
            "SELECT f.id, f.mailbox_id, f.parent_id, f.name, f.special_use,
                    f.retention_days, f.uid_validity, f.uid_next, f.created_at
             FROM folders f
             JOIN subscriptions s ON s.folder_id = f.id AND s.mailbox_id = f.mailbox_id
             WHERE f.mailbox_id = $1
             ORDER BY CASE WHEN f.name = 'INBOX' THEN 0 ELSE 1 END, f.name",
        )
        .bind(mailbox_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn folder_by_name(
        &self,
        mailbox_id: &str,
        name: &str,
    ) -> Result<Option<Folder>, CoreError> {
        Ok(sqlx::query_as::<_, Folder>(
            "SELECT id, mailbox_id, parent_id, name, special_use, retention_days,
                    uid_validity, uid_next, created_at
             FROM folders
             WHERE mailbox_id = $1 AND name = $2",
        )
        .bind(mailbox_id)
        .bind(name)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn create_folder(
        &self,
        mailbox_id: &str,
        name: &str,
        special_use: Option<&str>,
        parent_id: Option<&str>,
    ) -> Result<Folder, CoreError> {
        let name = normalize_folder_name(name)?;
        let special_use = special_use
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_ascii_lowercase);

        let mailbox_exists: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM mailboxes WHERE id = $1")
                .bind(mailbox_id)
                .fetch_one(&self.pool)
                .await?;
        if mailbox_exists == 0 {
            return Err(CoreError::NotFound("mailbox".to_string()));
        }

        if let Some(parent_id) = parent_id {
            let parent_exists: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM folders WHERE id = $1 AND mailbox_id = $2",
            )
            .bind(parent_id)
            .bind(mailbox_id)
            .fetch_one(&self.pool)
            .await?;
            if parent_exists == 0 {
                return Err(CoreError::NotFound("parent folder".to_string()));
            }
        }

        let id = Uuid::new_v4().to_string();
        let created_at = now_timestamp();
        let uid_validity = new_uid_validity();
        let mut transaction = self.pool.begin().await?;

        sqlx::query(
            "INSERT INTO folders
             (id, mailbox_id, parent_id, name, special_use, uid_validity, uid_next, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, 1, $7)",
        )
        .bind(&id)
        .bind(mailbox_id)
        .bind(parent_id)
        .bind(&name)
        .bind(special_use)
        .bind(uid_validity)
        .bind(&created_at)
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_unique_violation(error, "folder already exists"))?;

        sqlx::query(
            "INSERT INTO subscriptions (mailbox_id, folder_id, created_at)
             VALUES ($1, $2, $3)",
        )
        .bind(mailbox_id)
        .bind(&id)
        .bind(&created_at)
        .execute(&mut *transaction)
        .await?;

        transaction.commit().await?;
        self.get_folder_by_id(&id).await
    }

    pub async fn subscribe_folder(
        &self,
        mailbox_id: &str,
        folder_id: &str,
    ) -> Result<(), CoreError> {
        let exists: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM folders WHERE id = $1 AND mailbox_id = $2")
                .bind(folder_id)
                .bind(mailbox_id)
                .fetch_one(&self.pool)
                .await?;
        if exists == 0 {
            return Err(CoreError::NotFound("folder".to_string()));
        }

        sqlx::query(
            "INSERT INTO subscriptions (mailbox_id, folder_id, created_at)
             VALUES ($1, $2, $3)
             ON CONFLICT DO NOTHING",
        )
        .bind(mailbox_id)
        .bind(folder_id)
        .bind(now_timestamp())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn unsubscribe_folder(
        &self,
        mailbox_id: &str,
        folder_id: &str,
    ) -> Result<(), CoreError> {
        sqlx::query("DELETE FROM subscriptions WHERE mailbox_id = $1 AND folder_id = $2")
            .bind(mailbox_id)
            .bind(folder_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn delete_folder(
        &self,
        mailbox_id: &str,
        folder_id: &str,
    ) -> Result<usize, CoreError> {
        let mut transaction = self.pool.begin().await?;
        let exists: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM folders WHERE id = $1 AND mailbox_id = $2")
                .bind(folder_id)
                .bind(mailbox_id)
                .fetch_one(&mut *transaction)
                .await?;
        if exists == 0 {
            return Err(CoreError::NotFound("folder".to_string()));
        }

        let children: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM folders WHERE mailbox_id = $1 AND parent_id = $2",
        )
        .bind(mailbox_id)
        .bind(folder_id)
        .fetch_one(&mut *transaction)
        .await?;
        if children > 0 {
            return Err(CoreError::Validation(
                "folder has child folders".to_string(),
            ));
        }

        let blob_paths: Vec<String> = sqlx::query_scalar(
            "SELECT blob_path FROM messages WHERE mailbox_id = $1 AND folder_id = $2",
        )
        .bind(mailbox_id)
        .bind(folder_id)
        .fetch_all(&mut *transaction)
        .await?;

        sqlx::query("DELETE FROM folders WHERE id = $1 AND mailbox_id = $2")
            .bind(folder_id)
            .bind(mailbox_id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;

        for blob_path in &blob_paths {
            if let Err(error) = fs::remove_file(self.root.join(blob_path)).await
                && error.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!(
                    blob_path = %blob_path,
                    error = %error,
                    "failed to remove message file for deleted folder"
                );
            }
        }

        Ok(blob_paths.len())
    }

    pub async fn rename_folder(
        &self,
        mailbox_id: &str,
        folder_id: &str,
        name: &str,
    ) -> Result<Folder, CoreError> {
        let name = normalize_folder_name(name)?;
        let mut transaction = self.pool.begin().await?;

        let exists: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM folders WHERE id = $1 AND mailbox_id = $2")
                .bind(folder_id)
                .bind(mailbox_id)
                .fetch_one(&mut *transaction)
                .await?;
        if exists == 0 {
            return Err(CoreError::NotFound("folder".to_string()));
        }

        let children: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM folders WHERE mailbox_id = $1 AND parent_id = $2",
        )
        .bind(mailbox_id)
        .bind(folder_id)
        .fetch_one(&mut *transaction)
        .await?;
        if children > 0 {
            return Err(CoreError::Validation(
                "folder has child folders".to_string(),
            ));
        }

        sqlx::query("UPDATE folders SET name = $1 WHERE id = $2 AND mailbox_id = $3")
            .bind(&name)
            .bind(folder_id)
            .bind(mailbox_id)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_unique_violation(error, "folder already exists"))?;
        transaction.commit().await?;

        self.get_folder_by_id(folder_id).await
    }

    pub async fn set_folder_retention(
        &self,
        mailbox_id: &str,
        folder_id: &str,
        retention_days: Option<i64>,
    ) -> Result<Folder, CoreError> {
        if let Some(days) = retention_days
            && !(0..=3650).contains(&days)
        {
            return Err(CoreError::Validation(
                "retention days must be between 0 and 3650".to_string(),
            ));
        }
        let result =
            sqlx::query("UPDATE folders SET retention_days = $1 WHERE id = $2 AND mailbox_id = $3")
                .bind(retention_days)
                .bind(folder_id)
                .bind(mailbox_id)
                .execute(&self.pool)
                .await?;
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound("folder".to_string()));
        }
        self.get_folder_by_id(folder_id).await
    }

    async fn get_folder_by_id(&self, id: &str) -> Result<Folder, CoreError> {
        sqlx::query_as::<_, Folder>(
            "SELECT id, mailbox_id, parent_id, name, special_use, retention_days,
                    uid_validity, uid_next, created_at
             FROM folders
             WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| match error {
            sqlx::Error::RowNotFound => CoreError::NotFound("folder".to_string()),
            other => CoreError::Database(other),
        })
    }

    pub async fn append_message(
        &self,
        mailbox_id: &str,
        folder_id: &str,
        raw_message: &[u8],
        flags: &[String],
    ) -> Result<Message, CoreError> {
        let internal_date = now_timestamp();
        self.append_message_at(mailbox_id, folder_id, raw_message, flags, &internal_date)
            .await
    }

    pub async fn append_message_at(
        &self,
        mailbox_id: &str,
        folder_id: &str,
        raw_message: &[u8],
        flags: &[String],
        internal_date: &str,
    ) -> Result<Message, CoreError> {
        let flags = normalize_flags(flags)?;
        let size_bytes = i64::try_from(raw_message.len())
            .map_err(|_| CoreError::Validation("message is too large".to_string()))?;

        let folder_exists: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM folders WHERE id = $1 AND mailbox_id = $2")
                .bind(folder_id)
                .bind(mailbox_id)
                .fetch_one(&self.pool)
                .await?;
        if folder_exists == 0 {
            return Err(CoreError::NotFound("folder".to_string()));
        }

        let id = Uuid::new_v4().to_string();
        let created_at = now_timestamp();
        let (file_path, blob_path) = self
            .write_message_file(mailbox_id, &id, raw_message)
            .await?;

        let database_result = self
            .insert_message(NewMessage {
                id: &id,
                mailbox_id,
                folder_id,
                blob_path: &blob_path,
                size_bytes,
                internal_date,
                created_at: &created_at,
                flags: &flags,
            })
            .await;

        match database_result {
            Ok(uid) => Ok(Message {
                id,
                mailbox_id: mailbox_id.to_string(),
                folder_id: folder_id.to_string(),
                uid,
                blob_path,
                size_bytes,
                internal_date: internal_date.to_string(),
                created_at,
                flags,
            }),
            Err(error) => match self.get_message_by_id(&id).await {
                Ok(Some(message)) => Ok(message),
                Ok(None) => {
                    let _ = fs::remove_file(file_path).await;
                    Err(error)
                }
                Err(_) => Err(error),
            },
        }
    }

    async fn insert_message(&self, message: NewMessage<'_>) -> Result<i64, CoreError> {
        let mut transaction = self.pool.begin().await?;

        let quota_bytes: Option<i64> =
            sqlx::query_scalar("SELECT quota_bytes FROM mailboxes WHERE id = $1")
                .bind(message.mailbox_id)
                .fetch_one(&mut *transaction)
                .await?;
        if let Some(quota_bytes) = quota_bytes {
            let used_bytes: i64 = sqlx::query_scalar(
                "SELECT CAST(COALESCE(SUM(size_bytes), 0) AS BIGINT)
                 FROM messages
                 WHERE mailbox_id = $1",
            )
            .bind(message.mailbox_id)
            .fetch_one(&mut *transaction)
            .await?;
            if used_bytes.saturating_add(message.size_bytes) > quota_bytes {
                return Err(CoreError::QuotaExceeded);
            }
        }

        let uid: i64 = sqlx::query_scalar(
            "UPDATE folders
             SET uid_next = uid_next + 1
             WHERE id = $1 AND mailbox_id = $2
             RETURNING uid_next - 1",
        )
        .bind(message.folder_id)
        .bind(message.mailbox_id)
        .fetch_optional(&mut *transaction)
        .await?
        .ok_or_else(|| CoreError::NotFound("folder".to_string()))?;

        sqlx::query(
            "INSERT INTO messages
             (id, mailbox_id, folder_id, uid, blob_path, size_bytes, internal_date, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(message.id)
        .bind(message.mailbox_id)
        .bind(message.folder_id)
        .bind(uid)
        .bind(message.blob_path)
        .bind(message.size_bytes)
        .bind(message.internal_date)
        .bind(message.created_at)
        .execute(&mut *transaction)
        .await?;

        for flag in message.flags {
            insert_flag(&mut transaction, message.id, flag).await?;
        }

        transaction.commit().await?;
        Ok(uid)
    }

    async fn write_message_file(
        &self,
        mailbox_id: &str,
        message_id: &str,
        raw_message: &[u8],
    ) -> Result<(PathBuf, String), CoreError> {
        let temporary_root = self.root.join("tmp");
        let message_root = self.root.join("messages").join(mailbox_id);
        fs::create_dir_all(&temporary_root).await?;
        fs::create_dir_all(&message_root).await?;

        let temporary_path = temporary_root.join(format!("{message_id}.eml"));
        let final_path = message_root.join(format!("{message_id}.eml"));

        {
            let mut file = fs::File::create(&temporary_path).await?;
            file.write_all(raw_message).await?;
            file.flush().await?;
            file.sync_all().await?;
        }

        if let Err(error) = fs::rename(&temporary_path, &final_path).await {
            let _ = fs::remove_file(&temporary_path).await;
            return Err(error.into());
        }

        sync_directory(&message_root).await?;
        let blob_path = format!("messages/{mailbox_id}/{message_id}.eml");
        Ok((final_path, blob_path))
    }

    pub async fn get_message(
        &self,
        mailbox_id: &str,
        folder_id: &str,
        uid: i64,
    ) -> Result<Message, CoreError> {
        let row = sqlx::query_as::<_, MessageRow>(
            "SELECT id, mailbox_id, folder_id, uid, blob_path, size_bytes, internal_date, created_at
             FROM messages
             WHERE mailbox_id = $1 AND folder_id = $2 AND uid = $3",
        )
        .bind(mailbox_id)
        .bind(folder_id)
        .bind(uid)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| match error {
            sqlx::Error::RowNotFound => CoreError::NotFound("message".to_string()),
            other => CoreError::Database(other),
        })?;

        let flags = self.load_flags(&row.id).await?;
        Ok(row.into_message(flags))
    }

    async fn get_message_by_id(&self, id: &str) -> Result<Option<Message>, CoreError> {
        let row = sqlx::query_as::<_, MessageRow>(
            "SELECT id, mailbox_id, folder_id, uid, blob_path, size_bytes, internal_date, created_at
             FROM messages
             WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;

        match row {
            Some(row) => {
                let flags = self.load_flags(&row.id).await?;
                Ok(Some(row.into_message(flags)))
            }
            None => Ok(None),
        }
    }

    pub async fn list_messages(
        &self,
        mailbox_id: &str,
        folder_id: &str,
    ) -> Result<Vec<Message>, CoreError> {
        let rows = sqlx::query_as::<_, MessageRow>(
            "SELECT id, mailbox_id, folder_id, uid, blob_path, size_bytes, internal_date, created_at
             FROM messages
             WHERE mailbox_id = $1 AND folder_id = $2
             ORDER BY uid",
        )
        .bind(mailbox_id)
        .bind(folder_id)
        .fetch_all(&self.pool)
        .await?;

        let mut messages = Vec::with_capacity(rows.len());
        for row in rows {
            let flags = self.load_flags(&row.id).await?;
            messages.push(row.into_message(flags));
        }

        Ok(messages)
    }

    pub async fn read_message(&self, message: &Message) -> Result<Vec<u8>, CoreError> {
        let relative = Path::new(&message.blob_path);
        if relative.is_absolute()
            || relative
                .components()
                .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(CoreError::Storage(format!(
                "invalid blob path for message {}",
                message.id
            )));
        }

        let path = self.root.join(relative);
        Ok(fs::read(path).await?)
    }

    async fn load_flags(&self, message_id: &str) -> Result<Vec<String>, CoreError> {
        Ok(
            sqlx::query_scalar(
                "SELECT flag FROM message_flags WHERE message_id = $1 ORDER BY flag",
            )
            .bind(message_id)
            .fetch_all(&self.pool)
            .await?,
        )
    }

    pub async fn set_flags(
        &self,
        message_id: &str,
        flags: &[String],
    ) -> Result<Vec<String>, CoreError> {
        let flags = normalize_flags(flags)?;
        let mut transaction = self.pool.begin().await?;
        ensure_message_exists(&mut transaction, message_id).await?;

        sqlx::query("DELETE FROM message_flags WHERE message_id = $1")
            .bind(message_id)
            .execute(&mut *transaction)
            .await?;

        for flag in &flags {
            insert_flag(&mut transaction, message_id, flag).await?;
        }

        transaction.commit().await?;
        self.load_flags(message_id).await
    }

    pub async fn add_flags(
        &self,
        message_id: &str,
        flags: &[String],
    ) -> Result<Vec<String>, CoreError> {
        let flags = normalize_flags(flags)?;
        let mut transaction = self.pool.begin().await?;
        ensure_message_exists(&mut transaction, message_id).await?;

        for flag in &flags {
            insert_flag(&mut transaction, message_id, flag).await?;
        }

        transaction.commit().await?;
        self.load_flags(message_id).await
    }

    pub async fn remove_flags(
        &self,
        message_id: &str,
        flags: &[String],
    ) -> Result<Vec<String>, CoreError> {
        let flags = normalize_flags(flags)?;
        let mut transaction = self.pool.begin().await?;
        ensure_message_exists(&mut transaction, message_id).await?;

        for flag in &flags {
            sqlx::query("DELETE FROM message_flags WHERE message_id = $1 AND flag = $2")
                .bind(message_id)
                .bind(flag)
                .execute(&mut *transaction)
                .await?;
        }

        transaction.commit().await?;
        self.load_flags(message_id).await
    }

    pub async fn expunge_deleted(
        &self,
        mailbox_id: &str,
        folder_id: &str,
    ) -> Result<Vec<i64>, CoreError> {
        let deleted = sqlx::query_as::<_, DeletedMessageRow>(
            "SELECT m.uid, m.blob_path
             FROM messages m
             WHERE m.mailbox_id = $1
               AND m.folder_id = $2
               AND EXISTS (
                   SELECT 1 FROM message_flags f
                   WHERE f.message_id = m.id AND f.flag = $3
               )
             ORDER BY m.uid",
        )
        .bind(mailbox_id)
        .bind(folder_id)
        .bind(FLAG_DELETED)
        .fetch_all(&self.pool)
        .await?;

        if deleted.is_empty() {
            return Ok(Vec::new());
        }

        let mut transaction = self.pool.begin().await?;
        for message in &deleted {
            sqlx::query(
                "DELETE FROM messages WHERE mailbox_id = $1 AND folder_id = $2 AND uid = $3",
            )
            .bind(mailbox_id)
            .bind(folder_id)
            .bind(message.uid)
            .execute(&mut *transaction)
            .await?;
        }
        transaction.commit().await?;

        for message in &deleted {
            if let Err(error) = fs::remove_file(self.root.join(&message.blob_path)).await
                && error.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!(
                    blob_path = %message.blob_path,
                    error = %error,
                    "could not remove expunged message blob; it will be cleaned up on the next recovery"
                );
            }
        }

        Ok(deleted.into_iter().map(|message| message.uid).collect())
    }

    pub async fn expunge_deleted_uids(
        &self,
        mailbox_id: &str,
        folder_id: &str,
        uids: &[i64],
    ) -> Result<Vec<i64>, CoreError> {
        self.remove_messages(mailbox_id, folder_id, uids, true)
            .await
    }

    pub async fn remove_messages_by_uids(
        &self,
        mailbox_id: &str,
        folder_id: &str,
        uids: &[i64],
    ) -> Result<Vec<i64>, CoreError> {
        self.remove_messages(mailbox_id, folder_id, uids, false)
            .await
    }

    pub async fn purge_expired_messages(
        &self,
        special_use: &str,
        cutoff: &str,
    ) -> Result<usize, CoreError> {
        #[derive(FromRow)]
        struct ExpiredMessageRow {
            id: String,
            blob_path: String,
        }

        let messages = sqlx::query_as::<_, ExpiredMessageRow>(
            "SELECT m.id, m.blob_path
             FROM messages m
             JOIN folders f ON f.id = m.folder_id
             WHERE f.special_use = $1 AND m.created_at < $2",
        )
        .bind(special_use)
        .bind(cutoff)
        .fetch_all(&self.pool)
        .await?;

        if messages.is_empty() {
            return Ok(0);
        }

        let mut transaction = self.pool.begin().await?;
        let mut deleted = 0;
        for message in &messages {
            let result = sqlx::query("DELETE FROM messages WHERE id = $1")
                .bind(&message.id)
                .execute(&mut *transaction)
                .await?;
            deleted += result.rows_affected() as usize;
        }
        transaction.commit().await?;

        for message in messages {
            if let Err(error) = fs::remove_file(self.root.join(&message.blob_path)).await
                && error.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!(
                    blob_path = %message.blob_path,
                    error = %error,
                    "could not remove retained message blob; it will be cleaned up on the next recovery"
                );
            }
        }

        Ok(deleted)
    }

    pub async fn purge_expired_messages_for_policy(
        &self,
        special_use: &str,
        default_days: i64,
    ) -> Result<usize, CoreError> {
        #[derive(FromRow)]
        struct PolicyMessageRow {
            id: String,
            blob_path: String,
            created_at: String,
            mailbox_trash_days: Option<i64>,
            mailbox_spam_days: Option<i64>,
            domain_trash_days: Option<i64>,
            domain_spam_days: Option<i64>,
        }

        let messages = sqlx::query_as::<_, PolicyMessageRow>(
            "SELECT m.id, m.blob_path, m.created_at,
                    mb.retention_trash_days AS mailbox_trash_days,
                    mb.retention_spam_days AS mailbox_spam_days,
                    d.retention_trash_days AS domain_trash_days,
                    d.retention_spam_days AS domain_spam_days
             FROM messages m
             JOIN folders f ON f.id = m.folder_id
             JOIN mailboxes mb ON mb.id = m.mailbox_id
             JOIN domains d ON d.id = mb.domain_id
             WHERE f.special_use = $1",
        )
        .bind(special_use)
        .fetch_all(&self.pool)
        .await?;

        let now = Utc::now();
        let targets = messages
            .into_iter()
            .filter(|message| {
                let mailbox_days = if special_use == "trash" {
                    message.mailbox_trash_days
                } else {
                    message.mailbox_spam_days
                };
                let domain_days = if special_use == "trash" {
                    message.domain_trash_days
                } else {
                    message.domain_spam_days
                };
                let days = mailbox_days.or(domain_days).unwrap_or(default_days);
                if days <= 0 {
                    return false;
                }
                let cutoff = (now - chrono::Duration::days(days))
                    .to_rfc3339_opts(SecondsFormat::Millis, true);
                message.created_at < cutoff
            })
            .collect::<Vec<_>>();

        if targets.is_empty() {
            return Ok(0);
        }

        let mut transaction = self.pool.begin().await?;
        let mut deleted = 0;
        for message in &targets {
            let result = sqlx::query("DELETE FROM messages WHERE id = $1")
                .bind(&message.id)
                .execute(&mut *transaction)
                .await?;
            deleted += result.rows_affected() as usize;
        }
        transaction.commit().await?;

        for message in targets {
            if let Err(error) = fs::remove_file(self.root.join(&message.blob_path)).await
                && error.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!(
                    blob_path = %message.blob_path,
                    error = %error,
                    "could not remove retained message blob; it will be cleaned up on the next recovery"
                );
            }
        }

        Ok(deleted)
    }

    pub async fn purge_expired_messages_with_folder_policy(
        &self,
        default_trash_days: i64,
        default_spam_days: i64,
    ) -> Result<Vec<RetentionPurge>, CoreError> {
        #[derive(FromRow)]
        struct PolicyMessageRow {
            id: String,
            blob_path: String,
            created_at: String,
            folder_id: String,
            folder_name: String,
            folder_special_use: Option<String>,
            folder_retention_days: Option<i64>,
            mailbox_trash_days: Option<i64>,
            mailbox_spam_days: Option<i64>,
            domain_trash_days: Option<i64>,
            domain_spam_days: Option<i64>,
        }

        let rows = sqlx::query_as::<_, PolicyMessageRow>(
            "SELECT m.id, m.blob_path, m.created_at,
                    f.id AS folder_id, f.name AS folder_name,
                    f.special_use AS folder_special_use,
                    f.retention_days AS folder_retention_days,
                    mb.retention_trash_days AS mailbox_trash_days,
                    mb.retention_spam_days AS mailbox_spam_days,
                    d.retention_trash_days AS domain_trash_days,
                    d.retention_spam_days AS domain_spam_days
             FROM messages m
             JOIN folders f ON f.id = m.folder_id
             JOIN mailboxes mb ON mb.id = m.mailbox_id
             JOIN domains d ON d.id = mb.domain_id
             WHERE f.retention_days IS NOT NULL OR f.special_use IN ('trash', 'junk')",
        )
        .fetch_all(&self.pool)
        .await?;

        let now = Utc::now();
        let mut groups: HashMap<String, (String, Option<String>, i64, Vec<PolicyMessageRow>)> =
            HashMap::new();
        for row in rows {
            let days = if let Some(folder_days) = row.folder_retention_days {
                folder_days
            } else {
                match row.folder_special_use.as_deref() {
                    Some("trash") => row
                        .mailbox_trash_days
                        .or(row.domain_trash_days)
                        .unwrap_or(default_trash_days),
                    Some("junk") => row
                        .mailbox_spam_days
                        .or(row.domain_spam_days)
                        .unwrap_or(default_spam_days),
                    _ => continue,
                }
            };
            if days <= 0 {
                continue;
            }
            let cutoff =
                (now - chrono::Duration::days(days)).to_rfc3339_opts(SecondsFormat::Millis, true);
            if row.created_at < cutoff {
                let entry = groups.entry(row.folder_id.clone()).or_insert_with(|| {
                    (
                        row.folder_name.clone(),
                        row.folder_special_use.clone(),
                        days,
                        Vec::new(),
                    )
                });
                entry.3.push(row);
            }
        }

        if groups.is_empty() {
            return Ok(Vec::new());
        }

        let mut transaction = self.pool.begin().await?;
        let mut purged = Vec::new();
        let mut blob_paths = Vec::new();
        for (folder_id, (folder_name, special_use, days, messages)) in groups {
            let mut removed = 0;
            for message in &messages {
                let result = sqlx::query("DELETE FROM messages WHERE id = $1")
                    .bind(&message.id)
                    .execute(&mut *transaction)
                    .await?;
                removed += result.rows_affected() as usize;
                blob_paths.push(message.blob_path.clone());
            }
            purged.push(RetentionPurge {
                folder_id,
                folder_name,
                special_use,
                retention_days: days,
                removed,
            });
        }
        transaction.commit().await?;

        for blob_path in blob_paths {
            if let Err(error) = fs::remove_file(self.root.join(&blob_path)).await
                && error.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!(
                    blob_path = %blob_path,
                    error = %error,
                    "could not remove retained message blob; it will be cleaned up on the next recovery"
                );
            }
        }

        Ok(purged)
    }

    async fn remove_messages(
        &self,
        mailbox_id: &str,
        folder_id: &str,
        uids: &[i64],
        require_deleted: bool,
    ) -> Result<Vec<i64>, CoreError> {
        let messages = self.list_messages(mailbox_id, folder_id).await?;
        let targets: Vec<Message> = messages
            .into_iter()
            .filter(|message| {
                uids.contains(&message.uid)
                    && (!require_deleted
                        || message
                            .flags
                            .iter()
                            .any(|flag| flag.eq_ignore_ascii_case(FLAG_DELETED)))
            })
            .collect();
        if targets.is_empty() {
            return Ok(Vec::new());
        }

        let mut transaction = self.pool.begin().await?;
        for message in &targets {
            sqlx::query(
                "DELETE FROM messages WHERE mailbox_id = $1 AND folder_id = $2 AND uid = $3",
            )
            .bind(mailbox_id)
            .bind(folder_id)
            .bind(message.uid)
            .execute(&mut *transaction)
            .await?;
        }
        transaction.commit().await?;

        for message in &targets {
            if let Err(error) = fs::remove_file(self.root.join(&message.blob_path)).await
                && error.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!(
                    blob_path = %message.blob_path,
                    error = %error,
                    "could not remove message blob; it will be cleaned up on the next recovery"
                );
            }
        }

        Ok(targets.into_iter().map(|message| message.uid).collect())
    }
}

pub async fn create_default_folders(
    transaction: &mut Transaction<'_, Any>,
    mailbox_id: &str,
) -> Result<(), CoreError> {
    let created_at = now_timestamp();

    for (name, special_use) in DEFAULT_FOLDERS {
        let id = Uuid::new_v4().to_string();
        let uid_validity = new_uid_validity();

        sqlx::query(
            "INSERT INTO folders
             (id, mailbox_id, parent_id, name, special_use, uid_validity, uid_next, created_at)
             VALUES ($1, $2, NULL, $3, $4, $5, 1, $6)",
        )
        .bind(&id)
        .bind(mailbox_id)
        .bind(name)
        .bind(special_use)
        .bind(uid_validity)
        .bind(&created_at)
        .execute(&mut **transaction)
        .await
        .map_err(|error| map_unique_violation(error, "folder already exists"))?;

        sqlx::query(
            "INSERT INTO subscriptions (mailbox_id, folder_id, created_at)
             VALUES ($1, $2, $3)",
        )
        .bind(mailbox_id)
        .bind(&id)
        .bind(&created_at)
        .execute(&mut **transaction)
        .await?;
    }

    Ok(())
}

async fn ensure_message_exists(
    transaction: &mut Transaction<'_, Any>,
    message_id: &str,
) -> Result<(), CoreError> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE id = $1")
        .bind(message_id)
        .fetch_one(&mut **transaction)
        .await?;
    if count == 0 {
        return Err(CoreError::NotFound("message".to_string()));
    }
    Ok(())
}

async fn insert_flag(
    transaction: &mut Transaction<'_, Any>,
    message_id: &str,
    flag: &str,
) -> Result<(), CoreError> {
    sqlx::query(
        "INSERT INTO message_flags (message_id, flag)
         VALUES ($1, $2)
         ON CONFLICT (message_id, flag) DO NOTHING",
    )
    .bind(message_id)
    .bind(flag)
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

fn scan_store(root: &Path, referenced: &HashSet<String>) -> io::Result<ScanResult> {
    let messages_root = root.join("messages");
    let temporary_root = root.join("tmp");
    let mut present = HashSet::new();
    let mut orphan_files_removed = 0;
    let mut temporary_files_removed = 0;

    if messages_root.exists() {
        for entry in WalkDir::new(&messages_root)
            .min_depth(1)
            .follow_links(false)
        {
            let entry = entry.map_err(io::Error::other)?;
            if !entry.file_type().is_file() {
                continue;
            }

            let relative = relative_db_path(root, entry.path())?;
            if referenced.contains(&relative) {
                present.insert(relative);
            } else {
                std::fs::remove_file(entry.path())?;
                orphan_files_removed += 1;
            }
        }
    }

    if temporary_root.exists() {
        for entry in WalkDir::new(&temporary_root)
            .min_depth(1)
            .follow_links(false)
        {
            let entry = entry.map_err(io::Error::other)?;
            if !entry.file_type().is_file() {
                continue;
            }

            std::fs::remove_file(entry.path())?;
            temporary_files_removed += 1;
        }
    }

    Ok(ScanResult {
        present,
        orphan_files_removed,
        temporary_files_removed,
    })
}

fn relative_db_path(root: &Path, path: &Path) -> io::Result<String> {
    let relative = path.strip_prefix(root).map_err(io::Error::other)?;
    let parts: Vec<String> = relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect();
    Ok(parts.join("/"))
}

#[cfg(unix)]
pub(crate) async fn sync_directory(path: &Path) -> io::Result<()> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || std::fs::File::open(path)?.sync_all())
        .await
        .map_err(io::Error::other)??;
    Ok(())
}

#[cfg(not(unix))]
pub(crate) async fn sync_directory(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{accounts, config::Config, models::Mailbox};

    const ADMIN_PASSWORD: &str = "correct horse battery staple";
    const MAILBOX_PASSWORD: &str = "another long mailbox password";

    struct Fixture {
        _directory: tempfile::TempDir,
        pool: AnyPool,
        store: MessageStore,
        mailbox: Mailbox,
        inbox: Folder,
    }

    async fn fixture() -> Fixture {
        let directory = tempfile::tempdir().unwrap();
        let config = Config {
            data_dir: directory.path().to_path_buf(),
            ..Default::default()
        };
        let pool = crate::db::connect(&config).await.unwrap();
        accounts::create_first_admin(&pool, "admin@example.test", ADMIN_PASSWORD)
            .await
            .unwrap();
        accounts::create_domain(&pool, "example.test")
            .await
            .unwrap();
        let mailbox =
            accounts::create_mailbox(&pool, "example.test", "sales", MAILBOX_PASSWORD, None, None)
                .await
                .unwrap();
        let store = MessageStore::new(pool.clone(), directory.path());
        let inbox = store
            .folder_by_name(&mailbox.id, "INBOX")
            .await
            .unwrap()
            .expect("default INBOX exists");

        Fixture {
            _directory: directory,
            pool,
            store,
            mailbox,
            inbox,
        }
    }

    #[tokio::test]
    async fn creating_a_mailbox_creates_default_folders() {
        let fixture = fixture().await;
        let folders = fixture
            .store
            .list_folders(&fixture.mailbox.id)
            .await
            .unwrap();

        let names: Vec<&str> = folders.iter().map(|folder| folder.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["INBOX", "Archive", "Drafts", "Sent", "Spam", "Trash"]
        );
        assert!(folders.iter().all(|folder| folder.uid_validity > 0));
        assert!(folders.iter().all(|folder| folder.uid_next == 1));
        assert_eq!(fixture.inbox.special_use, None);

        let custom = fixture
            .store
            .create_folder(&fixture.mailbox.id, "Projects", None, None)
            .await
            .unwrap();
        assert_eq!(custom.name, "Projects");
        assert_eq!(custom.uid_next, 1);

        let error = fixture
            .store
            .create_folder(&fixture.mailbox.id, "Projects", None, None)
            .await
            .unwrap_err();
        assert!(matches!(error, CoreError::Conflict(_)));

        fixture.pool.close().await;
    }

    #[tokio::test]
    async fn legacy_mailboxes_without_folders_get_defaults() {
        let fixture = fixture().await;
        assert_eq!(fixture.store.initialize_missing_folders().await.unwrap(), 0);

        sqlx::query("DELETE FROM folders WHERE mailbox_id = $1")
            .bind(&fixture.mailbox.id)
            .execute(&fixture.pool)
            .await
            .unwrap();

        assert_eq!(fixture.store.initialize_missing_folders().await.unwrap(), 1);
        assert_eq!(
            fixture
                .store
                .list_folders(&fixture.mailbox.id)
                .await
                .unwrap()
                .len(),
            6
        );

        fixture.pool.close().await;
    }

    #[tokio::test]
    async fn messages_get_stable_uids_and_blob_files() {
        let fixture = fixture().await;
        let raw_one = b"Subject: one\r\n\r\nfirst".to_vec();
        let raw_two = b"Subject: two\r\n\r\nsecond".to_vec();

        let first = fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &fixture.inbox.id,
                &raw_one,
                &[FLAG_SEEN.to_string()],
            )
            .await
            .unwrap();
        let second = fixture
            .store
            .append_message(&fixture.mailbox.id, &fixture.inbox.id, &raw_two, &[])
            .await
            .unwrap();

        assert_eq!(first.uid, 1);
        assert_eq!(second.uid, 2);
        assert_eq!(first.flags, vec![FLAG_SEEN.to_string()]);
        assert!(!first.blob_path.is_empty());
        assert!(fixture.store.root().join(&first.blob_path).is_file());

        let fetched = fixture
            .store
            .get_message(&fixture.mailbox.id, &fixture.inbox.id, 1)
            .await
            .unwrap();
        assert_eq!(fetched.id, first.id);
        assert_eq!(fixture.store.read_message(&fetched).await.unwrap(), raw_one);

        let messages = fixture
            .store
            .list_messages(&fixture.mailbox.id, &fixture.inbox.id)
            .await
            .unwrap();
        assert_eq!(
            messages
                .iter()
                .map(|message| message.uid)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );

        fixture.pool.close().await;
    }

    #[tokio::test]
    async fn flags_are_replaced_added_and_removed() {
        let fixture = fixture().await;
        let message = fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &fixture.inbox.id,
                b"Subject: flags\r\n\r\nbody",
                &[],
            )
            .await
            .unwrap();

        let flags = fixture
            .store
            .set_flags(
                &message.id,
                &["\\seen".to_string(), "\\FLAGGED".to_string()],
            )
            .await
            .unwrap();
        assert_eq!(flags, vec![FLAG_FLAGGED.to_string(), FLAG_SEEN.to_string()]);

        let flags = fixture
            .store
            .add_flags(
                &message.id,
                &["\\Answered".to_string(), "$Work".to_string()],
            )
            .await
            .unwrap();
        assert_eq!(
            flags,
            vec![
                "$work".to_string(),
                FLAG_ANSWERED.to_string(),
                FLAG_FLAGGED.to_string(),
                FLAG_SEEN.to_string()
            ]
        );

        let flags = fixture
            .store
            .remove_flags(&message.id, &["\\Flagged".to_string()])
            .await
            .unwrap();
        assert_eq!(
            flags,
            vec![
                "$work".to_string(),
                FLAG_ANSWERED.to_string(),
                FLAG_SEEN.to_string()
            ]
        );

        assert!(normalize_flags(&["\\Recent".to_string()]).is_err());
        assert!(normalize_flags(&["has space".to_string()]).is_err());

        fixture.pool.close().await;
    }

    #[tokio::test]
    async fn expunge_removes_only_deleted_messages_in_the_selected_folder() {
        let fixture = fixture().await;
        let deleted = fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &fixture.inbox.id,
                b"Subject: deleted\r\n\r\nbody",
                &[FLAG_DELETED.to_string()],
            )
            .await
            .unwrap();
        let kept = fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &fixture.inbox.id,
                b"Subject: kept\r\n\r\nbody",
                &[],
            )
            .await
            .unwrap();

        let deleted_uids = fixture
            .store
            .expunge_deleted(&fixture.mailbox.id, &fixture.inbox.id)
            .await
            .unwrap();
        assert_eq!(deleted_uids, vec![deleted.uid]);
        assert!(!fixture.store.root().join(&deleted.blob_path).exists());

        let messages = fixture
            .store
            .list_messages(&fixture.mailbox.id, &fixture.inbox.id)
            .await
            .unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].uid, kept.uid);

        fixture.pool.close().await;
    }

    #[tokio::test]
    async fn recovery_cleans_orphans_and_reports_missing_blobs() {
        let fixture = fixture().await;
        let message = fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &fixture.inbox.id,
                b"Subject: recover\r\n\r\nbody",
                &[],
            )
            .await
            .unwrap();

        let temporary = fixture.store.root().join("tmp").join("orphan.eml");
        fs::write(&temporary, b"temporary").await.unwrap();

        let orphan = fixture
            .store
            .root()
            .join("messages")
            .join(&fixture.mailbox.id)
            .join("orphan.eml");
        fs::write(&orphan, b"orphan").await.unwrap();

        let blob = fixture.store.root().join(&message.blob_path);
        fs::remove_file(&blob).await.unwrap();

        let report = fixture.store.recover().await.unwrap();
        assert_eq!(report.temporary_files_removed, 1);
        assert_eq!(report.orphan_files_removed, 1);
        assert_eq!(report.missing_blobs, vec![message.blob_path]);
        assert!(!temporary.exists());
        assert!(!orphan.exists());

        fixture.pool.close().await;
    }

    #[tokio::test]
    async fn subscriptions_persist_and_include_new_folders() {
        let fixture = fixture().await;
        let subscribed = fixture
            .store
            .list_subscribed_folders(&fixture.mailbox.id)
            .await
            .unwrap();
        assert_eq!(subscribed.len(), 6);
        assert!(subscribed.iter().any(|folder| folder.name == "INBOX"));

        let custom = fixture
            .store
            .create_folder(&fixture.mailbox.id, "Projects", None, None)
            .await
            .unwrap();
        let subscribed = fixture
            .store
            .list_subscribed_folders(&fixture.mailbox.id)
            .await
            .unwrap();
        assert!(subscribed.iter().any(|folder| folder.id == custom.id));

        fixture
            .store
            .unsubscribe_folder(&fixture.mailbox.id, &custom.id)
            .await
            .unwrap();
        let subscribed = fixture
            .store
            .list_subscribed_folders(&fixture.mailbox.id)
            .await
            .unwrap();
        assert!(!subscribed.iter().any(|folder| folder.id == custom.id));

        fixture
            .store
            .subscribe_folder(&fixture.mailbox.id, &custom.id)
            .await
            .unwrap();
        let subscribed = fixture
            .store
            .list_subscribed_folders(&fixture.mailbox.id)
            .await
            .unwrap();
        assert!(subscribed.iter().any(|folder| folder.id == custom.id));
        fixture.pool.close().await;
    }

    #[tokio::test]
    async fn deleting_a_folder_removes_its_messages_and_files() {
        let fixture = fixture().await;
        let folder = fixture
            .store
            .create_folder(&fixture.mailbox.id, "Deletable", None, None)
            .await
            .unwrap();
        let message = fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &folder.id,
                b"Subject: delete me\r\n\r\nbody",
                &[],
            )
            .await
            .unwrap();

        assert_eq!(
            fixture
                .store
                .delete_folder(&fixture.mailbox.id, &folder.id)
                .await
                .unwrap(),
            1
        );
        assert!(!fixture.store.root().join(&message.blob_path).exists());
        assert!(
            fixture
                .store
                .folder_by_name(&fixture.mailbox.id, "Deletable")
                .await
                .unwrap()
                .is_none()
        );
        fixture.pool.close().await;
    }

    #[tokio::test]
    async fn renaming_a_folder_preserves_its_messages() {
        let fixture = fixture().await;
        let folder = fixture
            .store
            .create_folder(&fixture.mailbox.id, "OldName", None, None)
            .await
            .unwrap();
        fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &folder.id,
                b"Subject: keep\r\n\r\nbody",
                &[],
            )
            .await
            .unwrap();

        let renamed = fixture
            .store
            .rename_folder(&fixture.mailbox.id, &folder.id, "NewName")
            .await
            .unwrap();
        assert_eq!(renamed.name, "NewName");
        assert_eq!(
            fixture
                .store
                .list_messages(&fixture.mailbox.id, &folder.id)
                .await
                .unwrap()
                .len(),
            1
        );
        fixture.pool.close().await;
    }

    #[tokio::test]
    async fn uid_specific_expunge_and_move_removal_only_touch_requested_messages() {
        let fixture = fixture().await;
        let first = fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &fixture.inbox.id,
                b"Subject: first\r\n\r\nbody",
                &[FLAG_DELETED.to_string()],
            )
            .await
            .unwrap();
        let second = fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &fixture.inbox.id,
                b"Subject: second\r\n\r\nbody",
                &[],
            )
            .await
            .unwrap();

        let removed = fixture
            .store
            .expunge_deleted_uids(&fixture.mailbox.id, &fixture.inbox.id, &[second.uid])
            .await
            .unwrap();
        assert!(removed.is_empty());
        assert!(fixture.store.root().join(&second.blob_path).exists());

        let removed = fixture
            .store
            .expunge_deleted_uids(
                &fixture.mailbox.id,
                &fixture.inbox.id,
                &[first.uid, second.uid],
            )
            .await
            .unwrap();
        assert_eq!(removed, vec![first.uid]);

        let removed = fixture
            .store
            .remove_messages_by_uids(&fixture.mailbox.id, &fixture.inbox.id, &[second.uid])
            .await
            .unwrap();
        assert_eq!(removed, vec![second.uid]);
        assert!(!fixture.store.root().join(&second.blob_path).exists());
        fixture.pool.close().await;
    }

    #[tokio::test]
    async fn retention_purges_only_expired_messages_in_the_requested_folder() {
        let fixture = fixture().await;
        let trash = fixture
            .store
            .folder_by_name(&fixture.mailbox.id, "Trash")
            .await
            .unwrap()
            .expect("default Trash exists");
        let old = fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &trash.id,
                b"Subject: old\r\n\r\nbody",
                &[],
            )
            .await
            .unwrap();
        let recent = fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &trash.id,
                b"Subject: recent\r\n\r\nbody",
                &[],
            )
            .await
            .unwrap();
        let inbox_message = fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &fixture.inbox.id,
                b"Subject: inbox\r\n\r\nbody",
                &[],
            )
            .await
            .unwrap();
        sqlx::query("UPDATE messages SET created_at = $1 WHERE id = $2")
            .bind("2000-01-01T00:00:00.000Z")
            .bind(&old.id)
            .execute(&fixture.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE messages SET created_at = $1 WHERE id = $2")
            .bind("2000-01-01T00:00:00.000Z")
            .bind(&inbox_message.id)
            .execute(&fixture.pool)
            .await
            .unwrap();

        let removed = fixture
            .store
            .purge_expired_messages("trash", "2020-01-01T00:00:00.000Z")
            .await
            .unwrap();
        assert_eq!(removed, 1);
        assert!(!fixture.store.root().join(&old.blob_path).exists());
        assert!(fixture.store.root().join(&recent.blob_path).exists());

        let trash_messages = fixture
            .store
            .list_messages(&fixture.mailbox.id, &trash.id)
            .await
            .unwrap();
        assert_eq!(trash_messages.len(), 1);
        assert_eq!(trash_messages[0].uid, recent.uid);
        let inbox_messages = fixture
            .store
            .list_messages(&fixture.mailbox.id, &fixture.inbox.id)
            .await
            .unwrap();
        assert_eq!(inbox_messages.len(), 1);
        assert_eq!(inbox_messages[0].uid, inbox_message.uid);

        fixture.pool.close().await;
    }

    #[tokio::test]
    async fn retention_policy_honours_domain_and_mailbox_overrides() {
        let fixture = fixture().await;
        let trash = fixture
            .store
            .folder_by_name(&fixture.mailbox.id, "Trash")
            .await
            .unwrap()
            .expect("default Trash exists");
        let message = fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &trash.id,
                b"Subject: old\r\n\r\nbody",
                &[],
            )
            .await
            .unwrap();
        sqlx::query("UPDATE messages SET created_at = $1 WHERE id = $2")
            .bind("2000-01-01T00:00:00.000Z")
            .bind(&message.id)
            .execute(&fixture.pool)
            .await
            .unwrap();

        accounts::set_domain_retention(&fixture.pool, "example.test", Some(1), Some(1))
            .await
            .unwrap();
        accounts::set_mailbox_retention(&fixture.pool, &fixture.mailbox.id, Some(0), Some(0))
            .await
            .unwrap();
        let removed = fixture
            .store
            .purge_expired_messages_for_policy("trash", 30)
            .await
            .unwrap();
        assert_eq!(removed, 0);
        assert!(fixture.store.root().join(&message.blob_path).exists());

        accounts::set_mailbox_retention(&fixture.pool, &fixture.mailbox.id, Some(1), Some(1))
            .await
            .unwrap();
        let removed = fixture
            .store
            .purge_expired_messages_for_policy("trash", 30)
            .await
            .unwrap();
        assert_eq!(removed, 1);
        assert!(!fixture.store.root().join(&message.blob_path).exists());

        fixture.pool.close().await;
    }

    #[tokio::test]
    async fn per_folder_retention_overrides_domain_and_mailbox_policy() {
        let fixture = fixture().await;
        let archive = fixture
            .store
            .create_folder(&fixture.mailbox.id, "Projects", None, None)
            .await
            .unwrap();
        let message = fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &archive.id,
                b"Subject: archive\r\n\r\nbody",
                &[],
            )
            .await
            .unwrap();
        sqlx::query("UPDATE messages SET created_at = $1 WHERE id = $2")
            .bind("2000-01-01T00:00:00.000Z")
            .bind(&message.id)
            .execute(&fixture.pool)
            .await
            .unwrap();

        accounts::set_mailbox_retention(&fixture.pool, &fixture.mailbox.id, Some(0), Some(0))
            .await
            .unwrap();
        fixture
            .store
            .set_folder_retention(&fixture.mailbox.id, &archive.id, Some(1))
            .await
            .unwrap();

        let purged = fixture
            .store
            .purge_expired_messages_with_folder_policy(30, 30)
            .await
            .unwrap();
        assert_eq!(purged.len(), 1);
        assert_eq!(purged[0].folder_name, "Projects");
        assert_eq!(purged[0].retention_days, 1);
        assert_eq!(purged[0].removed, 1);
        assert!(!fixture.store.root().join(&message.blob_path).exists());

        fixture.pool.close().await;
    }

    #[tokio::test]
    async fn removing_mailbox_and_domain_removes_rows_and_files() {
        let fixture = fixture().await;
        let message = fixture
            .store
            .append_message(
                &fixture.mailbox.id,
                &fixture.inbox.id,
                b"Subject: delete mailbox\r\n\r\nbody",
                &[],
            )
            .await
            .unwrap();
        let blob = fixture.store.root().join(&message.blob_path);

        let removed = fixture
            .store
            .remove_mailbox(&fixture.mailbox.id)
            .await
            .unwrap();
        assert_eq!(removed, 1);
        assert!(!blob.exists());
        assert!(
            accounts::list_mailboxes(&fixture.pool)
                .await
                .unwrap()
                .is_empty()
        );

        let removed = fixture.store.remove_domain("example.test").await.unwrap();
        assert_eq!(removed, 0);
        assert!(
            accounts::list_domains(&fixture.pool)
                .await
                .unwrap()
                .is_empty()
        );
        fixture.pool.close().await;
    }

    #[tokio::test]
    async fn quota_limits_message_append() {
        let fixture = fixture().await;
        accounts::update_mailbox(&fixture.pool, &fixture.mailbox.id, None, Some(10), true)
            .await
            .unwrap();

        fixture
            .store
            .append_message(&fixture.mailbox.id, &fixture.inbox.id, b"12345", &[])
            .await
            .unwrap();

        let error = fixture
            .store
            .append_message(&fixture.mailbox.id, &fixture.inbox.id, b"123456", &[])
            .await
            .unwrap_err();
        assert!(matches!(error, CoreError::QuotaExceeded));

        let messages = fixture
            .store
            .list_messages(&fixture.mailbox.id, &fixture.inbox.id)
            .await
            .unwrap();
        assert_eq!(messages.len(), 1);

        fixture.pool.close().await;
    }
}
