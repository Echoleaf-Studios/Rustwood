use std::{net::SocketAddr, sync::Arc, time::Duration};

use rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
use rustwood_core::{
    accounts, config::Config, db, mailstore::MessageStore, rate_limit::AuthLimiter,
};
use rustwood_imap::{ImapContext, ImapServer};
use rustwood_tls::{TlsAcceptor, acceptor, load_server_config};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};
use tokio_rustls::{TlsConnector, client::TlsStream};

const MAILBOX_PASSWORD: &str = "test mailbox password";

struct Fixture {
    _directory: tempfile::TempDir,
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

async fn start_server(implicit_tls: bool) -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    let config = Config {
        data_dir: directory.path().to_path_buf(),
        ..Config::default()
    };
    let pool = db::connect(&config).await.unwrap();
    accounts::create_domain(&pool, "example.test")
        .await
        .unwrap();
    accounts::create_mailbox(&pool, "example.test", "sales", MAILBOX_PASSWORD, None, None)
        .await
        .unwrap();
    let store = MessageStore::new(pool.clone(), directory.path());

    let (tls_acceptor, client_config) = make_tls().await;
    let context = ImapContext {
        hostname: "imap.example.test".to_string(),
        pool,
        store,
        max_message_bytes: 1024 * 1024,
        max_connections: 16,
        idle_poll_interval: Duration::from_secs(1),
        tls: Some(tls_acceptor),
        auth_limiter: AuthLimiter::default(),
    };
    let server = if implicit_tls {
        ImapServer::bind_tls("127.0.0.1:0".parse().unwrap(), context)
            .await
            .unwrap()
    } else {
        ImapServer::bind("127.0.0.1:0".parse().unwrap(), context)
            .await
            .unwrap()
    };
    let address = server.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = server.serve().await;
    });

    Fixture {
        _directory: directory,
        address,
        client_config,
    }
}

struct ImapClient<S> {
    stream: S,
    buffer: Vec<u8>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> ImapClient<S> {
    fn new(stream: S) -> Self {
        Self {
            stream,
            buffer: Vec::new(),
        }
    }

    async fn read_line(&mut self) -> String {
        loop {
            if let Some(index) = self.buffer.iter().position(|byte| *byte == b'\n') {
                let mut line = self.buffer[..index].to_vec();
                self.buffer.drain(..=index);
                if line.ends_with(b"\r") {
                    line.pop();
                }
                return String::from_utf8_lossy(&line).into_owned();
            }

            let mut chunk = [0u8; 4096];
            let read = self.stream.read(&mut chunk).await.unwrap();
            assert!(read > 0, "server closed the IMAP connection");
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }

    async fn read_until_tagged(&mut self, tag: &str) -> Vec<String> {
        let prefix = format!("{tag} ");
        let mut lines = Vec::new();
        loop {
            let line = self.read_line().await;
            lines.push(line);
            if lines.last().unwrap().starts_with(&prefix) {
                return lines;
            }
        }
    }

    async fn command(&mut self, tag: &str, command: &str) -> Vec<String> {
        self.stream
            .write_all(format!("{tag} {command}\r\n").as_bytes())
            .await
            .unwrap();
        self.stream.flush().await.unwrap();
        self.read_until_tagged(tag).await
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
) -> ImapClient<TlsStream<TcpStream>> {
    let stream = TcpStream::connect(address).await.unwrap();
    let connector = TlsConnector::from(config);
    let stream = connector
        .connect(ServerName::try_from("localhost").unwrap(), stream)
        .await
        .unwrap();
    ImapClient::new(stream)
}

fn assert_tag(lines: &[String], tag: &str, status: &str) {
    let last = lines.last().expect("empty IMAP response");
    assert!(
        last.starts_with(&format!("{tag} {status}")),
        "expected {tag} {status}, got {last}"
    );
}

#[tokio::test]
async fn imap_starttls_requires_login_over_tls_and_upgrades() {
    let server = start_server(false).await;
    let stream = TcpStream::connect(server.address).await.unwrap();
    let mut client = ImapClient::new(stream);

    let greeting = client.read_line().await;
    assert!(greeting.contains("STARTTLS"));
    assert!(greeting.contains("LOGINDISABLED"));

    let refused = client
        .command(
            "T1",
            &format!("LOGIN sales@example.test \"{MAILBOX_PASSWORD}\""),
        )
        .await;
    assert_tag(&refused, "T1", "NO");
    assert!(refused.last().unwrap().contains("PRIVACYREQUIRED"));

    let starttls = client.command("T2", "STARTTLS").await;
    assert_tag(&starttls, "T2", "OK");

    let stream = client.into_inner();
    let connector = TlsConnector::from(server.client_config.clone());
    let stream = connector
        .connect(ServerName::try_from("localhost").unwrap(), stream)
        .await
        .unwrap();
    let mut client = ImapClient::new(stream);

    let capability = client.command("T3", "CAPABILITY").await;
    assert_tag(&capability, "T3", "OK");
    let capability_text = capability.join("\n");
    assert!(!capability_text.contains("STARTTLS"));
    assert!(!capability_text.contains("LOGINDISABLED"));
    assert!(capability_text.contains("IMAP4rev1"));

    let login = client
        .command(
            "T4",
            &format!("LOGIN sales@example.test \"{MAILBOX_PASSWORD}\""),
        )
        .await;
    assert_tag(&login, "T4", "OK");

    let logout = client.command("T5", "LOGOUT").await;
    assert_tag(&logout, "T5", "OK");
}

#[tokio::test]
async fn imaps_accepts_an_implicit_tls_connection() {
    let server = start_server(true).await;
    let mut client = connect_tls(server.address, server.client_config.clone()).await;

    let greeting = client.read_line().await;
    assert!(greeting.contains("IMAP4rev1"));
    assert!(!greeting.contains("STARTTLS"));
    assert!(!greeting.contains("LOGINDISABLED"));

    let login = client
        .command(
            "I1",
            &format!("LOGIN sales@example.test \"{MAILBOX_PASSWORD}\""),
        )
        .await;
    assert_tag(&login, "I1", "OK");

    let logout = client.command("I2", "LOGOUT").await;
    assert_tag(&logout, "I2", "OK");
}
