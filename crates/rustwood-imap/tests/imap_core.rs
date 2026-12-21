use std::{net::SocketAddr, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use rustwood_core::{
    accounts,
    config::Config,
    db,
    mailstore::{FLAG_SEEN, MessageStore},
    rate_limit::AuthLimiter,
};
use rustwood_imap::{ImapContext, ImapServer};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{
        TcpStream,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    },
    time::timeout,
};

const MAILBOX_PASSWORD: &str = "test mailbox password";

struct TestServer {
    _directory: tempfile::TempDir,
    store: MessageStore,
    mailbox_id: String,
    inbox_id: String,
    address: SocketAddr,
}

async fn start_server() -> TestServer {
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
    let inbox = store
        .folder_by_name(&mailbox.id, "INBOX")
        .await
        .unwrap()
        .unwrap();

    let first = concat!(
        "From: Alice <alice@example.test>\r\n",
        "To: Sales <sales@example.test>\r\n",
        "Subject: First message\r\n",
        "Date: Tue, 16 Dec 2025 10:00:00 +0000\r\n",
        "Message-ID: <first@example.test>\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: multipart/alternative; boundary=\"inner\"\r\n",
        "\r\n",
        "--inner\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n",
        "Hello plain\r\n",
        "--inner\r\n",
        "Content-Type: text/html; charset=utf-8\r\n",
        "\r\n",
        "<p>Hello html</p>\r\n",
        "--inner--\r\n"
    );
    let second = concat!(
        "From: Bob <bob@example.test>\r\n",
        "To: Sales <sales@example.test>\r\n",
        "Subject: Second message\r\n",
        "Date: Wed, 17 Dec 2025 11:00:00 +0000\r\n",
        "Message-ID: <second@example.test>\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n",
        "Second body\r\n"
    );

    store
        .append_message(&mailbox.id, &inbox.id, first.as_bytes(), &[])
        .await
        .unwrap();
    store
        .append_message(
            &mailbox.id,
            &inbox.id,
            second.as_bytes(),
            &[FLAG_SEEN.to_string()],
        )
        .await
        .unwrap();

    let context = ImapContext {
        hostname: "imap.example.test".to_string(),
        pool,
        store: store.clone(),
        max_message_bytes: 2 * 1024 * 1024,
        max_connections: 16,
        idle_poll_interval: Duration::from_millis(100),
        tls: None,
        auth_limiter: AuthLimiter::default(),
    };
    let server = ImapServer::bind("127.0.0.1:0".parse().unwrap(), context)
        .await
        .unwrap();
    let address = server.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = server.serve().await;
    });

    TestServer {
        _directory: directory,
        store,
        mailbox_id: mailbox.id,
        inbox_id: inbox.id,
        address,
    }
}

struct ImapClient {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
}

impl ImapClient {
    async fn connect(address: SocketAddr) -> Self {
        let stream = TcpStream::connect(address).await.unwrap();
        let (read_half, write_half) = stream.into_split();
        let mut client = Self {
            reader: BufReader::new(read_half),
            writer: write_half,
        };
        let greeting = client.read_logical_line().await;
        assert!(
            greeting.starts_with(b"* OK"),
            "unexpected greeting: {}",
            String::from_utf8_lossy(&greeting)
        );
        client
    }

    async fn read_logical_line(&mut self) -> Vec<u8> {
        let mut line = Vec::new();
        loop {
            let mut segment = Vec::new();
            let read = self.reader.read_until(b'\n', &mut segment).await.unwrap();
            assert!(read > 0, "server closed the IMAP connection");

            let literal_length = literal_length_at_end(&segment);
            line.extend_from_slice(&segment);
            if let Some(literal_length) = literal_length {
                let mut literal = vec![0u8; literal_length];
                self.reader.read_exact(&mut literal).await.unwrap();
                line.extend_from_slice(&literal);
                continue;
            }
            return line;
        }
    }

    async fn read_until_tagged(&mut self, tag: &str) -> Vec<Vec<u8>> {
        let prefix = format!("{tag} ");
        let mut lines = Vec::new();
        loop {
            let line = self.read_logical_line().await;
            lines.push(line);
            let last = lines.last().unwrap();
            if last.starts_with(prefix.as_bytes()) {
                return lines;
            }
        }
    }

    async fn command(&mut self, tag: &str, command: &str) -> Vec<Vec<u8>> {
        self.writer
            .write_all(format!("{tag} {command}\r\n").as_bytes())
            .await
            .unwrap();
        self.writer.flush().await.unwrap();
        self.read_until_tagged(tag).await
    }

    async fn write_line(&mut self, line: &str) {
        self.writer
            .write_all(format!("{line}\r\n").as_bytes())
            .await
            .unwrap();
        self.writer.flush().await.unwrap();
    }

    async fn append(
        &mut self,
        tag: &str,
        mailbox: &str,
        flags: &str,
        message: &[u8],
    ) -> Vec<Vec<u8>> {
        self.writer
            .write_all(
                format!("{tag} APPEND {mailbox} {flags} {{{}}}\r\n", message.len()).as_bytes(),
            )
            .await
            .unwrap();
        self.writer.flush().await.unwrap();
        let continuation = self.read_logical_line().await;
        assert!(
            continuation.starts_with(b"+"),
            "expected continuation request, got {}",
            String::from_utf8_lossy(&continuation)
        );
        self.writer.write_all(message).await.unwrap();
        self.writer.write_all(b"\r\n").await.unwrap();
        self.writer.flush().await.unwrap();
        self.read_until_tagged(tag).await
    }
}

fn literal_length_at_end(segment: &[u8]) -> Option<usize> {
    let line = segment
        .strip_suffix(b"\r\n")
        .or_else(|| segment.strip_suffix(b"\n"))?;
    if !line.ends_with(b"}") {
        return None;
    }
    let open = line.iter().rposition(|byte| *byte == b'{')?;
    std::str::from_utf8(&line[open + 1..line.len() - 1])
        .ok()?
        .parse::<usize>()
        .ok()
}

fn response_text(lines: &[Vec<u8>]) -> String {
    lines
        .iter()
        .map(|line| String::from_utf8_lossy(line).into_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

fn assert_tagged(lines: &[Vec<u8>], tag: &str, status: &str) {
    let last = lines.last().expect("empty IMAP response");
    let expected = format!("{tag} {status}");
    assert!(
        last.starts_with(expected.as_bytes()),
        "expected {expected}, got {}",
        String::from_utf8_lossy(last)
    );
}

#[tokio::test]
async fn imap_login_list_select_fetch_search_store_and_logout() {
    let server = start_server().await;
    let mut client = ImapClient::connect(server.address).await;

    let capability = client.command("A1", "CAPABILITY").await;
    assert_tagged(&capability, "A1", "OK");
    let capability_text = response_text(&capability);
    assert!(capability_text.contains("IMAP4rev1"));
    assert!(capability_text.contains("IDLE"));
    assert!(capability_text.contains("UIDPLUS"));
    assert!(capability_text.contains("MOVE"));

    let login = client
        .command(
            "A2",
            &format!("LOGIN sales@example.test \"{MAILBOX_PASSWORD}\""),
        )
        .await;
    assert_tagged(&login, "A2", "OK");

    let list = client.command("A3", "LIST \"\" \"*\"").await;
    assert_tagged(&list, "A3", "OK");
    let list_text = response_text(&list);
    assert!(list_text.contains("\"INBOX\""));
    assert!(list_text.contains("\\Sent"));
    assert!(list_text.contains("\\Junk"));

    let select = client.command("A4", "SELECT INBOX").await;
    assert_tagged(&select, "A4", "OK");
    let select_text = response_text(&select);
    assert!(select_text.contains("* 2 EXISTS"));
    assert!(select_text.contains("UIDVALIDITY"));
    assert!(select_text.contains("UIDNEXT"));

    let unseen = client.command("A5", "UID SEARCH UNSEEN").await;
    assert_tagged(&unseen, "A5", "OK");
    assert!(response_text(&unseen).contains("* SEARCH 1"));

    let from = client
        .command("A6", "UID SEARCH FROM \"alice@example.test\"")
        .await;
    assert_tagged(&from, "A6", "OK");
    assert!(response_text(&from).contains("* SEARCH 1"));

    let subject = client.command("A7", "UID SEARCH SUBJECT \"second\"").await;
    assert_tagged(&subject, "A7", "OK");
    assert!(response_text(&subject).contains("* SEARCH 2"));

    let fetch = client
        .command(
            "A8",
            "UID FETCH 1 (UID FLAGS RFC822.SIZE INTERNALDATE ENVELOPE BODYSTRUCTURE BODY.PEEK[HEADER.FIELDS (FROM SUBJECT)] BODY.PEEK[1])",
        )
        .await;
    assert_tagged(&fetch, "A8", "OK");
    let fetch_text = response_text(&fetch);
    assert!(fetch_text.contains("UID 1"));
    assert!(fetch_text.contains("FLAGS ()"));
    assert!(fetch_text.contains("BODYSTRUCTURE"));
    assert!(fetch_text.contains("ENVELOPE ("));
    assert!(fetch_text.contains("First message"));
    assert!(fetch_text.contains("BODY[HEADER.FIELDS (FROM SUBJECT)]"));
    assert!(fetch_text.contains("Hello plain"));

    let unseen_after_peek = client.command("A9", "UID SEARCH UNSEEN").await;
    assert_tagged(&unseen_after_peek, "A9", "OK");
    assert!(response_text(&unseen_after_peek).contains("* SEARCH 1"));

    let store = client.command("A10", "UID STORE 1 +FLAGS (\\Seen)").await;
    assert_tagged(&store, "A10", "OK");
    let store_text = response_text(&store);
    assert!(store_text.contains("FLAGS (\\Seen)"));
    assert!(store_text.contains("UID 1"));

    let unseen_after_store = client.command("A11", "UID SEARCH UNSEEN").await;
    assert_tagged(&unseen_after_store, "A11", "OK");
    assert!(response_text(&unseen_after_store).starts_with("* SEARCH\r\n"));

    let create = client.command("A12", "CREATE Projects").await;
    assert_tagged(&create, "A12", "OK");

    let projects = client.command("A13", "LIST \"\" \"Projects\"").await;
    assert_tagged(&projects, "A13", "OK");
    assert!(response_text(&projects).contains("\"Projects\""));

    let logout = client.command("A14", "LOGOUT").await;
    assert_tagged(&logout, "A14", "OK");

    let messages = server
        .store
        .list_messages(&server.mailbox_id, &server.inbox_id)
        .await
        .unwrap();
    assert!(messages[0].flags.contains(&FLAG_SEEN.to_string()));
}

#[tokio::test]
async fn imap_append_copy_and_expunge() {
    let server = start_server().await;
    let mut client = ImapClient::connect(server.address).await;

    let login = client
        .command(
            "B1",
            &format!("LOGIN sales@example.test \"{MAILBOX_PASSWORD}\""),
        )
        .await;
    assert_tagged(&login, "B1", "OK");

    let select = client.command("B2", "SELECT INBOX").await;
    assert_tagged(&select, "B2", "OK");

    let append = client
        .append(
            "B3",
            "INBOX",
            "(\\Seen)",
            b"Subject: Appended\r\n\r\nappend body\r\n",
        )
        .await;
    assert_tagged(&append, "B3", "OK");
    assert!(response_text(&append).contains("3 EXISTS"));
    assert!(response_text(&append).contains("[APPENDUID "));

    let messages = server
        .store
        .list_messages(&server.mailbox_id, &server.inbox_id)
        .await
        .unwrap();
    assert_eq!(messages.len(), 3);
    assert!(messages[2].flags.contains(&FLAG_SEEN.to_string()));

    let archive = server
        .store
        .folder_by_name(&server.mailbox_id, "Archive")
        .await
        .unwrap()
        .unwrap();

    let copy = client.command("B4", "UID COPY 1 Archive").await;
    assert_tagged(&copy, "B4", "OK");
    assert!(response_text(&copy).contains("[COPYUID "));
    let archived = server
        .store
        .list_messages(&server.mailbox_id, &archive.id)
        .await
        .unwrap();
    assert_eq!(archived.len(), 1);

    let deleted = client.command("B5", "UID STORE 1 +FLAGS (\\Deleted)").await;
    assert_tagged(&deleted, "B5", "OK");

    let expunge = client.command("B6", "EXPUNGE").await;
    assert_tagged(&expunge, "B6", "OK");
    assert!(response_text(&expunge).contains("* 1 EXPUNGE"));

    let remaining = server
        .store
        .list_messages(&server.mailbox_id, &server.inbox_id)
        .await
        .unwrap();
    assert_eq!(remaining.len(), 2);

    let search = client.command("B7", "UID SEARCH ALL").await;
    assert_tagged(&search, "B7", "OK");
    assert!(response_text(&search).contains("* SEARCH 2 3"));

    let logout = client.command("B8", "LOGOUT").await;
    assert_tagged(&logout, "B8", "OK");
}

#[tokio::test]
async fn imap_subscriptions_are_persistent_and_lsub_filters() {
    let server = start_server().await;
    let mut client = ImapClient::connect(server.address).await;

    let login = client
        .command(
            "C1",
            &format!("LOGIN sales@example.test \"{MAILBOX_PASSWORD}\""),
        )
        .await;
    assert_tagged(&login, "C1", "OK");

    let initial = client.command("C2", "LSUB \"\" \"*\"").await;
    assert_tagged(&initial, "C2", "OK");
    let initial_text = response_text(&initial);
    assert!(initial_text.contains("\"INBOX\""));
    assert!(initial_text.contains("\"Sent\""));

    let create = client.command("C3", "CREATE Projects").await;
    assert_tagged(&create, "C3", "OK");
    let subscribed = client.command("C4", "LSUB \"\" \"*\"").await;
    assert_tagged(&subscribed, "C4", "OK");
    assert!(response_text(&subscribed).contains("\"Projects\""));

    let unsubscribe = client.command("C5", "UNSUBSCRIBE Projects").await;
    assert_tagged(&unsubscribe, "C5", "OK");
    let unsubscribed = client.command("C6", "LSUB \"\" \"*\"").await;
    assert_tagged(&unsubscribed, "C6", "OK");
    assert!(!response_text(&unsubscribed).contains("\"Projects\""));

    let list = client.command("C7", "LIST \"\" \"*\"").await;
    assert_tagged(&list, "C7", "OK");
    assert!(response_text(&list).contains("\"Projects\""));

    let subscribe = client.command("C8", "SUBSCRIBE Projects").await;
    assert_tagged(&subscribe, "C8", "OK");

    let mut second = ImapClient::connect(server.address).await;
    let second_login = second
        .command(
            "C9",
            &format!("LOGIN sales@example.test \"{MAILBOX_PASSWORD}\""),
        )
        .await;
    assert_tagged(&second_login, "C9", "OK");
    let persisted = second.command("C10", "LSUB \"\" \"*\"").await;
    assert_tagged(&persisted, "C10", "OK");
    assert!(response_text(&persisted).contains("\"Projects\""));
}

#[tokio::test]
async fn imap_rename_and_delete_update_storage() {
    let server = start_server().await;
    let mut client = ImapClient::connect(server.address).await;
    let login = client
        .command(
            "D1",
            &format!("LOGIN sales@example.test \"{MAILBOX_PASSWORD}\""),
        )
        .await;
    assert_tagged(&login, "D1", "OK");

    let create = client.command("D2", "CREATE Projects").await;
    assert_tagged(&create, "D2", "OK");
    let folder = server
        .store
        .folder_by_name(&server.mailbox_id, "Projects")
        .await
        .unwrap()
        .unwrap();
    let message = server
        .store
        .append_message(
            &server.mailbox_id,
            &folder.id,
            b"Subject: folder message\r\n\r\nbody",
            &[],
        )
        .await
        .unwrap();

    let rename = client.command("D3", "RENAME Projects Renamed").await;
    assert_tagged(&rename, "D3", "OK");
    assert!(
        server
            .store
            .folder_by_name(&server.mailbox_id, "Projects")
            .await
            .unwrap()
            .is_none()
    );
    let renamed = server
        .store
        .folder_by_name(&server.mailbox_id, "Renamed")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        server
            .store
            .list_messages(&server.mailbox_id, &renamed.id)
            .await
            .unwrap()
            .len(),
        1
    );

    let delete = client.command("D4", "DELETE Renamed").await;
    assert_tagged(&delete, "D4", "OK");
    assert!(
        server
            .store
            .folder_by_name(&server.mailbox_id, "Renamed")
            .await
            .unwrap()
            .is_none()
    );
    assert!(!server.store.root().join(&message.blob_path).exists());

    let delete_inbox = client.command("D5", "DELETE INBOX").await;
    assert_tagged(&delete_inbox, "D5", "NO");
    let logout = client.command("D6", "LOGOUT").await;
    assert_tagged(&logout, "D6", "OK");
}

#[tokio::test]
async fn imap_uid_expunge_only_removes_requested_deleted_messages() {
    let server = start_server().await;
    let mut client = ImapClient::connect(server.address).await;
    let login = client
        .command(
            "E1",
            &format!("LOGIN sales@example.test \"{MAILBOX_PASSWORD}\""),
        )
        .await;
    assert_tagged(&login, "E1", "OK");
    let select = client.command("E2", "SELECT INBOX").await;
    assert_tagged(&select, "E2", "OK");

    let not_deleted = client.command("E3", "UID EXPUNGE 1").await;
    assert_tagged(&not_deleted, "E3", "OK");
    assert!(!response_text(&not_deleted).contains("* 1 EXPUNGE"));

    let flag_first = client.command("E4", "UID STORE 1 +FLAGS (\\Deleted)").await;
    assert_tagged(&flag_first, "E4", "OK");
    let flag_second = client.command("E5", "UID STORE 2 +FLAGS (\\Deleted)").await;
    assert_tagged(&flag_second, "E5", "OK");
    let expunge = client.command("E6", "UID EXPUNGE 1").await;
    assert_tagged(&expunge, "E6", "OK");
    assert!(response_text(&expunge).contains("* 1 EXPUNGE"));

    let messages = server
        .store
        .list_messages(&server.mailbox_id, &server.inbox_id)
        .await
        .unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].uid, 2);
    assert!(messages[0].flags.contains(&"\\Deleted".to_string()));
    let logout = client.command("E7", "LOGOUT").await;
    assert_tagged(&logout, "E7", "OK");
}

#[tokio::test]
async fn imap_move_returns_copyuid_and_expunges_source() {
    let server = start_server().await;
    let mut client = ImapClient::connect(server.address).await;
    let login = client
        .command(
            "F1",
            &format!("LOGIN sales@example.test \"{MAILBOX_PASSWORD}\""),
        )
        .await;
    assert_tagged(&login, "F1", "OK");
    let select = client.command("F2", "SELECT INBOX").await;
    assert_tagged(&select, "F2", "OK");

    let move_uid = client.command("F3", "UID MOVE 1 Archive").await;
    assert_tagged(&move_uid, "F3", "OK");
    let move_text = response_text(&move_uid);
    assert!(move_text.contains("* 1 EXPUNGE"));
    assert!(move_text.contains("[COPYUID "));

    let archive = server
        .store
        .folder_by_name(&server.mailbox_id, "Archive")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        server
            .store
            .list_messages(&server.mailbox_id, &archive.id)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        server
            .store
            .list_messages(&server.mailbox_id, &server.inbox_id)
            .await
            .unwrap()
            .len(),
        1
    );

    let move_sequence = client.command("F4", "MOVE 1 Archive").await;
    assert_tagged(&move_sequence, "F4", "OK");
    assert!(response_text(&move_sequence).contains("[COPYUID "));
    assert!(
        server
            .store
            .list_messages(&server.mailbox_id, &server.inbox_id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        server
            .store
            .list_messages(&server.mailbox_id, &archive.id)
            .await
            .unwrap()
            .len(),
        2
    );
    let logout = client.command("F5", "LOGOUT").await;
    assert_tagged(&logout, "F5", "OK");
}

#[tokio::test]
async fn imap_idle_reports_new_messages() {
    let server = start_server().await;
    let mut client = ImapClient::connect(server.address).await;
    let login = client
        .command(
            "G1",
            &format!("LOGIN sales@example.test \"{MAILBOX_PASSWORD}\""),
        )
        .await;
    assert_tagged(&login, "G1", "OK");
    let select = client.command("G2", "SELECT INBOX").await;
    assert_tagged(&select, "G2", "OK");

    client.write_line("G3 IDLE").await;
    let continuation = timeout(Duration::from_secs(5), client.read_logical_line())
        .await
        .expect("timed out waiting for IDLE continuation");
    assert_eq!(String::from_utf8_lossy(&continuation).trim(), "+ idling");

    server
        .store
        .append_message(
            &server.mailbox_id,
            &server.inbox_id,
            b"Subject: idle\r\n\r\nnew body",
            &[],
        )
        .await
        .unwrap();

    let mut saw_exists = false;
    for _ in 0..10 {
        let line = timeout(Duration::from_secs(5), client.read_logical_line())
            .await
            .expect("timed out waiting for IDLE EXISTS update");
        if String::from_utf8_lossy(&line).contains("* 3 EXISTS") {
            saw_exists = true;
            break;
        }
    }
    assert!(saw_exists, "IDLE did not report the new message");

    client.write_line("DONE").await;
    let idle_end = client.read_until_tagged("G3").await;
    assert_tagged(&idle_end, "G3", "OK");
    assert!(response_text(&idle_end).contains("IDLE terminated"));
    let logout = client.command("G4", "LOGOUT").await;
    assert_tagged(&logout, "G4", "OK");
}

#[tokio::test]
async fn imap_login_is_rate_limited_after_repeated_failures() {
    let server = start_server().await;
    let mut client = ImapClient::connect(server.address).await;

    for attempt in 0..5 {
        let tag = format!("R{attempt}");
        let response = client
            .command(&tag, "LOGIN sales@example.test \"wrong password\"")
            .await;
        assert_tagged(&response, &tag, "NO");
    }

    let blocked = client
        .command(
            "R5",
            &format!("LOGIN sales@example.test \"{MAILBOX_PASSWORD}\""),
        )
        .await;
    assert_tagged(&blocked, "R5", "NO");
    assert!(response_text(&blocked).contains("Too many failed login attempts"));
}

#[tokio::test]
async fn imap_authenticates_with_sasl_plain_initial_response() {
    let server = start_server().await;
    let mut client = ImapClient::connect(server.address).await;

    let capability = client.command("S1", "CAPABILITY").await;
    let text = response_text(&capability);
    assert!(text.contains("AUTH=PLAIN"));
    assert!(text.contains("AUTH=LOGIN"));
    assert!(text.contains("SASL-IR"));

    let payload = BASE64.encode(format!("\0sales@example.test\0{MAILBOX_PASSWORD}"));
    let auth = client
        .command("S2", &format!("AUTHENTICATE PLAIN {payload}"))
        .await;
    assert_tagged(&auth, "S2", "OK");
    assert!(response_text(&auth).contains("AUTHENTICATE completed"));

    let list = client.command("S3", "LIST \"\" \"*\"").await;
    assert_tagged(&list, "S3", "OK");
}

#[tokio::test]
async fn imap_authenticates_with_sasl_plain_continuation() {
    let server = start_server().await;
    let mut client = ImapClient::connect(server.address).await;

    client.write_line("T1 AUTHENTICATE PLAIN").await;
    let challenge = client.read_logical_line().await;
    assert!(
        challenge.starts_with(b"+"),
        "expected SASL continuation, got: {}",
        String::from_utf8_lossy(&challenge)
    );

    let payload = BASE64.encode(format!("\0sales@example.test\0{MAILBOX_PASSWORD}"));
    client.write_line(&payload).await;
    let auth = client.read_until_tagged("T1").await;
    assert_tagged(&auth, "T1", "OK");
}

#[tokio::test]
async fn imap_authenticates_with_sasl_login() {
    let server = start_server().await;
    let mut client = ImapClient::connect(server.address).await;

    client.write_line("U1 AUTHENTICATE LOGIN").await;
    let username_challenge = client.read_logical_line().await;
    assert!(
        username_challenge.starts_with(b"+ VXNlcm5hbWU6"),
        "expected username challenge, got: {}",
        String::from_utf8_lossy(&username_challenge)
    );
    client
        .write_line(&BASE64.encode("sales@example.test"))
        .await;
    let password_challenge = client.read_logical_line().await;
    assert!(
        password_challenge.starts_with(b"+ UGFzc3dvcmQ6"),
        "expected password challenge, got: {}",
        String::from_utf8_lossy(&password_challenge)
    );
    client.write_line(&BASE64.encode(MAILBOX_PASSWORD)).await;
    let auth = client.read_until_tagged("U1").await;
    assert_tagged(&auth, "U1", "OK");
}
