use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Duration,
};

use chrono::{Duration as ChronoDuration, SecondsFormat, Utc};
use serde::Serialize;
use sqlx::{AnyPool, FromRow};
use tokio::fs;
use uuid::Uuid;

use crate::{error::CoreError, mailstore::sync_directory, validation::normalize_email};

#[derive(Debug, Clone)]
pub struct DeliveryQueue {
    pool: AnyPool,
    root: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnqueuedMessage {
    pub id: String,
    pub recipients: usize,
}

#[derive(Debug, Clone, Default)]
pub struct QueueRecovery {
    pub orphan_files_removed: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct QueueStats {
    pub pending: i64,
    pub active: i64,
    pub deferred: i64,
    pub delivered: i64,
    pub failed: i64,
    pub messages: i64,
    pub bytes: i64,
    pub oldest_pending_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct QueueEntry {
    pub recipient_id: String,
    pub queue_message_id: String,
    pub sender: String,
    pub recipient: String,
    pub status: String,
    pub attempts: i64,
    pub next_attempt_at: String,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub size_bytes: i64,
    pub message_created_at: String,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct FailedDelivery {
    pub id: String,
    pub recipient: String,
    pub sender: String,
    pub attempts: i64,
    pub last_error: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct ClaimedDelivery {
    pub recipient_id: String,
    pub queue_message_id: String,
    pub recipient: String,
    pub sender: String,
    pub mailbox_id: Option<String>,
    pub blob_path: String,
    pub attempts: i64,
}

#[derive(FromRow)]
struct ClaimRow {
    recipient_id: String,
    queue_message_id: String,
    recipient: String,
    sender: String,
    mailbox_id: Option<String>,
    blob_path: String,
    attempts: i64,
    next_attempt_at: String,
}

#[derive(FromRow)]
struct MessageRow {
    queue_message_id: String,
    blob_path: String,
}

fn now_timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn timestamp_after(duration: Duration) -> Result<String, CoreError> {
    let duration = ChronoDuration::from_std(duration)
        .map_err(|_| CoreError::Validation("queue delay is too large".to_string()))?;
    Ok((Utc::now() + duration).to_rfc3339_opts(SecondsFormat::Millis, true))
}

impl DeliveryQueue {
    pub fn new(pool: AnyPool, root: impl Into<PathBuf>) -> Self {
        Self {
            pool,
            root: root.into(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub async fn stats(&self) -> Result<QueueStats, CoreError> {
        let pending: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM queue_recipients WHERE status = 'pending'")
                .fetch_one(&self.pool)
                .await?;
        let active: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM queue_recipients WHERE status = 'pending' AND attempts = 0",
        )
        .fetch_one(&self.pool)
        .await?;
        let deferred: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM queue_recipients WHERE status = 'pending' AND attempts > 0",
        )
        .fetch_one(&self.pool)
        .await?;
        let delivered: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM queue_recipients WHERE status = 'delivered'")
                .fetch_one(&self.pool)
                .await?;
        let failed: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM queue_recipients WHERE status = 'failed'")
                .fetch_one(&self.pool)
                .await?;
        let messages: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM queue_messages")
            .fetch_one(&self.pool)
            .await?;
        let bytes: i64 = sqlx::query_scalar(
            "SELECT CAST(COALESCE(SUM(size_bytes), 0) AS BIGINT) FROM queue_messages",
        )
        .fetch_one(&self.pool)
        .await?;
        let oldest_pending_at: Option<String> = sqlx::query_scalar(
            "SELECT MIN(created_at) FROM queue_recipients WHERE status = 'pending'",
        )
        .fetch_one(&self.pool)
        .await?;

        Ok(QueueStats {
            pending,
            active,
            deferred,
            delivered,
            failed,
            messages,
            bytes,
            oldest_pending_at,
        })
    }

    pub async fn entries(&self, limit: i64) -> Result<Vec<QueueEntry>, CoreError> {
        let limit = limit.clamp(0, 1000);
        Ok(sqlx::query_as::<_, QueueEntry>(
            "SELECT qr.id AS recipient_id,
                    qr.queue_message_id,
                    qm.sender,
                    qr.recipient,
                    qr.status,
                    qr.attempts,
                    qr.next_attempt_at,
                    qr.last_error,
                    qr.created_at,
                    qr.updated_at,
                    qm.size_bytes,
                    qm.created_at AS message_created_at
             FROM queue_recipients qr
             JOIN queue_messages qm ON qm.id = qr.queue_message_id
             WHERE qr.status IN ('pending', 'failed')
             ORDER BY qr.created_at DESC
             LIMIT $1",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn retry_recipient(&self, recipient_id: &str) -> Result<(), CoreError> {
        let now = now_timestamp();
        let updated = sqlx::query(
            "UPDATE queue_recipients
             SET status = 'pending',
                 attempts = 0,
                 next_attempt_at = $1,
                 last_error = NULL,
                 delivered_at = NULL,
                 updated_at = $1
             WHERE id = $2 AND status IN ('pending', 'failed')",
        )
        .bind(&now)
        .bind(recipient_id)
        .execute(&self.pool)
        .await?;

        if updated.rows_affected() == 0 {
            return Err(CoreError::NotFound("queue recipient".to_string()));
        }
        Ok(())
    }

    pub async fn delete_recipient(&self, recipient_id: &str) -> Result<bool, CoreError> {
        let message = sqlx::query_as::<_, MessageRow>(
            "SELECT qr.queue_message_id, qm.blob_path
             FROM queue_recipients qr
             JOIN queue_messages qm ON qm.id = qr.queue_message_id
             WHERE qr.id = $1",
        )
        .bind(recipient_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| CoreError::NotFound("queue recipient".to_string()))?;

        let mut transaction = self.pool.begin().await?;
        sqlx::query("DELETE FROM queue_recipients WHERE id = $1")
            .bind(recipient_id)
            .execute(&mut *transaction)
            .await?;
        let remaining: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)
             FROM queue_recipients
             WHERE queue_message_id = $1 AND status IN ('pending', 'failed')",
        )
        .bind(&message.queue_message_id)
        .fetch_one(&mut *transaction)
        .await?;
        if remaining == 0 {
            sqlx::query("DELETE FROM queue_messages WHERE id = $1")
                .bind(&message.queue_message_id)
                .execute(&mut *transaction)
                .await?;
        }
        transaction.commit().await?;

        if remaining == 0
            && let Err(error) = fs::remove_file(self.root.join(&message.blob_path)).await
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                blob_path = %message.blob_path,
                error = %error,
                "failed to remove purged queue message file"
            );
        }

        Ok(remaining == 0)
    }

    pub async fn flush_deferred(&self) -> Result<u64, CoreError> {
        let now = now_timestamp();
        let updated = sqlx::query(
            "UPDATE queue_recipients
             SET next_attempt_at = $1, updated_at = $1
             WHERE status = 'pending' AND attempts > 0",
        )
        .bind(&now)
        .execute(&self.pool)
        .await?;
        Ok(updated.rows_affected())
    }

    pub async fn failed_deliveries(&self, limit: i64) -> Result<Vec<FailedDelivery>, CoreError> {
        let limit = limit.clamp(0, 1000);
        Ok(sqlx::query_as::<_, FailedDelivery>(
            "SELECT qr.id,
                    qr.recipient,
                    qm.sender,
                    qr.attempts,
                    qr.last_error,
                    qr.updated_at
             FROM queue_recipients qr
             JOIN queue_messages qm ON qm.id = qr.queue_message_id
             WHERE qr.status = 'failed'
             ORDER BY qr.updated_at DESC
             LIMIT $1",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn recover(&self) -> Result<QueueRecovery, CoreError> {
        let queue_root = self.root.join("queue");
        let reader = match fs::read_dir(&queue_root).await {
            Ok(reader) => reader,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(QueueRecovery::default());
            }
            Err(error) => return Err(error.into()),
        };

        let known_blobs: HashSet<String> =
            sqlx::query_scalar("SELECT blob_path FROM queue_messages")
                .fetch_all(&self.pool)
                .await?
                .into_iter()
                .collect();

        let mut reader = reader;
        let mut removed = 0;
        while let Some(entry) = reader.next_entry().await? {
            if !entry.file_type().await?.is_file() {
                continue;
            }

            let file_name = entry.file_name();
            let blob_path = format!("queue/{}", file_name.to_string_lossy());
            if !known_blobs.contains(&blob_path) {
                fs::remove_file(entry.path()).await?;
                removed += 1;
            }
        }

        Ok(QueueRecovery {
            orphan_files_removed: removed,
        })
    }

    pub async fn enqueue(
        &self,
        mailbox_id: Option<&str>,
        sender: &str,
        raw_message: &[u8],
        recipients: &[String],
    ) -> Result<EnqueuedMessage, CoreError> {
        let sender = if sender.is_empty() {
            String::new()
        } else {
            normalize_email(sender)?
        };

        let mut seen = HashSet::new();
        let mut recipients = recipients
            .iter()
            .map(|recipient| normalize_email(recipient))
            .collect::<Result<Vec<_>, _>>()?;
        recipients.retain(|recipient| seen.insert(recipient.clone()));
        if recipients.is_empty() {
            return Err(CoreError::Validation(
                "at least one recipient is required".to_string(),
            ));
        }

        let id = Uuid::new_v4().to_string();
        let size_bytes = i64::try_from(raw_message.len())
            .map_err(|_| CoreError::Validation("message is too large".to_string()))?;
        let (file_path, blob_path) = self.write_queue_file(&id, raw_message).await?;
        let created_at = now_timestamp();

        let database_result: Result<(), CoreError> = async {
            let mut transaction = self.pool.begin().await?;
            sqlx::query(
                "INSERT INTO queue_messages
                 (id, mailbox_id, sender, blob_path, size_bytes, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(&id)
            .bind(mailbox_id)
            .bind(&sender)
            .bind(&blob_path)
            .bind(size_bytes)
            .bind(&created_at)
            .execute(&mut *transaction)
            .await?;

            for recipient in &recipients {
                sqlx::query(
                    "INSERT INTO queue_recipients
                     (id, queue_message_id, recipient, status, attempts, next_attempt_at, created_at, updated_at)
                     VALUES ($1, $2, $3, 'pending', 0, $4, $5, $6)",
                )
                .bind(Uuid::new_v4().to_string())
                .bind(&id)
                .bind(recipient)
                .bind(&created_at)
                .bind(&created_at)
                .bind(&created_at)
                .execute(&mut *transaction)
                .await?;
            }

            transaction.commit().await?;
            Ok(())
        }
        .await;

        if let Err(error) = database_result {
            let _ = fs::remove_file(&file_path).await;
            return Err(error);
        }

        Ok(EnqueuedMessage {
            id,
            recipients: recipients.len(),
        })
    }

    pub async fn claim_next(&self, lease: Duration) -> Result<Option<ClaimedDelivery>, CoreError> {
        let now = now_timestamp();
        let lease_until = timestamp_after(lease)?;
        let mut transaction = self.pool.begin().await?;

        let row = sqlx::query_as::<_, ClaimRow>(
            "SELECT qr.id AS recipient_id,
                    qr.queue_message_id,
                    qr.recipient,
                    qr.attempts,
                    qr.next_attempt_at,
                    qm.sender,
                    qm.mailbox_id,
                    qm.blob_path
             FROM queue_recipients qr
             JOIN queue_messages qm ON qm.id = qr.queue_message_id
             WHERE qr.status = 'pending' AND qr.next_attempt_at <= $1
             ORDER BY qr.next_attempt_at, qr.id
             LIMIT 1",
        )
        .bind(&now)
        .fetch_optional(&mut *transaction)
        .await?;

        let Some(row) = row else {
            transaction.commit().await?;
            return Ok(None);
        };

        let updated = sqlx::query(
            "UPDATE queue_recipients
             SET attempts = attempts + 1,
                 next_attempt_at = $1,
                 updated_at = $2
             WHERE id = $3
               AND status = 'pending'
               AND next_attempt_at = $4",
        )
        .bind(&lease_until)
        .bind(&now)
        .bind(&row.recipient_id)
        .bind(&row.next_attempt_at)
        .execute(&mut *transaction)
        .await?;

        if updated.rows_affected() == 0 {
            transaction.rollback().await?;
            return Ok(None);
        }

        transaction.commit().await?;
        Ok(Some(ClaimedDelivery {
            recipient_id: row.recipient_id,
            queue_message_id: row.queue_message_id,
            recipient: row.recipient,
            sender: row.sender,
            mailbox_id: row.mailbox_id,
            blob_path: row.blob_path,
            attempts: row.attempts + 1,
        }))
    }

    pub async fn mark_delivered(&self, recipient_id: &str) -> Result<(), CoreError> {
        let now = now_timestamp();
        let mut transaction = self.pool.begin().await?;

        let message = sqlx::query_as::<_, MessageRow>(
            "SELECT qr.queue_message_id, qm.blob_path
             FROM queue_recipients qr
             JOIN queue_messages qm ON qm.id = qr.queue_message_id
             WHERE qr.id = $1",
        )
        .bind(recipient_id)
        .fetch_optional(&mut *transaction)
        .await?
        .ok_or_else(|| CoreError::NotFound("queue recipient".to_string()))?;

        sqlx::query(
            "UPDATE queue_recipients
             SET status = 'delivered',
                 delivered_at = $1,
                 updated_at = $2,
                 last_error = NULL
             WHERE id = $3",
        )
        .bind(&now)
        .bind(&now)
        .bind(recipient_id)
        .execute(&mut *transaction)
        .await?;

        let remaining: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)
             FROM queue_recipients
             WHERE queue_message_id = $1 AND status <> 'delivered'",
        )
        .bind(&message.queue_message_id)
        .fetch_one(&mut *transaction)
        .await?;

        let remove_blob = remaining == 0;
        if remove_blob {
            sqlx::query("DELETE FROM queue_messages WHERE id = $1")
                .bind(&message.queue_message_id)
                .execute(&mut *transaction)
                .await?;
        }

        transaction.commit().await?;
        if remove_blob {
            let _ = fs::remove_file(self.root.join(&message.blob_path)).await;
        }

        Ok(())
    }

    pub async fn mark_retry(
        &self,
        recipient_id: &str,
        next_attempt_at: &str,
        error: &str,
    ) -> Result<(), CoreError> {
        let now = now_timestamp();
        let updated = sqlx::query(
            "UPDATE queue_recipients
             SET status = 'pending',
                 next_attempt_at = $1,
                 last_error = $2,
                 updated_at = $3
             WHERE id = $4",
        )
        .bind(next_attempt_at)
        .bind(truncate_error(error))
        .bind(&now)
        .bind(recipient_id)
        .execute(&self.pool)
        .await?;

        if updated.rows_affected() == 0 {
            return Err(CoreError::NotFound("queue recipient".to_string()));
        }

        Ok(())
    }

    pub async fn mark_failed(&self, recipient_id: &str, error: &str) -> Result<(), CoreError> {
        let now = now_timestamp();
        let updated = sqlx::query(
            "UPDATE queue_recipients
             SET status = 'failed',
                 last_error = $1,
                 updated_at = $2
             WHERE id = $3",
        )
        .bind(truncate_error(error))
        .bind(&now)
        .bind(recipient_id)
        .execute(&self.pool)
        .await?;

        if updated.rows_affected() == 0 {
            return Err(CoreError::NotFound("queue recipient".to_string()));
        }

        Ok(())
    }

    async fn write_queue_file(
        &self,
        id: &str,
        raw_message: &[u8],
    ) -> Result<(PathBuf, String), CoreError> {
        let temporary_root = self.root.join("tmp");
        let queue_root = self.root.join("queue");
        fs::create_dir_all(&temporary_root).await?;
        fs::create_dir_all(&queue_root).await?;

        let temporary_path = temporary_root.join(format!("queue-{id}.eml"));
        let final_path = queue_root.join(format!("{id}.eml"));
        {
            let mut file = fs::File::create(&temporary_path).await?;
            {
                use tokio::io::AsyncWriteExt;
                file.write_all(raw_message).await?;
                file.flush().await?;
            }
            file.sync_all().await?;
        }

        if let Err(error) = fs::rename(&temporary_path, &final_path).await {
            let _ = fs::remove_file(&temporary_path).await;
            return Err(error.into());
        }

        sync_directory(&queue_root).await?;
        Ok((final_path, format!("queue/{id}.eml")))
    }
}

fn truncate_error(error: &str) -> String {
    error.chars().take(1024).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{accounts, config::Config, db};

    struct Fixture {
        _directory: tempfile::TempDir,
        queue: DeliveryQueue,
        pool: AnyPool,
    }

    async fn fixture() -> Fixture {
        let directory = tempfile::tempdir().unwrap();
        let config = Config {
            data_dir: directory.path().to_path_buf(),
            ..Config::default()
        };
        let pool = db::connect(&config).await.unwrap();
        accounts::create_domain(&pool, "example.test")
            .await
            .unwrap();
        let mailbox = accounts::create_mailbox(
            &pool,
            "example.test",
            "sales",
            "another long mailbox password",
            None,
            None,
        )
        .await
        .unwrap();
        let queue = DeliveryQueue::new(pool.clone(), directory.path());
        queue
            .enqueue(
                Some(&mailbox.id),
                "sales@example.test",
                b"Subject: test\r\n\r\nbody",
                &["a@example.test".to_string(), "a@example.test".to_string()],
            )
            .await
            .unwrap();
        Fixture {
            _directory: directory,
            queue,
            pool,
        }
    }

    #[tokio::test]
    async fn enqueue_deduplicates_and_persists_message_data() {
        let fixture = fixture().await;
        let message_id: String = sqlx::query_scalar("SELECT id FROM queue_messages")
            .fetch_one(&fixture.pool)
            .await
            .unwrap();
        let blob_path: String = sqlx::query_scalar("SELECT blob_path FROM queue_messages")
            .fetch_one(&fixture.pool)
            .await
            .unwrap();
        let recipients: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM queue_recipients")
            .fetch_one(&fixture.pool)
            .await
            .unwrap();

        assert_eq!(recipients, 1);
        assert_eq!(
            tokio::fs::read(fixture.queue.root().join(&blob_path))
                .await
                .unwrap(),
            b"Subject: test\r\n\r\nbody"
        );
        assert_eq!(message_id.len(), 36);
    }

    #[tokio::test]
    async fn claims_deliveries_and_honours_retry_times() {
        let fixture = fixture().await;
        let lease = Duration::from_secs(60);
        let claimed = fixture.queue.claim_next(lease).await.unwrap().unwrap();
        assert_eq!(claimed.attempts, 1);
        assert!(fixture.queue.claim_next(lease).await.unwrap().is_none());

        fixture
            .queue
            .mark_retry(
                &claimed.recipient_id,
                &timestamp_after(Duration::from_secs(3600)).unwrap(),
                "temporary failure",
            )
            .await
            .unwrap();
        assert!(fixture.queue.claim_next(lease).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn delivering_the_last_recipient_removes_the_queue_message_and_blob() {
        let fixture = fixture().await;
        let claimed = fixture
            .queue
            .claim_next(Duration::from_secs(60))
            .await
            .unwrap()
            .unwrap();
        let blob_path = fixture.queue.root().join(&claimed.blob_path);
        fixture
            .queue
            .mark_delivered(&claimed.recipient_id)
            .await
            .unwrap();

        let messages: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM queue_messages")
            .fetch_one(&fixture.pool)
            .await
            .unwrap();
        assert_eq!(messages, 0);
        assert!(!blob_path.exists());
    }

    #[tokio::test]
    async fn failed_recipient_keeps_the_queue_entry_for_visibility() {
        let fixture = fixture().await;
        let claimed = fixture
            .queue
            .claim_next(Duration::from_secs(60))
            .await
            .unwrap()
            .unwrap();
        fixture
            .queue
            .mark_failed(&claimed.recipient_id, "permanent failure")
            .await
            .unwrap();

        let status: String = sqlx::query_scalar("SELECT status FROM queue_recipients")
            .fetch_one(&fixture.pool)
            .await
            .unwrap();
        assert_eq!(status, "failed");
        assert!(fixture.queue.root().join(&claimed.blob_path).exists());
    }

    #[tokio::test]
    async fn recovery_removes_orphaned_queue_files_only() {
        let fixture = fixture().await;
        let blob_path: String = sqlx::query_scalar("SELECT blob_path FROM queue_messages")
            .fetch_one(&fixture.pool)
            .await
            .unwrap();
        let orphan = fixture.queue.root().join("queue").join("orphan.eml");
        tokio::fs::write(&orphan, b"orphan").await.unwrap();

        let recovery = fixture.queue.recover().await.unwrap();

        assert_eq!(recovery.orphan_files_removed, 1);
        assert!(!orphan.exists());
        assert!(fixture.queue.root().join(&blob_path).exists());
    }

    #[tokio::test]
    async fn stats_and_failed_delivery_listing_reflect_queue_state() {
        let fixture = fixture().await;
        let stats = fixture.queue.stats().await.unwrap();
        assert_eq!(stats.pending, 1);
        assert_eq!(stats.active, 1);
        assert_eq!(stats.deferred, 0);
        assert_eq!(stats.delivered, 0);
        assert_eq!(stats.failed, 0);
        assert_eq!(stats.messages, 1);
        assert!(stats.bytes > 0);
        assert!(
            fixture
                .queue
                .failed_deliveries(10)
                .await
                .unwrap()
                .is_empty()
        );

        let claimed = fixture
            .queue
            .claim_next(Duration::from_secs(60))
            .await
            .unwrap()
            .unwrap();
        fixture
            .queue
            .mark_failed(&claimed.recipient_id, "550 temporary")
            .await
            .unwrap();

        let stats = fixture.queue.stats().await.unwrap();
        assert_eq!(stats.pending, 0);
        assert_eq!(stats.failed, 1);
        assert_eq!(stats.messages, 1);
        let failed = fixture.queue.failed_deliveries(10).await.unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].recipient, "a@example.test");
        assert_eq!(failed[0].sender, "sales@example.test");
        assert_eq!(failed[0].attempts, 1);
        assert_eq!(failed[0].last_error.as_deref(), Some("550 temporary"));
    }

    #[tokio::test]
    async fn queue_management_actions_update_recipients() {
        let fixture = fixture().await;
        let claimed = fixture
            .queue
            .claim_next(Duration::from_secs(60))
            .await
            .unwrap()
            .unwrap();
        fixture
            .queue
            .mark_failed(&claimed.recipient_id, "550 rejected")
            .await
            .unwrap();

        let entries = fixture.queue.entries(10).await.unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, "failed");
        assert_eq!(entries[0].recipient, "a@example.test");
        assert_eq!(entries[0].sender, "sales@example.test");
        assert_eq!(entries[0].attempts, 1);

        fixture
            .queue
            .retry_recipient(&claimed.recipient_id)
            .await
            .unwrap();
        let stats = fixture.queue.stats().await.unwrap();
        assert_eq!(stats.pending, 1);
        assert_eq!(stats.active, 1);
        assert_eq!(stats.deferred, 0);
        let claimed_again = fixture
            .queue
            .claim_next(Duration::from_secs(60))
            .await
            .unwrap()
            .unwrap();
        let future =
            (Utc::now() + ChronoDuration::minutes(10)).to_rfc3339_opts(SecondsFormat::Millis, true);
        fixture
            .queue
            .mark_retry(&claimed_again.recipient_id, &future, "421 retry")
            .await
            .unwrap();
        let stats = fixture.queue.stats().await.unwrap();
        assert_eq!(stats.active, 0);
        assert_eq!(stats.deferred, 1);
        assert_eq!(fixture.queue.flush_deferred().await.unwrap(), 1);

        let removed = fixture
            .queue
            .delete_recipient(&claimed.recipient_id)
            .await
            .unwrap();
        assert!(removed);
        assert!(!fixture.queue.root().join(&claimed.blob_path).exists());
        let stats = fixture.queue.stats().await.unwrap();
        assert_eq!(stats.messages, 0);
        assert_eq!(stats.pending, 0);
        assert_eq!(stats.failed, 0);
        assert!(fixture.queue.entries(10).await.unwrap().is_empty());
    }
}
