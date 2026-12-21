use std::time::Duration;

use rustwood_core::{
    accounts,
    config::Config,
    db,
    mailstore::{FLAG_SEEN, MessageStore},
    rate_limit::AuthLimiter,
};
use rustwood_imap::{ImapContext, ImapServer};
use rustwood_server::imap_import::{ImapImportOptions, ImapSecurity, import_from_imap};

const SOURCE_PASSWORD: &str = "source mailbox password";
const TARGET_PASSWORD: &str = "target mailbox password";

#[tokio::test]
async fn imports_imap_messages_flags_and_internal_date() {
    let source_dir = tempfile::tempdir().unwrap();
    let source_config = Config {
        data_dir: source_dir.path().to_path_buf(),
        ..Default::default()
    };
    let source_pool = db::connect(&source_config).await.unwrap();
    accounts::create_domain(&source_pool, "example.test")
        .await
        .unwrap();
    let source_mailbox = accounts::create_mailbox(
        &source_pool,
        "example.test",
        "source",
        SOURCE_PASSWORD,
        None,
        None,
    )
    .await
    .unwrap();
    let source_store = MessageStore::new(source_pool.clone(), source_dir.path());
    let source_inbox = source_store
        .folder_by_name(&source_mailbox.id, "INBOX")
        .await
        .unwrap()
        .unwrap();
    source_store
        .append_message_at(
            &source_mailbox.id,
            &source_inbox.id,
            b"Subject: imported\r\n\r\nbody",
            &[FLAG_SEEN.to_string()],
            "2020-01-02T03:04:05.000Z",
        )
        .await
        .unwrap();

    let source_context = ImapContext {
        hostname: "imap.example.test".to_string(),
        pool: source_pool.clone(),
        store: source_store,
        max_message_bytes: 1024 * 1024,
        max_connections: 16,
        idle_poll_interval: Duration::from_secs(1),
        tls: None,
        auth_limiter: AuthLimiter::default(),
    };
    let source_server = ImapServer::bind("127.0.0.1:0".parse().unwrap(), source_context)
        .await
        .unwrap();
    let source_address = source_server.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = source_server.serve().await;
    });

    let target_dir = tempfile::tempdir().unwrap();
    let target_config = Config {
        data_dir: target_dir.path().to_path_buf(),
        ..Default::default()
    };
    let target_pool = db::connect(&target_config).await.unwrap();
    accounts::create_domain(&target_pool, "example.test")
        .await
        .unwrap();
    let target_mailbox = accounts::create_mailbox(
        &target_pool,
        "example.test",
        "target",
        TARGET_PASSWORD,
        None,
        None,
    )
    .await
    .unwrap();
    let target_store = MessageStore::new(target_pool.clone(), target_dir.path());

    let report = import_from_imap(
        &target_store,
        &target_mailbox,
        ImapImportOptions {
            host: "127.0.0.1".to_string(),
            port: source_address.port(),
            username: "source@example.test".to_string(),
            password: SOURCE_PASSWORD.to_string(),
            security: ImapSecurity::Plaintext,
            insecure: false,
            folder: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(report.fetched, 1);
    assert_eq!(report.imported, 1);

    let target_inbox = target_store
        .folder_by_name(&target_mailbox.id, "INBOX")
        .await
        .unwrap()
        .unwrap();
    let messages = target_store
        .list_messages(&target_mailbox.id, &target_inbox.id)
        .await
        .unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].internal_date, "2020-01-02T03:04:05.000Z");
    assert!(messages[0].flags.contains(&FLAG_SEEN.to_string()));

    source_pool.close().await;
    target_pool.close().await;
}
