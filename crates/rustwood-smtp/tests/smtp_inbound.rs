use std::{net::SocketAddr, time::Duration};

use rustwood_core::{
    accounts, config::Config, db, mailstore::MessageStore, metrics, queue::DeliveryQueue,
    rate_limit::AuthLimiter, routing,
};
use rustwood_smtp::{SmtpContext, SmtpServer};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{
        TcpStream,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    },
};

const ADMIN_PASSWORD: &str = "correct horse battery staple";
const MAILBOX_PASSWORD: &str = "another long mailbox password";

struct TestServer {
    _directory: tempfile::TempDir,
    pool: sqlx::AnyPool,
    store: MessageStore,
    mailbox_id: String,
    inbox_id: String,
    address: SocketAddr,
}

async fn start_server(max_message_bytes: usize) -> TestServer {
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
    let mailbox =
        accounts::create_mailbox(&pool, "example.test", "sales", MAILBOX_PASSWORD, None, None)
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
        hostname: "mx.example.test".to_string(),
        pool: pool.clone(),
        store: store.clone(),
        delivery_queue,
        max_message_bytes,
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

    TestServer {
        _directory: directory,
        pool,
        store,
        mailbox_id: mailbox.id,
        inbox_id: inbox.id,
        address,
    }
}

struct SmtpClient {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
}

impl SmtpClient {
    async fn connect(address: SocketAddr) -> Self {
        let stream = TcpStream::connect(address).await.unwrap();
        let (read_half, write_half) = stream.into_split();
        Self {
            reader: BufReader::new(read_half),
            writer: write_half,
        }
    }

    async fn read_response(&mut self) -> (u16, Vec<String>) {
        let mut lines = Vec::new();

        loop {
            let mut line = String::new();
            let read = self.reader.read_line(&mut line).await.unwrap();
            assert!(read > 0, "server closed the connection");

            let line = line.trim_end_matches(['\r', '\n']).to_string();
            assert!(line.len() >= 4, "malformed response: {line:?}");
            let code = line[..3].parse::<u16>().unwrap();
            lines.push(line.clone());

            match line.as_bytes()[3] {
                b' ' => return (code, lines),
                b'-' => continue,
                _ => panic!("malformed response separator: {line:?}"),
            }
        }
    }

    async fn command(&mut self, command: &str) -> (u16, Vec<String>) {
        self.writer
            .write_all(format!("{command}\r\n").as_bytes())
            .await
            .unwrap();
        self.writer.flush().await.unwrap();
        self.read_response().await
    }

    async fn write_raw(&mut self, data: &str) {
        self.writer.write_all(data.as_bytes()).await.unwrap();
        self.writer.flush().await.unwrap();
    }
}

#[tokio::test]
async fn smtp_accepts_mail_for_a_local_mailbox() {
    let server = start_server(1024 * 1024).await;
    let mut client = SmtpClient::connect(server.address).await;

    let (code, _) = client.read_response().await;
    assert_eq!(code, 220);

    let (code, lines) = client.command("EHLO client.example.test").await;
    assert_eq!(code, 250);
    assert!(lines.iter().any(|line| line.contains("SIZE")));

    let (code, _) = client.command("MAIL FROM:<sender@example.test>").await;
    assert_eq!(code, 250);

    let (code, _) = client.command("RCPT TO:<Sales@Example.Test>").await;
    assert_eq!(code, 250);

    let (code, _) = client.command("DATA").await;
    assert_eq!(code, 354);

    let message = concat!(
        "Subject: Hello\r\n",
        "From: sender@example.test\r\n",
        "To: sales@example.test\r\n",
        "\r\n",
        "first line\r\n",
        "..dotted line\r\n",
        ".\r\n"
    );
    client.write_raw(message).await;

    let (code, _) = client.read_response().await;
    assert_eq!(code, 250);

    let (code, _) = client.command("QUIT").await;
    assert_eq!(code, 221);

    let messages = server
        .store
        .list_messages(&server.mailbox_id, &server.inbox_id)
        .await
        .unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].uid, 1);
    assert!(messages[0].flags.is_empty());

    let expected = concat!(
        "Subject: Hello\r\n",
        "From: sender@example.test\r\n",
        "To: sales@example.test\r\n",
        "\r\n",
        "first line\r\n",
        ".dotted line\r\n"
    );
    assert_eq!(
        server.store.read_message(&messages[0]).await.unwrap(),
        expected.as_bytes()
    );
    assert_eq!(messages[0].size_bytes, expected.len() as i64);
    let totals = metrics::totals(&server.pool, 1).await.unwrap();
    assert_eq!(totals.inbound_messages, 1);
    assert_eq!(totals.inbound_bytes, expected.len() as i64);
}

#[tokio::test]
async fn smtp_rejects_unknown_recipients_and_does_not_relay() {
    let server = start_server(1024 * 1024).await;
    let mut client = SmtpClient::connect(server.address).await;

    assert_eq!(client.read_response().await.0, 220);

    assert_eq!(
        client.command("MAIL FROM:<sender@example.test>").await.0,
        503
    );

    assert_eq!(client.command("EHLO client.example.test").await.0, 250);
    assert_eq!(
        client.command("MAIL FROM:<sender@example.test>").await.0,
        250
    );

    assert_eq!(
        client.command("RCPT TO:<someone@external.test>").await.0,
        550
    );
    assert_eq!(
        client.command("RCPT TO:<missing@example.test>").await.0,
        550
    );
    assert_eq!(client.command("RSET").await.0, 250);
    assert_eq!(client.command("QUIT").await.0, 221);

    let messages = server
        .store
        .list_messages(&server.mailbox_id, &server.inbox_id)
        .await
        .unwrap();
    assert!(messages.is_empty());
}

#[tokio::test]
async fn smtp_rejects_messages_over_the_size_limit() {
    let server = start_server(1024).await;
    let mut client = SmtpClient::connect(server.address).await;

    assert_eq!(client.read_response().await.0, 220);
    assert_eq!(client.command("EHLO client.example.test").await.0, 250);

    assert_eq!(
        client
            .command("MAIL FROM:<sender@example.test> SIZE=2048")
            .await
            .0,
        552
    );
    assert_eq!(
        client.command("MAIL FROM:<sender@example.test>").await.0,
        250
    );
    assert_eq!(client.command("RCPT TO:<sales@example.test>").await.0, 250);
    assert_eq!(client.command("DATA").await.0, 354);

    let body = format!("Subject: large\r\n\r\n{}\r\n.\r\n", "a".repeat(2048));
    client.write_raw(&body).await;
    assert_eq!(client.read_response().await.0, 552);
    assert_eq!(client.command("QUIT").await.0, 221);

    let messages = server
        .store
        .list_messages(&server.mailbox_id, &server.inbox_id)
        .await
        .unwrap();
    assert!(messages.is_empty());
}

#[tokio::test]
async fn smtp_routes_aliases_catch_all_and_forwarding() {
    let server = start_server(1024 * 1024).await;

    routing::create_alias(
        &server.pool,
        "example.test",
        "info",
        Some(&server.mailbox_id),
        None,
    )
    .await
    .unwrap();
    routing::create_alias(
        &server.pool,
        "example.test",
        "partners",
        None,
        Some("partner@external.test"),
    )
    .await
    .unwrap();
    routing::create_forwarding_rule(
        &server.pool,
        &server.mailbox_id,
        "archive@external.test",
        true,
    )
    .await
    .unwrap();

    let catch_all = accounts::create_mailbox(
        &server.pool,
        "example.test",
        "catchall",
        MAILBOX_PASSWORD,
        None,
        None,
    )
    .await
    .unwrap();
    routing::set_catch_all(&server.pool, "example.test", Some(&catch_all.id))
        .await
        .unwrap();

    let mut client = SmtpClient::connect(server.address).await;
    let (code, _) = client.read_response().await;
    assert_eq!(code, 220);
    let (code, _) = client.command("EHLO client.example.test").await;
    assert_eq!(code, 250);
    let (code, _) = client.command("MAIL FROM:<sender@example.test>").await;
    assert_eq!(code, 250);
    for recipient in [
        "info@example.test",
        "partners@example.test",
        "unknown@example.test",
    ] {
        let (code, _) = client.command(&format!("RCPT TO:<{recipient}>")).await;
        assert_eq!(code, 250, "recipient {recipient} should be accepted");
    }

    let (code, _) = client.command("DATA").await;
    assert_eq!(code, 354);
    client
        .write_raw(concat!(
            "Subject: Routing test\r\n",
            "From: sender@example.test\r\n",
            "To: info@example.test\r\n",
            "\r\n",
            "routing body\r\n",
            ".\r\n"
        ))
        .await;
    let (code, _) = client.read_response().await;
    assert_eq!(code, 250);
    let (code, _) = client.command("QUIT").await;
    assert_eq!(code, 221);

    let sales_messages = server
        .store
        .list_messages(&server.mailbox_id, &server.inbox_id)
        .await
        .unwrap();
    assert_eq!(sales_messages.len(), 1);

    let catch_all_inbox = server
        .store
        .folder_by_name(&catch_all.id, "INBOX")
        .await
        .unwrap()
        .unwrap();
    let catch_all_messages = server
        .store
        .list_messages(&catch_all.id, &catch_all_inbox.id)
        .await
        .unwrap();
    assert_eq!(catch_all_messages.len(), 1);

    let recipients: Vec<String> =
        sqlx::query_scalar("SELECT recipient FROM queue_recipients ORDER BY recipient")
            .fetch_all(&server.pool)
            .await
            .unwrap();
    assert_eq!(
        recipients,
        vec!["archive@external.test", "partner@external.test"]
    );
}
