use std::{net::SocketAddr, sync::Arc, time::Duration};

use async_trait::async_trait;
use rustwood_core::{
    accounts, config::Config, db, mailstore::MessageStore, metrics, queue::DeliveryQueue,
    rate_limit::AuthLimiter,
};
use rustwood_delivery::{DeliveryWorker, DeliveryWorkerConfig, MailResolver, ResolverError};
use rustwood_smtp::{SmtpContext, SmtpServer};
use sqlx::AnyPool;
use tokio::net::TcpListener;

const MAILBOX_PASSWORD: &str = "another long mailbox password";
const MESSAGE: &[u8] = concat!(
    "From: Sales <sales@local.test>\r\n",
    "To: User <user@remote.test>\r\n",
    "Subject: delivery test\r\n",
    "Date: Tue, 16 Dec 2025 10:00:00 +0000\r\n",
    "Message-ID: <delivery@local.test>\r\n",
    "\r\n",
    "Remote body\r\n"
)
.as_bytes();

struct StaticResolver {
    hosts: Vec<String>,
}

#[async_trait]
impl MailResolver for StaticResolver {
    async fn resolve_mx(&self, _domain: &str) -> Result<Vec<String>, ResolverError> {
        Ok(self.hosts.clone())
    }
}

struct WorkerFixture {
    _directory: tempfile::TempDir,
    pool: AnyPool,
    store: MessageStore,
    queue: DeliveryQueue,
    mailbox_id: String,
    inbox_id: String,
}

async fn worker_fixture() -> WorkerFixture {
    let directory = tempfile::tempdir().unwrap();
    let config = Config {
        data_dir: directory.path().to_path_buf(),
        ..Config::default()
    };
    let pool = db::connect(&config).await.unwrap();
    accounts::create_domain(&pool, "local.test").await.unwrap();
    let mailbox =
        accounts::create_mailbox(&pool, "local.test", "sales", MAILBOX_PASSWORD, None, None)
            .await
            .unwrap();
    let store = MessageStore::new(pool.clone(), directory.path());
    let inbox = store
        .folder_by_name(&mailbox.id, "INBOX")
        .await
        .unwrap()
        .unwrap();
    let queue = DeliveryQueue::new(pool.clone(), directory.path());
    WorkerFixture {
        _directory: directory,
        pool,
        store,
        queue,
        mailbox_id: mailbox.id,
        inbox_id: inbox.id,
    }
}

fn worker_config(smtp_port: u16) -> DeliveryWorkerConfig {
    DeliveryWorkerConfig {
        poll_interval: Duration::from_millis(10),
        lease: Duration::from_secs(60),
        max_attempts: 3,
        smtp_port,
        retry_base: Duration::from_secs(1),
    }
}

fn worker(fixture: &WorkerFixture, hosts: Vec<String>, smtp_port: u16) -> DeliveryWorker {
    DeliveryWorker::new(
        fixture.queue.clone(),
        fixture.pool.clone(),
        fixture.store.clone(),
        "rustwood.test".to_string(),
        Arc::new(StaticResolver { hosts }),
        worker_config(smtp_port),
    )
}

struct RemoteServer {
    _directory: tempfile::TempDir,
    store: MessageStore,
    mailbox_id: String,
    inbox_id: String,
    address: SocketAddr,
}

async fn remote_server() -> RemoteServer {
    let directory = tempfile::tempdir().unwrap();
    let config = Config {
        data_dir: directory.path().to_path_buf(),
        ..Config::default()
    };
    let pool = db::connect(&config).await.unwrap();
    accounts::create_domain(&pool, "remote.test").await.unwrap();
    let mailbox =
        accounts::create_mailbox(&pool, "remote.test", "user", MAILBOX_PASSWORD, None, None)
            .await
            .unwrap();
    let store = MessageStore::new(pool.clone(), directory.path());
    let delivery_queue = DeliveryQueue::new(pool.clone(), directory.path());
    let inbox = store
        .folder_by_name(&mailbox.id, "INBOX")
        .await
        .unwrap()
        .unwrap();
    let context = SmtpContext {
        hostname: "remote.test".to_string(),
        pool,
        store: store.clone(),
        delivery_queue,
        max_message_bytes: 1024 * 1024,
        command_timeout: Duration::from_secs(10),
        max_connections: 16,
        tls: None,
        auth_limiter: AuthLimiter::default(),
    };
    let server = SmtpServer::bind("127.0.0.1:0".parse().unwrap(), context)
        .await
        .unwrap();
    let address = server.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = server.serve().await;
    });

    RemoteServer {
        _directory: directory,
        store,
        mailbox_id: mailbox.id,
        inbox_id: inbox.id,
        address,
    }
}

#[tokio::test]
async fn local_recipients_are_delivered_to_the_mailbox() {
    let fixture = worker_fixture().await;
    fixture
        .queue
        .enqueue(
            Some(&fixture.mailbox_id),
            "sales@local.test",
            MESSAGE,
            &["sales@local.test".to_string()],
        )
        .await
        .unwrap();
    let worker = worker(&fixture, Vec::new(), 25);

    assert!(worker.deliver_next().await.unwrap());

    let messages = fixture
        .store
        .list_messages(&fixture.mailbox_id, &fixture.inbox_id)
        .await
        .unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(
        fixture.store.read_message(&messages[0]).await.unwrap(),
        MESSAGE
    );
    let queued: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM queue_recipients")
        .fetch_one(&fixture.pool)
        .await
        .unwrap();
    assert_eq!(queued, 0);
    let totals = metrics::totals(&fixture.pool, 1).await.unwrap();
    assert_eq!(totals.delivered_messages, 1);
}

#[tokio::test]
async fn remote_recipients_are_delivered_over_smtp() {
    let fixture = worker_fixture().await;
    let remote = remote_server().await;
    let dkim = rustwood_core::dkim::generate_dkim_key(&fixture.pool, "local.test")
        .await
        .unwrap();
    fixture
        .queue
        .enqueue(
            Some(&fixture.mailbox_id),
            "sales@local.test",
            MESSAGE,
            &["user@remote.test".to_string()],
        )
        .await
        .unwrap();
    let worker = worker(
        &fixture,
        vec!["127.0.0.1".to_string()],
        remote.address.port(),
    );

    assert!(worker.deliver_next().await.unwrap());

    let messages = remote
        .store
        .list_messages(&remote.mailbox_id, &remote.inbox_id)
        .await
        .unwrap();
    assert_eq!(messages.len(), 1);
    let delivered = remote.store.read_message(&messages[0]).await.unwrap();
    let delivered_text = String::from_utf8(delivered.clone()).unwrap();
    assert!(delivered_text.starts_with("DKIM-Signature: "));
    assert!(delivered_text.contains("d=local.test"));
    assert!(delivered_text.contains(&format!("s={}", dkim.selector)));
    assert!(delivered.ends_with(MESSAGE));
    let queued: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM queue_recipients")
        .fetch_one(&fixture.pool)
        .await
        .unwrap();
    assert_eq!(queued, 0);
}

#[tokio::test]
async fn permanent_remote_failures_enqueue_a_bounce_for_the_sender() {
    let fixture = worker_fixture().await;
    let remote = remote_server().await;
    fixture
        .queue
        .enqueue(
            Some(&fixture.mailbox_id),
            "sales@local.test",
            MESSAGE,
            &["missing@remote.test".to_string()],
        )
        .await
        .unwrap();
    let worker = worker(
        &fixture,
        vec!["127.0.0.1".to_string()],
        remote.address.port(),
    );

    assert!(worker.deliver_next().await.unwrap());

    let failed: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM queue_recipients WHERE status = 'failed'")
            .fetch_one(&fixture.pool)
            .await
            .unwrap();
    assert_eq!(failed, 1);
    let bounce_sender: String =
        sqlx::query_scalar("SELECT sender FROM queue_messages WHERE sender = ''")
            .fetch_one(&fixture.pool)
            .await
            .unwrap();
    assert_eq!(bounce_sender, "");

    assert!(worker.deliver_next().await.unwrap());
    let messages = fixture
        .store
        .list_messages(&fixture.mailbox_id, &fixture.inbox_id)
        .await
        .unwrap();
    assert_eq!(messages.len(), 1);
    let dsn = fixture.store.read_message(&messages[0]).await.unwrap();
    let dsn_text = String::from_utf8(dsn).unwrap();
    assert!(dsn_text.starts_with("From: MAILER-DAEMON@rustwood.test\r\n"));
    assert!(dsn_text.contains("Subject: Delivery Status Notification (Failure)"));
    assert!(dsn_text.contains("Final-Recipient: rfc822; missing@remote.test"));
    assert!(dsn_text.contains("Action: failed"));
    assert!(dsn_text.contains("Subject: delivery test"));
}

#[tokio::test]
async fn empty_sender_failures_do_not_generate_bounces() {
    let fixture = worker_fixture().await;
    let remote = remote_server().await;
    fixture
        .queue
        .enqueue(None, "", MESSAGE, &["missing@remote.test".to_string()])
        .await
        .unwrap();
    let worker = worker(
        &fixture,
        vec!["127.0.0.1".to_string()],
        remote.address.port(),
    );

    assert!(worker.deliver_next().await.unwrap());
    assert!(!worker.deliver_next().await.unwrap());

    let pending: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM queue_recipients WHERE status = 'pending'")
            .fetch_one(&fixture.pool)
            .await
            .unwrap();
    assert_eq!(pending, 0);
    let messages: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM queue_messages")
        .fetch_one(&fixture.pool)
        .await
        .unwrap();
    assert_eq!(messages, 1);
}

#[tokio::test]
async fn unknown_local_recipients_fail_permanently() {
    let fixture = worker_fixture().await;
    fixture
        .queue
        .enqueue(
            Some(&fixture.mailbox_id),
            "sales@local.test",
            MESSAGE,
            &["missing@local.test".to_string()],
        )
        .await
        .unwrap();
    let worker = worker(&fixture, Vec::new(), 25);

    assert!(worker.deliver_next().await.unwrap());

    let status: String = sqlx::query_scalar("SELECT status FROM queue_recipients")
        .fetch_one(&fixture.pool)
        .await
        .unwrap();
    assert_eq!(status, "failed");
}

#[tokio::test]
async fn connection_failures_are_retried() {
    let fixture = worker_fixture().await;
    fixture
        .queue
        .enqueue(
            Some(&fixture.mailbox_id),
            "sales@local.test",
            MESSAGE,
            &["user@remote.test".to_string()],
        )
        .await
        .unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_port = listener.local_addr().unwrap().port();
    drop(listener);

    let worker = worker(&fixture, vec!["127.0.0.1".to_string()], closed_port);
    assert!(worker.deliver_next().await.unwrap());

    let (status, attempts): (String, i64) =
        sqlx::query_as("SELECT status, attempts FROM queue_recipients")
            .fetch_one(&fixture.pool)
            .await
            .unwrap();
    assert_eq!(status, "pending");
    assert_eq!(attempts, 1);
}
