use std::{net::SocketAddr, sync::Arc, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
use rustwood_core::{
    accounts, config::Config, db, mailstore::MessageStore, queue::DeliveryQueue,
    rate_limit::AuthLimiter,
};
use rustwood_smtp::{SmtpContext, SmtpServer};
use rustwood_tls::{TlsAcceptor, acceptor, load_server_config};
use sqlx::AnyPool;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};
use tokio_rustls::{TlsConnector, client::TlsStream};

const MAILBOX_PASSWORD: &str = "another long mailbox password";

struct Fixture {
    _directory: tempfile::TempDir,
    pool: AnyPool,
    store: MessageStore,
    mailbox_id: String,
    inbox_id: String,
    address: SocketAddr,
    client_config: Arc<ClientConfig>,
}

async fn make_tls() -> (TlsAcceptor, Arc<ClientConfig>) {
    let directory = tempfile::tempdir().unwrap();
    let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let cert_path = directory.path().join("cert.pem");
    let key_path = directory.path().join("key.pem");
    std::fs::write(&cert_path, generated.cert.pem()).unwrap();
    std::fs::write(&key_path, generated.signing_key.serialize_pem()).unwrap();

    let server_config = load_server_config(&cert_path, &key_path).unwrap();
    let acceptor = acceptor(server_config);

    let mut roots = RootCertStore::empty();
    roots.add(generated.cert.der().clone()).unwrap();
    let client_config = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();

    (acceptor, Arc::new(client_config))
}

async fn start_server(implicit_tls: bool, submission: bool) -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    let config = Config {
        data_dir: directory.path().to_path_buf(),
        ..Config::default()
    };
    let pool = db::connect(&config).await.unwrap();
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

    let (tls_acceptor, client_config) = make_tls().await;
    let context = SmtpContext {
        hostname: "mx.example.test".to_string(),
        pool: pool.clone(),
        store: store.clone(),
        delivery_queue: delivery_queue.clone(),
        max_message_bytes: 1024 * 1024,
        command_timeout: Duration::from_secs(10),
        max_connections: 16,
        tls: Some(tls_acceptor),
        auth_limiter: AuthLimiter::default(),
    };
    let server = if implicit_tls {
        assert!(submission);
        SmtpServer::bind_submission_tls("127.0.0.1:0".parse().unwrap(), context)
            .await
            .unwrap()
    } else if submission {
        SmtpServer::bind_submission("127.0.0.1:0".parse().unwrap(), context)
            .await
            .unwrap()
    } else {
        SmtpServer::bind("127.0.0.1:0".parse().unwrap(), context)
            .await
            .unwrap()
    };
    let address = server.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = server.serve().await;
    });

    Fixture {
        _directory: directory,
        pool,
        store,
        mailbox_id: mailbox.id,
        inbox_id: inbox.id,
        address,
        client_config,
    }
}

struct SmtpClient<S> {
    stream: S,
    buffer: Vec<u8>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> SmtpClient<S> {
    fn new(stream: S) -> Self {
        Self {
            stream,
            buffer: Vec::new(),
        }
    }

    async fn read_line(&mut self) -> Option<String> {
        loop {
            if let Some(index) = self.buffer.iter().position(|byte| *byte == b'\n') {
                let mut line = self.buffer[..index].to_vec();
                self.buffer.drain(..=index);
                if line.ends_with(b"\r") {
                    line.pop();
                }
                return Some(String::from_utf8_lossy(&line).into_owned());
            }

            let mut chunk = [0u8; 4096];
            let read = self.stream.read(&mut chunk).await.unwrap();
            if read == 0 {
                return None;
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }

    async fn read_response(&mut self) -> (u16, Vec<String>) {
        let mut lines = Vec::new();
        loop {
            let line = self
                .read_line()
                .await
                .expect("server closed the connection");
            assert!(line.len() >= 4, "malformed SMTP response: {line:?}");
            let code = line[..3].parse::<u16>().unwrap();
            lines.push(line.clone());
            match line.as_bytes()[3] {
                b' ' => return (code, lines),
                b'-' => continue,
                _ => panic!("malformed SMTP response separator: {line:?}"),
            }
        }
    }

    async fn command(&mut self, command: &str) -> (u16, Vec<String>) {
        self.stream
            .write_all(format!("{command}\r\n").as_bytes())
            .await
            .unwrap();
        self.stream.flush().await.unwrap();
        self.read_response().await
    }

    async fn write_raw(&mut self, data: &str) {
        self.stream.write_all(data.as_bytes()).await.unwrap();
        self.stream.flush().await.unwrap();
    }

    async fn authenticate_plain(&mut self, email: &str, password: &str) {
        let payload = format!("\0{email}\0{password}");
        let encoded = BASE64.encode(payload);
        assert_eq!(self.command(&format!("AUTH PLAIN {encoded}")).await.0, 235);
    }

    async fn authenticate_login(&mut self, email: &str, password: &str) {
        let (code, lines) = self.command("AUTH LOGIN").await;
        assert_eq!(code, 334);
        assert!(lines[0].contains("VXNlcm5hbWU6"));
        let encoded = BASE64.encode(email);
        let (code, lines) = self.command(&encoded).await;
        assert_eq!(code, 334);
        assert!(lines[0].contains("UGFzc3dvcmQ6"));
        let encoded = BASE64.encode(password);
        assert_eq!(self.command(&encoded).await.0, 235);
    }

    fn into_inner(self) -> S {
        assert!(
            self.buffer.is_empty(),
            "test client has buffered unread bytes: {:?}",
            String::from_utf8_lossy(&self.buffer)
        );
        self.stream
    }
}

async fn connect_tls(
    address: SocketAddr,
    config: Arc<ClientConfig>,
) -> SmtpClient<TlsStream<TcpStream>> {
    let stream = TcpStream::connect(address).await.unwrap();
    let connector = TlsConnector::from(config);
    let stream = connector
        .connect(ServerName::try_from("localhost").unwrap(), stream)
        .await
        .unwrap();
    SmtpClient::new(stream)
}

async fn send_envelope<S: AsyncRead + AsyncWrite + Unpin>(client: &mut SmtpClient<S>) {
    assert_eq!(
        client.command("MAIL FROM:<sales@example.test>").await.0,
        250
    );
    assert_eq!(client.command("RCPT TO:<sales@example.test>").await.0, 250);
    assert_eq!(client.command("DATA").await.0, 354);
    client
        .write_raw("Subject: TLS test\r\n\r\nSecure body\r\n.\r\n")
        .await;
    assert_eq!(client.read_response().await.0, 250);
    assert_eq!(client.command("QUIT").await.0, 221);
}

#[tokio::test]
async fn smtp_starttls_upgrades_the_connection_and_delivers_mail() {
    let server = start_server(false, false).await;
    let tcp = TcpStream::connect(server.address).await.unwrap();
    let mut client = SmtpClient::new(tcp);

    assert_eq!(client.read_response().await.0, 220);

    let (code, lines) = client.command("EHLO client.example.test").await;
    assert_eq!(code, 250);
    assert!(lines.iter().any(|line| line.contains("STARTTLS")));
    assert_eq!(client.command("STARTTLS").await.0, 220);

    let tcp = client.into_inner();
    let connector = TlsConnector::from(server.client_config.clone());
    let stream = connector
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap();
    let mut client = SmtpClient::new(stream);

    let (code, lines) = client.command("EHLO client.example.test").await;
    assert_eq!(code, 250);
    assert!(!lines.iter().any(|line| line.contains("STARTTLS")));
    send_envelope(&mut client).await;

    let messages = server
        .store
        .list_messages(&server.mailbox_id, &server.inbox_id)
        .await
        .unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(
        server.store.read_message(&messages[0]).await.unwrap(),
        b"Subject: TLS test\r\n\r\nSecure body\r\n"
    );
}

#[tokio::test]
async fn smtps_accepts_an_implicit_tls_connection() {
    let server = start_server(true, true).await;
    let mut client = connect_tls(server.address, server.client_config.clone()).await;

    assert_eq!(client.read_response().await.0, 220);
    let (code, lines) = client.command("EHLO client.example.test").await;
    assert_eq!(code, 250);
    assert!(!lines.iter().any(|line| line.contains("STARTTLS")));
    assert!(lines.iter().any(|line| line.contains("AUTH PLAIN LOGIN")));
    client
        .authenticate_plain("sales@example.test", MAILBOX_PASSWORD)
        .await;
    send_envelope(&mut client).await;

    let queued: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM queue_recipients")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(queued, 1);
}

#[tokio::test]
async fn smtp_submission_requires_tls_and_authentication() {
    let server = start_server(false, true).await;
    let tcp = TcpStream::connect(server.address).await.unwrap();
    let mut client = SmtpClient::new(tcp);

    assert_eq!(client.read_response().await.0, 220);
    let (code, lines) = client.command("EHLO client.example.test").await;
    assert_eq!(code, 250);
    assert!(lines.iter().any(|line| line.contains("STARTTLS")));
    assert!(!lines.iter().any(|line| line.contains("AUTH ")));
    assert_eq!(
        client
            .command(&format!(
                "AUTH PLAIN {}",
                BASE64.encode(format!("\0sales@example.test\0{MAILBOX_PASSWORD}"))
            ))
            .await
            .0,
        538
    );
    assert_eq!(client.command("STARTTLS").await.0, 220);

    let tcp = client.into_inner();
    let connector = TlsConnector::from(server.client_config.clone());
    let stream = connector
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap();
    let mut client = SmtpClient::new(stream);

    let (code, lines) = client.command("EHLO client.example.test").await;
    assert_eq!(code, 250);
    assert!(lines.iter().any(|line| line.contains("AUTH PLAIN LOGIN")));
    assert_eq!(
        client.command("MAIL FROM:<sales@example.test>").await.0,
        530
    );
    assert_eq!(
        client
            .command(&format!(
                "AUTH PLAIN {}",
                BASE64.encode("\0sales@example.test\0wrong password")
            ))
            .await
            .0,
        535
    );
    client
        .authenticate_login("sales@example.test", MAILBOX_PASSWORD)
        .await;
    assert_eq!(
        client.command("MAIL FROM:<other@example.test>").await.0,
        553
    );
    assert_eq!(
        client.command("MAIL FROM:<sales@example.test>").await.0,
        250
    );
    assert_eq!(
        client.command("RCPT TO:<recipient@remote.test>").await.0,
        250
    );
    assert_eq!(
        client.command("RCPT TO:<missing@example.test>").await.0,
        550
    );
    assert_eq!(client.command("DATA").await.0, 354);
    client
        .write_raw("Subject: Submission test\r\n\r\nQueued body\r\n.\r\n")
        .await;
    assert_eq!(client.read_response().await.0, 250);
    assert_eq!(client.command("QUIT").await.0, 221);

    let (sender, mailbox_id, recipients): (String, Option<String>, i64) = sqlx::query_as(
        "SELECT qm.sender, qm.mailbox_id, COUNT(qr.id)
         FROM queue_messages qm
         JOIN queue_recipients qr ON qr.queue_message_id = qm.id
         GROUP BY qm.id, qm.sender, qm.mailbox_id",
    )
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(sender, "sales@example.test");
    assert_eq!(mailbox_id, Some(server.mailbox_id.clone()));
    assert_eq!(recipients, 1);

    let (recipient, status): (String, String) =
        sqlx::query_as("SELECT recipient, status FROM queue_recipients")
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(recipient, "recipient@remote.test");
    assert_eq!(status, "pending");
}

#[tokio::test]
async fn smtp_auth_is_rate_limited_after_repeated_failures() {
    let server = start_server(false, true).await;
    let tcp = TcpStream::connect(server.address).await.unwrap();
    let mut client = SmtpClient::new(tcp);

    assert_eq!(client.read_response().await.0, 220);
    assert_eq!(client.command("EHLO client.example.test").await.0, 250);
    assert_eq!(client.command("STARTTLS").await.0, 220);

    let tcp = client.into_inner();
    let connector = TlsConnector::from(server.client_config.clone());
    let stream = connector
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap();
    let mut client = SmtpClient::new(stream);
    assert_eq!(client.command("EHLO client.example.test").await.0, 250);

    let wrong = BASE64.encode("\0sales@example.test\0wrong password");
    for _ in 0..5 {
        let (code, _) = client.command(&format!("AUTH PLAIN {wrong}")).await;
        assert_eq!(code, 535);
    }

    let correct = BASE64.encode(format!("\0sales@example.test\0{MAILBOX_PASSWORD}"));
    let (code, lines) = client.command(&format!("AUTH PLAIN {correct}")).await;
    assert_eq!(code, 454);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("Too many failed authentication attempts"))
    );
}
