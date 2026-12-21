use std::{
    collections::{BTreeSet, HashSet},
    io,
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::{DateTime, Utc};
use imap_codec::{
    CommandCodec,
    decode::Decoder,
    fragmentizer::{FragmentInfo, Fragmentizer, LiteralAnnouncement},
};
use imap_types::{
    auth::AuthMechanism,
    command::{Command, CommandBody},
    core::{Charset, LiteralMode},
    extensions::binary::LiteralOrLiteral8,
    fetch::{Macro, MacroOrMessageDataItemNames, MessageDataItemName, Section},
    flag::{Flag, StoreResponse, StoreType},
    mailbox::{ListMailbox, Mailbox as ImapMailbox},
    search::SearchKey,
    status::StatusDataItemName,
};
use mail_parser::{Message as ParsedMessage, MessageParser};
use rustwood_core::{
    accounts,
    error::CoreError,
    mailstore::{FLAG_ANSWERED, FLAG_DELETED, FLAG_DRAFT, FLAG_FLAGGED, FLAG_SEEN, MessageStore},
    models::{Folder, Mailbox, Message},
    rate_limit::AuthLimiter,
};
use rustwood_tls::{ConnectionStream, TlsAcceptor};
use sqlx::AnyPool;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Semaphore,
    time::timeout,
};

use crate::{message, protocol};

const BASE_CAPABILITIES: &str =
    "IMAP4rev1 CHILDREN ID IDLE MOVE NAMESPACE SPECIAL-USE UIDPLUS UNSELECT";

fn capabilities(context: &ImapContext, is_tls: bool) -> String {
    let mut capabilities = BASE_CAPABILITIES.to_string();
    if context.tls.is_some() && !is_tls {
        capabilities.push_str(" STARTTLS LOGINDISABLED");
    } else {
        capabilities.push_str(" AUTH=PLAIN AUTH=LOGIN SASL-IR");
    }
    capabilities
}

#[derive(Clone)]
pub struct ImapContext {
    pub hostname: String,
    pub pool: AnyPool,
    pub store: MessageStore,
    pub max_message_bytes: usize,
    pub max_connections: usize,
    pub idle_poll_interval: Duration,
    pub tls: Option<TlsAcceptor>,
    pub auth_limiter: AuthLimiter,
}

pub struct ImapServer {
    listener: TcpListener,
    context: ImapContext,
    connections: Arc<Semaphore>,
    secure: bool,
}

impl ImapServer {
    pub async fn bind(address: SocketAddr, context: ImapContext) -> io::Result<Self> {
        Self::bind_with_mode(address, context, false).await
    }

    pub async fn bind_tls(address: SocketAddr, context: ImapContext) -> io::Result<Self> {
        if context.tls.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "IMAP TLS is not configured",
            ));
        }
        Self::bind_with_mode(address, context, true).await
    }

    async fn bind_with_mode(
        address: SocketAddr,
        context: ImapContext,
        secure: bool,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind(address).await?;
        Ok(Self {
            listener,
            connections: Arc::new(Semaphore::new(context.max_connections)),
            context,
            secure,
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub async fn serve(self) -> io::Result<()> {
        loop {
            let (stream, peer) = self.listener.accept().await?;
            let permit = match self.connections.clone().try_acquire_owned() {
                Ok(permit) => permit,
                Err(_) => {
                    tracing::warn!(peer = %peer, "IMAP connection limit reached");
                    if self.secure {
                        drop(stream);
                    } else {
                        tokio::spawn(async move {
                            let mut stream = stream;
                            let _ = stream.write_all(b"* BYE Too many connections\r\n").await;
                            let _ = stream.shutdown().await;
                        });
                    }
                    continue;
                }
            };

            let context = self.context.clone();
            let secure = self.secure;
            tokio::spawn(async move {
                let _permit = permit;
                let _ = stream.set_nodelay(true);
                let stream = if secure {
                    let Some(acceptor) = context.tls.as_ref() else {
                        tracing::error!("IMAP TLS listener has no TLS context");
                        return;
                    };
                    match ConnectionStream::accept_tls(stream, acceptor).await {
                        Ok(stream) => stream,
                        Err(error) => {
                            tracing::debug!(peer = %peer, error = %error, "IMAP TLS handshake failed");
                            return;
                        }
                    }
                } else {
                    ConnectionStream::Plain(stream)
                };

                if let Err(error) = handle_connection(stream, peer, context).await {
                    tracing::debug!(peer = %peer, error = %error, "IMAP connection ended with an error");
                }
            });
        }
    }
}

struct ImapConnection {
    stream: ConnectionStream,
    fragmentizer: Fragmentizer,
    session: Option<Mailbox>,
    selected: Option<SelectedMailbox>,
    max_literal_bytes: usize,
    max_command_bytes: u32,
    peer: SocketAddr,
}

struct SelectedMailbox {
    folder_id: String,
    read_only: bool,
    known_uids: Vec<i64>,
}

impl ImapConnection {
    fn new(
        stream: ConnectionStream,
        peer: SocketAddr,
        max_literal_bytes: usize,
        max_command_bytes: u32,
    ) -> Self {
        Self {
            stream,
            fragmentizer: Fragmentizer::new(max_command_bytes),
            session: None,
            selected: None,
            max_literal_bytes,
            max_command_bytes,
            peer,
        }
    }

    fn is_tls(&self) -> bool {
        self.stream.is_tls()
    }

    fn reset_plaintext_state(&mut self) {
        self.fragmentizer = Fragmentizer::new(self.max_command_bytes);
        self.session = None;
        self.selected = None;
    }

    fn capabilities(&self, context: &ImapContext) -> String {
        capabilities(context, self.is_tls())
    }

    async fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes).await?;
        self.stream.flush().await
    }

    async fn status(&mut self, tag: &str, status: &str, text: &str) -> io::Result<()> {
        let mut out = Vec::new();
        push_tagged(&mut out, tag, status, text);
        self.send(&out).await
    }

    async fn untagged(&mut self, text: &str) -> io::Result<()> {
        let mut out = Vec::new();
        push_untagged(&mut out, text);
        self.send(&out).await
    }

    async fn continue_request(&mut self, text: &str) -> io::Result<()> {
        let mut out = Vec::new();
        out.extend_from_slice(b"+ ");
        out.extend_from_slice(text.as_bytes());
        out.extend_from_slice(b"\r\n");
        self.send(&out).await
    }

    async fn send_greeting(&mut self, context: &ImapContext) -> io::Result<()> {
        let mut out = Vec::new();
        out.extend_from_slice(b"* OK [CAPABILITY ");
        out.extend_from_slice(self.capabilities(context).as_bytes());
        out.extend_from_slice(b"] ");
        out.extend_from_slice(context.hostname.as_bytes());
        out.extend_from_slice(b" Rustwood IMAP4rev1 ready\r\n");
        self.send(&out).await
    }

    async fn next_command_bytes(&mut self) -> io::Result<Option<Vec<u8>>> {
        // The previous call leaves the fragmentizer with a completed message. Advancing once
        // starts the next message, including any bytes that were already pipelined.
        if let Some(fragment) = self.fragmentizer.progress()
            && self.handle_fragment(fragment).await?
        {
            return Ok(None);
        }

        loop {
            while !self.fragmentizer.is_message_complete() {
                let Some(fragment) = self.fragmentizer.progress() else {
                    break;
                };
                if self.handle_fragment(fragment).await? {
                    return Ok(None);
                }
            }

            if self.fragmentizer.is_message_complete() {
                return Ok(Some(self.fragmentizer.message_bytes().to_vec()));
            }

            let mut buffer = [0u8; 8192];
            let read = self.stream.read(&mut buffer).await?;
            if read == 0 {
                return Ok(None);
            }
            self.fragmentizer.enqueue_bytes(&buffer[..read]);
        }
    }

    async fn handle_fragment(&mut self, fragment: FragmentInfo) -> io::Result<bool> {
        if let FragmentInfo::Line {
            announcement: Some(LiteralAnnouncement { mode, length }),
            ..
        } = fragment
        {
            if usize::try_from(length).unwrap_or(usize::MAX) > self.max_literal_bytes {
                let tag = self
                    .fragmentizer
                    .decode_tag()
                    .map(|tag| tag.as_ref().to_string());
                let response = match tag {
                    Some(tag) => format!("{tag} BAD Message literal is too large\r\n"),
                    None => "* BYE Message literal is too large\r\n".to_string(),
                };
                self.send(response.as_bytes()).await?;
                return Ok(true);
            }

            if mode == LiteralMode::Sync {
                self.send(b"+ Ready\r\n").await?;
            }
        }

        Ok(false)
    }
}

fn max_command_bytes(context: &ImapContext) -> u32 {
    context
        .max_message_bytes
        .saturating_add(64 * 1024)
        .min(u32::MAX as usize) as u32
}

async fn handle_connection(
    stream: ConnectionStream,
    peer: SocketAddr,
    context: ImapContext,
) -> io::Result<()> {
    let mut connection = ImapConnection::new(
        stream,
        peer,
        context.max_message_bytes,
        max_command_bytes(&context),
    );
    connection.send_greeting(&context).await?;

    loop {
        let Some(bytes) = connection.next_command_bytes().await? else {
            break;
        };

        let Some((tag, body)) = decode_command(&bytes) else {
            let tag = extract_tag(&bytes);
            match tag {
                Some(tag) => {
                    connection.status(&tag, "BAD", "Invalid command").await?;
                }
                None => {
                    connection.untagged("BAD Invalid command").await?;
                }
            }
            continue;
        };

        if handle_command(&mut connection, &context, &tag, body).await? {
            break;
        }
    }

    Ok(())
}

fn decode_command(bytes: &[u8]) -> Option<(String, CommandBody<'static>)> {
    let (remaining, command) = CommandCodec::default().decode_static(bytes).ok()?;
    if !remaining.is_empty() {
        return None;
    }

    let Command { tag, body } = command;
    Some((tag.as_ref().to_string(), body))
}

fn extract_tag(bytes: &[u8]) -> Option<String> {
    let end = bytes
        .iter()
        .position(|byte| *byte == b' ' || *byte == b'\r' || *byte == b'\n')?;
    let tag = &bytes[..end];
    if tag.is_empty() {
        return None;
    }
    if tag
        .iter()
        .any(|byte| !byte.is_ascii_graphic() || *byte == b'+')
    {
        return None;
    }

    Some(String::from_utf8_lossy(tag).into_owned())
}

fn push_tagged(out: &mut Vec<u8>, tag: &str, status: &str, text: &str) {
    out.extend_from_slice(tag.as_bytes());
    out.push(b' ');
    out.extend_from_slice(status.as_bytes());
    out.push(b' ');
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(b"\r\n");
}

fn push_untagged(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(b"* ");
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(b"\r\n");
}

async fn require_authenticated(connection: &mut ImapConnection, tag: &str) -> io::Result<bool> {
    if connection.session.is_none() {
        connection.status(tag, "BAD", "Authenticate first").await?;
        return Ok(false);
    }

    Ok(true)
}

async fn require_selected(connection: &mut ImapConnection, tag: &str) -> io::Result<bool> {
    if connection.selected.is_none() {
        connection
            .status(tag, "BAD", "Select a mailbox first")
            .await?;
        return Ok(false);
    }

    Ok(true)
}

async fn send_internal_error(
    connection: &mut ImapConnection,
    tag: &str,
    error: CoreError,
) -> io::Result<()> {
    if matches!(error, CoreError::QuotaExceeded) {
        tracing::warn!("IMAP command rejected because the mailbox quota is full");
        return connection
            .status(tag, "NO", "[OVERQUOTA] Mailbox is over quota")
            .await;
    }
    tracing::error!(error = %error, "IMAP command failed");
    connection
        .status(tag, "NO", "[SERVERBUG] Internal error")
        .await
}

async fn find_folder(
    store: &MessageStore,
    mailbox_id: &str,
    name: &str,
) -> Result<Option<Folder>, CoreError> {
    let name = if name.eq_ignore_ascii_case("INBOX") {
        "INBOX"
    } else {
        name
    };
    store.folder_by_name(mailbox_id, name).await
}

async fn handle_command(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    body: CommandBody<'static>,
) -> io::Result<bool> {
    match body {
        CommandBody::Capability => {
            let mut out = Vec::new();
            out.extend_from_slice(b"* CAPABILITY ");
            out.extend_from_slice(connection.capabilities(context).as_bytes());
            out.extend_from_slice(b"\r\n");
            push_tagged(&mut out, tag, "OK", "CAPABILITY completed");
            connection.send(&out).await?;
        }
        CommandBody::Noop => {
            if let Err(error) = refresh_selected(connection, context).await {
                tracing::error!(error = %error, "IMAP NOOP refresh failed");
                connection
                    .status(tag, "NO", "[SERVERBUG] Internal error")
                    .await?;
            } else {
                connection.status(tag, "OK", "NOOP completed").await?;
            }
        }
        CommandBody::Check => {
            if !require_selected(connection, tag).await? {
                return Ok(false);
            }
            if let Err(error) = refresh_selected(connection, context).await {
                tracing::error!(error = %error, "IMAP CHECK refresh failed");
                connection
                    .status(tag, "NO", "[SERVERBUG] Internal error")
                    .await?;
            } else {
                connection.status(tag, "OK", "CHECK completed").await?;
            }
        }
        CommandBody::Logout => {
            connection
                .untagged("BYE Rustwood server logging out")
                .await?;
            connection.status(tag, "OK", "LOGOUT completed").await?;
            return Ok(true);
        }
        CommandBody::StartTLS => {
            if connection.session.is_some() || connection.selected.is_some() {
                connection
                    .status(tag, "BAD", "STARTTLS is only valid before authentication")
                    .await?;
                return Ok(false);
            }
            if connection.is_tls() {
                connection
                    .status(tag, "BAD", "TLS is already active")
                    .await?;
                return Ok(false);
            }
            let Some(acceptor) = context.tls.as_ref().cloned() else {
                connection
                    .status(tag, "BAD", "STARTTLS is not supported")
                    .await?;
                return Ok(false);
            };

            connection
                .status(tag, "OK", "Begin TLS negotiation now")
                .await?;
            let stream = std::mem::replace(&mut connection.stream, ConnectionStream::Closed);
            match stream.upgrade(&acceptor).await {
                Ok(stream) => {
                    connection.stream = stream;
                    connection.reset_plaintext_state();
                }
                Err(error) => {
                    tracing::debug!(error = %error, "IMAP STARTTLS handshake failed");
                    return Ok(true);
                }
            }
        }
        CommandBody::Authenticate {
            mechanism,
            initial_response,
        } => {
            let initial_response = initial_response.map(|value| value.declassify().to_vec());
            handle_authenticate(connection, context, tag, mechanism, initial_response).await?;
        }
        CommandBody::Login { username, password } => {
            handle_login(connection, context, tag, &username, password.declassify()).await?;
        }
        CommandBody::Id { .. } => {
            let mut out = Vec::new();
            let id = format!(
                "* ID (\"name\" \"Rustwood\" \"version\" \"{}\")\r\n",
                env!("CARGO_PKG_VERSION")
            );
            out.extend_from_slice(id.as_bytes());
            push_tagged(&mut out, tag, "OK", "ID completed");
            connection.send(&out).await?;
        }
        CommandBody::Namespace => {
            if !require_authenticated(connection, tag).await? {
                return Ok(false);
            }
            let mut out = Vec::new();
            out.extend_from_slice(b"* NAMESPACE ((\"\" \"/\")) NIL NIL\r\n");
            push_tagged(&mut out, tag, "OK", "NAMESPACE completed");
            connection.send(&out).await?;
        }
        CommandBody::List {
            reference,
            mailbox_wildcard,
        } => {
            handle_list(
                connection,
                context,
                tag,
                &reference,
                &mailbox_wildcard,
                "LIST",
                false,
            )
            .await?;
        }
        CommandBody::Lsub {
            reference,
            mailbox_wildcard,
        } => {
            handle_list(
                connection,
                context,
                tag,
                &reference,
                &mailbox_wildcard,
                "LSUB",
                true,
            )
            .await?;
        }
        CommandBody::Select { mailbox } => {
            handle_select(connection, context, tag, &mailbox, false).await?;
        }
        CommandBody::Examine { mailbox } => {
            handle_select(connection, context, tag, &mailbox, true).await?;
        }
        CommandBody::Status {
            mailbox,
            item_names,
        } => {
            handle_status(connection, context, tag, &mailbox, item_names.as_ref()).await?;
        }
        CommandBody::Fetch {
            sequence_set,
            macro_or_item_names,
            uid,
        } => {
            handle_fetch(
                connection,
                context,
                tag,
                &sequence_set,
                macro_or_item_names,
                uid,
            )
            .await?;
        }
        CommandBody::Store {
            sequence_set,
            kind,
            response,
            flags,
            uid,
        } => {
            let request = StoreRequest {
                sequence_set: &sequence_set,
                kind,
                response,
                flags: &flags,
                uid,
            };
            handle_store(connection, context, tag, &request).await?;
        }
        CommandBody::Search {
            charset,
            criteria,
            uid,
        } => {
            handle_search(connection, context, tag, charset, &criteria, uid).await?;
        }
        CommandBody::Append {
            mailbox,
            flags,
            date,
            message,
        } => {
            handle_append(connection, context, tag, &mailbox, &flags, date, message).await?;
        }
        CommandBody::Expunge => {
            handle_expunge(connection, context, tag, None).await?;
        }
        CommandBody::ExpungeUid { sequence_set } => {
            handle_expunge(connection, context, tag, Some(&sequence_set)).await?;
        }
        CommandBody::Copy {
            sequence_set,
            mailbox,
            uid,
        } => {
            handle_copy(connection, context, tag, &sequence_set, &mailbox, uid).await?;
        }
        CommandBody::Move {
            sequence_set,
            mailbox,
            uid,
        } => {
            handle_move(connection, context, tag, &sequence_set, &mailbox, uid).await?;
        }
        CommandBody::Idle => {
            handle_idle(connection, context, tag).await?;
        }
        CommandBody::Create { mailbox } => {
            handle_create(connection, context, tag, &mailbox).await?;
        }
        CommandBody::Delete { mailbox } => {
            handle_delete(connection, context, tag, &mailbox).await?;
        }
        CommandBody::Rename { from, to } => {
            handle_rename(connection, context, tag, &from, &to).await?;
        }
        CommandBody::Subscribe { mailbox } => {
            handle_subscription(connection, context, tag, &mailbox, true).await?;
        }
        CommandBody::Unsubscribe { mailbox } => {
            handle_subscription(connection, context, tag, &mailbox, false).await?;
        }
        CommandBody::Close => {
            if !require_selected(connection, tag).await? {
                return Ok(false);
            }
            if let Some(selected) = connection.selected.take()
                && !selected.read_only
            {
                let mailbox_id = connection
                    .session
                    .as_ref()
                    .map(|session| session.id.clone());
                if let Some(mailbox_id) = mailbox_id
                    && let Err(error) = context
                        .store
                        .expunge_deleted(&mailbox_id, &selected.folder_id)
                        .await
                {
                    return send_internal_error(connection, tag, error)
                        .await
                        .map(|_| false);
                }
            }
            connection.status(tag, "OK", "CLOSE completed").await?;
        }
        CommandBody::Unselect => {
            if !require_selected(connection, tag).await? {
                return Ok(false);
            }
            connection.selected = None;
            connection.status(tag, "OK", "UNSELECT completed").await?;
        }
        _ => {
            connection
                .status(tag, "BAD", "Command not supported yet")
                .await?;
        }
    }

    Ok(false)
}

async fn handle_login(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    username: &imap_types::core::AString<'_>,
    password: &imap_types::core::AString<'_>,
) -> io::Result<()> {
    if connection.session.is_some() {
        connection
            .status(tag, "BAD", "Already authenticated")
            .await?;
        return Ok(());
    }

    if context.tls.is_some() && !connection.is_tls() {
        connection
            .status(tag, "NO", "[PRIVACYREQUIRED] Use STARTTLS first")
            .await?;
        return Ok(());
    }

    let username = match protocol::astring_to_string(username) {
        Ok(username) => username,
        Err(_) => {
            connection.status(tag, "BAD", "Invalid username").await?;
            return Ok(());
        }
    };
    let password = match protocol::astring_to_string(password) {
        Ok(password) => password,
        Err(_) => {
            connection.status(tag, "BAD", "Invalid password").await?;
            return Ok(());
        }
    };

    authenticate_imap(connection, context, tag, username, password, "LOGIN").await
}

async fn authenticate_imap(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    username: String,
    password: String,
    completion: &str,
) -> io::Result<()> {
    let ip_key = format!("imap:ip:{}", connection.peer.ip());
    let account_key = format!("imap:account:{}", username.trim().to_ascii_lowercase());
    for key in [&ip_key, &account_key] {
        if let Err(retry_after) = context.auth_limiter.check(key) {
            let seconds = retry_after.as_secs().max(1);
            tracing::warn!(
                peer = %connection.peer,
                account = %account_key,
                retry_after_secs = seconds,
                "IMAP login rate limited"
            );
            connection
                .status(
                    tag,
                    "NO",
                    &format!(
                        "[UNAVAILABLE] Too many failed login attempts; try again in {seconds} seconds"
                    ),
                )
                .await?;
            return Ok(());
        }
    }

    match accounts::authenticate_mailbox(&context.pool, &username, &password).await {
        Ok(Some(mailbox)) => {
            context.auth_limiter.record_success(&ip_key);
            context.auth_limiter.record_success(&account_key);
            connection.session = Some(mailbox);
            let mut out = Vec::new();
            out.extend_from_slice(tag.as_bytes());
            out.extend_from_slice(b" OK [CAPABILITY ");
            out.extend_from_slice(connection.capabilities(context).as_bytes());
            out.extend_from_slice(format!("] {completion} completed\r\n").as_bytes());
            connection.send(&out).await?;
        }
        Ok(None) | Err(CoreError::Authentication) => {
            context.auth_limiter.record_failure(&ip_key);
            context.auth_limiter.record_failure(&account_key);
            tracing::warn!(peer = %connection.peer, account = %account_key, "IMAP login failed");
            connection
                .status(tag, "NO", "[AUTHENTICATIONFAILED] Invalid credentials")
                .await?;
        }
        Err(error) => {
            tracing::error!(error = %error, "IMAP mailbox authentication failed");
            connection
                .status(tag, "NO", "[SERVERBUG] Internal error")
                .await?;
        }
    }

    Ok(())
}

enum SaslRead {
    Decoded(Vec<u8>),
    Cancelled,
    Invalid,
}

async fn read_sasl_response(connection: &mut ImapConnection) -> io::Result<SaslRead> {
    let Some(bytes) = connection.next_command_bytes().await? else {
        return Ok(SaslRead::Cancelled);
    };
    let line = String::from_utf8_lossy(&bytes);
    let line = line.trim();
    if line == "*" {
        return Ok(SaslRead::Cancelled);
    }
    match BASE64.decode(line) {
        Ok(decoded) => Ok(SaslRead::Decoded(decoded)),
        Err(_) => Ok(SaslRead::Invalid),
    }
}

async fn handle_authenticate(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    mechanism: AuthMechanism<'_>,
    initial_response: Option<Vec<u8>>,
) -> io::Result<()> {
    if connection.session.is_some() {
        connection
            .status(tag, "BAD", "Already authenticated")
            .await?;
        return Ok(());
    }

    if context.tls.is_some() && !connection.is_tls() {
        connection
            .status(tag, "NO", "[PRIVACYREQUIRED] Use STARTTLS first")
            .await?;
        return Ok(());
    }

    let initial = initial_response;
    match mechanism {
        AuthMechanism::Plain => {
            let payload = match initial {
                Some(payload) if !payload.is_empty() => payload,
                _ => {
                    connection.continue_request("").await?;
                    match read_sasl_response(connection).await? {
                        SaslRead::Decoded(payload) => payload,
                        SaslRead::Cancelled => {
                            connection
                                .status(tag, "BAD", "Authentication cancelled")
                                .await?;
                            return Ok(());
                        }
                        SaslRead::Invalid => {
                            connection
                                .status(tag, "BAD", "Invalid SASL response")
                                .await?;
                            return Ok(());
                        }
                    }
                }
            };

            let mut parts = payload.splitn(3, |byte| *byte == 0);
            let (Some(_authzid), Some(username), Some(password)) =
                (parts.next(), parts.next(), parts.next())
            else {
                connection
                    .status(tag, "BAD", "Malformed PLAIN response")
                    .await?;
                return Ok(());
            };
            let username = match String::from_utf8(username.to_vec()) {
                Ok(username) => username,
                Err(_) => {
                    connection
                        .status(tag, "BAD", "Invalid SASL username")
                        .await?;
                    return Ok(());
                }
            };
            let password = match String::from_utf8(password.to_vec()) {
                Ok(password) => password,
                Err(_) => {
                    connection
                        .status(tag, "BAD", "Invalid SASL password")
                        .await?;
                    return Ok(());
                }
            };
            authenticate_imap(connection, context, tag, username, password, "AUTHENTICATE").await
        }
        AuthMechanism::Login => {
            let username = match initial {
                Some(username) if !username.is_empty() => username,
                _ => {
                    connection.continue_request("VXNlcm5hbWU6").await?;
                    match read_sasl_response(connection).await? {
                        SaslRead::Decoded(username) => username,
                        SaslRead::Cancelled => {
                            connection
                                .status(tag, "BAD", "Authentication cancelled")
                                .await?;
                            return Ok(());
                        }
                        SaslRead::Invalid => {
                            connection
                                .status(tag, "BAD", "Invalid SASL response")
                                .await?;
                            return Ok(());
                        }
                    }
                }
            };
            connection.continue_request("UGFzc3dvcmQ6").await?;
            let password = match read_sasl_response(connection).await? {
                SaslRead::Decoded(password) => password,
                SaslRead::Cancelled => {
                    connection
                        .status(tag, "BAD", "Authentication cancelled")
                        .await?;
                    return Ok(());
                }
                SaslRead::Invalid => {
                    connection
                        .status(tag, "BAD", "Invalid SASL response")
                        .await?;
                    return Ok(());
                }
            };
            let username = match String::from_utf8(username) {
                Ok(username) => username,
                Err(_) => {
                    connection
                        .status(tag, "BAD", "Invalid SASL username")
                        .await?;
                    return Ok(());
                }
            };
            let password = match String::from_utf8(password) {
                Ok(password) => password,
                Err(_) => {
                    connection
                        .status(tag, "BAD", "Invalid SASL password")
                        .await?;
                    return Ok(());
                }
            };
            authenticate_imap(connection, context, tag, username, password, "AUTHENTICATE").await
        }
        _ => {
            connection
                .status(tag, "NO", "[AUTHENTICATIONFAILED] Unsupported mechanism")
                .await?;
            Ok(())
        }
    }
}

async fn handle_idle(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
) -> io::Result<()> {
    if !require_authenticated(connection, tag).await? {
        return Ok(());
    }

    connection.continue_request("idling").await?;

    loop {
        match timeout(context.idle_poll_interval, connection.next_command_bytes()).await {
            Ok(Ok(Some(bytes))) => {
                let line = String::from_utf8_lossy(&bytes);
                if line.trim().eq_ignore_ascii_case("DONE") {
                    connection.status(tag, "OK", "IDLE terminated").await?;
                    return Ok(());
                }

                connection
                    .status(tag, "BAD", "Expected DONE while idling")
                    .await?;
                return Ok(());
            }
            Ok(Ok(None)) => return Ok(()),
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                if connection.selected.is_some()
                    && let Err(error) = refresh_selected(connection, context).await
                {
                    tracing::error!(error = %error, "IMAP IDLE refresh failed");
                    connection
                        .status(tag, "NO", "[SERVERBUG] Internal error")
                        .await?;
                    return Ok(());
                }
            }
        }
    }
}

async fn handle_list(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    reference: &ImapMailbox<'_>,
    wildcard: &ListMailbox<'_>,
    response_name: &str,
    subscribed_only: bool,
) -> io::Result<()> {
    if !require_authenticated(connection, tag).await? {
        return Ok(());
    }

    let Some(session) = connection.session.as_ref() else {
        return Ok(());
    };
    let mailbox_id = session.id.clone();

    let reference = match protocol::mailbox_name(reference) {
        Ok(reference) => reference,
        Err(_) => {
            connection.status(tag, "BAD", "Invalid reference").await?;
            return Ok(());
        }
    };
    let wildcard = match protocol::list_mailbox_pattern(wildcard) {
        Ok(wildcard) => wildcard,
        Err(_) => {
            connection
                .status(tag, "BAD", "Invalid mailbox pattern")
                .await?;
            return Ok(());
        }
    };

    if wildcard.is_empty() {
        let mut out = Vec::new();
        out.extend_from_slice(b"* ");
        out.extend_from_slice(response_name.as_bytes());
        if subscribed_only {
            out.extend_from_slice(b" () \"/\" \"\"\r\n");
        } else {
            out.extend_from_slice(b" (\\Noselect) \"/\" \"\"\r\n");
        }
        push_tagged(&mut out, tag, "OK", &format!("{response_name} completed"));
        connection.send(&out).await?;
        return Ok(());
    }

    let pattern = format!("{reference}{wildcard}");
    let folders = match context.store.list_folders(&mailbox_id).await {
        Ok(folders) => folders,
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    };
    let subscribed_ids: Option<HashSet<String>> = if subscribed_only {
        match context.store.list_subscribed_folders(&mailbox_id).await {
            Ok(folders) => Some(folders.into_iter().map(|folder| folder.id).collect()),
            Err(error) => {
                return send_internal_error(connection, tag, error)
                    .await
                    .map(|_| ());
            }
        }
    } else {
        None
    };
    let mut out = Vec::new();

    for folder in &folders {
        if subscribed_ids
            .as_ref()
            .is_some_and(|subscribed| !subscribed.contains(&folder.id))
        {
            continue;
        }
        if !protocol::matches_mailbox_pattern(&folder.name, &pattern) {
            continue;
        }

        let has_children = folders
            .iter()
            .any(|candidate| candidate.parent_id.as_deref() == Some(folder.id.as_str()));
        out.extend_from_slice(b"* ");
        out.extend_from_slice(response_name.as_bytes());
        out.extend_from_slice(if has_children {
            b" (\\HasChildren"
        } else {
            b" (\\HasNoChildren"
        });
        if let Some(attribute) = protocol::special_use_attribute(folder) {
            out.push(b' ');
            out.extend_from_slice(attribute.as_bytes());
        }
        out.extend_from_slice(b") \"/\" ");
        protocol::push_imap_string(&mut out, &folder.name);
        out.extend_from_slice(b"\r\n");
    }

    push_tagged(&mut out, tag, "OK", &format!("{response_name} completed"));
    connection.send(&out).await?;
    Ok(())
}

async fn handle_select(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    mailbox: &ImapMailbox<'_>,
    read_only: bool,
) -> io::Result<()> {
    if !require_authenticated(connection, tag).await? {
        return Ok(());
    }

    connection.selected = None;

    let Some(session) = connection.session.as_ref() else {
        return Ok(());
    };
    let mailbox_id = session.id.clone();

    let name = match protocol::mailbox_name(mailbox) {
        Ok(name) => name,
        Err(_) => {
            connection
                .status(tag, "BAD", "Invalid mailbox name")
                .await?;
            return Ok(());
        }
    };

    let folder = match find_folder(&context.store, &mailbox_id, &name).await {
        Ok(Some(folder)) => folder,
        Ok(None) => {
            connection
                .status(tag, "NO", "[NONEXISTENT] No such mailbox")
                .await?;
            return Ok(());
        }
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    };
    let messages = match context.store.list_messages(&mailbox_id, &folder.id).await {
        Ok(messages) => messages,
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    };
    let count = u32::try_from(messages.len()).unwrap_or(u32::MAX);
    let first_unseen = messages
        .iter()
        .position(|message| !has_flag(&message.flags, FLAG_SEEN))
        .and_then(|index| u32::try_from(index + 1).ok());

    let mut out = Vec::new();
    out.extend_from_slice(b"* FLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft)\r\n");
    out.extend_from_slice(format!("* {count} EXISTS\r\n").as_bytes());
    out.extend_from_slice(b"* 0 RECENT\r\n");
    out.extend_from_slice(
        format!("* OK [UIDVALIDITY {}] UIDs valid\r\n", folder.uid_validity).as_bytes(),
    );
    out.extend_from_slice(
        format!("* OK [UIDNEXT {}] Predicted next UID\r\n", folder.uid_next).as_bytes(),
    );
    out.extend_from_slice(
        b"* OK [PERMANENTFLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft \\*)] Limited\r\n",
    );
    if let Some(first_unseen) = first_unseen {
        out.extend_from_slice(format!("* OK [UNSEEN {first_unseen}] First unseen\r\n").as_bytes());
    }
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(if read_only {
        b" OK [READ-ONLY] "
    } else {
        b" OK [READ-WRITE] "
    });
    out.extend_from_slice(if read_only {
        b"EXAMINE completed\r\n"
    } else {
        b"SELECT completed\r\n"
    });

    let selected = SelectedMailbox {
        folder_id: folder.id.clone(),
        read_only,
        known_uids: messages.iter().map(|message| message.uid).collect(),
    };
    connection.selected = Some(selected);
    connection.send(&out).await?;
    Ok(())
}

async fn handle_status(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    mailbox: &ImapMailbox<'_>,
    item_names: &[StatusDataItemName],
) -> io::Result<()> {
    if !require_authenticated(connection, tag).await? {
        return Ok(());
    }

    let Some(session) = connection.session.as_ref() else {
        return Ok(());
    };
    let mailbox_id = session.id.clone();
    let name = match protocol::mailbox_name(mailbox) {
        Ok(name) => name,
        Err(_) => {
            connection
                .status(tag, "BAD", "Invalid mailbox name")
                .await?;
            return Ok(());
        }
    };

    let folder = match find_folder(&context.store, &mailbox_id, &name).await {
        Ok(Some(folder)) => folder,
        Ok(None) => {
            connection
                .status(tag, "NO", "[NONEXISTENT] No such mailbox")
                .await?;
            return Ok(());
        }
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    };
    let messages = match context.store.list_messages(&mailbox_id, &folder.id).await {
        Ok(messages) => messages,
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    };
    let unseen = messages
        .iter()
        .filter(|message| !has_flag(&message.flags, FLAG_SEEN))
        .count();
    let deleted = messages
        .iter()
        .filter(|message| has_flag(&message.flags, rustwood_core::mailstore::FLAG_DELETED))
        .count();
    let deleted_storage: i64 = messages
        .iter()
        .filter(|message| has_flag(&message.flags, rustwood_core::mailstore::FLAG_DELETED))
        .map(|message| message.size_bytes)
        .sum();

    let mut out = Vec::new();
    out.extend_from_slice(b"* STATUS ");
    protocol::push_imap_string(&mut out, &name);
    out.extend_from_slice(b" (");
    for (index, item) in item_names.iter().enumerate() {
        if index > 0 {
            out.push(b' ');
        }
        match item {
            StatusDataItemName::Messages => {
                out.extend_from_slice(format!("MESSAGES {}", messages.len()).as_bytes());
            }
            StatusDataItemName::Recent => out.extend_from_slice(b"RECENT 0"),
            StatusDataItemName::UidNext => {
                out.extend_from_slice(format!("UIDNEXT {}", folder.uid_next).as_bytes());
            }
            StatusDataItemName::UidValidity => {
                out.extend_from_slice(format!("UIDVALIDITY {}", folder.uid_validity).as_bytes());
            }
            StatusDataItemName::Unseen => {
                out.extend_from_slice(format!("UNSEEN {unseen}").as_bytes());
            }
            StatusDataItemName::Deleted => {
                out.extend_from_slice(format!("DELETED {deleted}").as_bytes());
            }
            StatusDataItemName::DeletedStorage => {
                out.extend_from_slice(format!("DELETED-STORAGE {deleted_storage}").as_bytes());
            }
        }
    }
    out.extend_from_slice(b")\r\n");
    push_tagged(&mut out, tag, "OK", "STATUS completed");
    connection.send(&out).await?;
    Ok(())
}

enum FetchRequest {
    Uid,
    Flags,
    InternalDate,
    Rfc822Size,
    Envelope,
    BodyStructure {
        extended: bool,
    },
    BodySection {
        section: Option<Section<'static>>,
        partial: Option<(u32, std::num::NonZeroU32)>,
        peek: bool,
    },
    Rfc822,
    Rfc822Header,
    Rfc822Text,
}

impl FetchRequest {
    fn marks_seen(&self) -> bool {
        match self {
            Self::BodySection { peek, .. } => !peek,
            Self::Rfc822 | Self::Rfc822Text => true,
            _ => false,
        }
    }
}

fn fetch_requests(
    macro_or_item_names: MacroOrMessageDataItemNames<'static>,
) -> Result<Vec<FetchRequest>, &'static str> {
    use MessageDataItemName::*;

    let items = match macro_or_item_names {
        MacroOrMessageDataItemNames::MessageDataItemNames(items) => items,
        MacroOrMessageDataItemNames::Macro(macro_) => match macro_ {
            Macro::Fast => vec![Flags, InternalDate, Rfc822Size],
            Macro::All => vec![Flags, InternalDate, Rfc822Size, Envelope],
            Macro::Full => vec![Flags, InternalDate, Rfc822Size, Envelope, Body],
            _ => return Err("Unsupported fetch macro"),
        },
    };

    items
        .into_iter()
        .map(|item| match item {
            Uid => Ok(FetchRequest::Uid),
            Flags => Ok(FetchRequest::Flags),
            InternalDate => Ok(FetchRequest::InternalDate),
            Rfc822Size => Ok(FetchRequest::Rfc822Size),
            Envelope => Ok(FetchRequest::Envelope),
            Body => Ok(FetchRequest::BodyStructure { extended: false }),
            BodyStructure => Ok(FetchRequest::BodyStructure { extended: true }),
            BodyExt {
                section,
                partial,
                peek,
            } => Ok(FetchRequest::BodySection {
                section,
                partial,
                peek,
            }),
            Rfc822 => Ok(FetchRequest::Rfc822),
            Rfc822Header => Ok(FetchRequest::Rfc822Header),
            Rfc822Text => Ok(FetchRequest::Rfc822Text),
            Binary { .. } | BinarySize { .. } => Err("BINARY fetch items are not supported"),
        })
        .collect()
}

async fn handle_fetch(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    sequence_set: &imap_types::sequence::SequenceSet,
    macro_or_item_names: MacroOrMessageDataItemNames<'static>,
    uid: bool,
) -> io::Result<()> {
    if !require_selected(connection, tag).await? {
        return Ok(());
    }

    let Some(mailbox_id) = connection
        .session
        .as_ref()
        .map(|session| session.id.clone())
    else {
        return Ok(());
    };
    let Some((folder_id, read_only)) = connection
        .selected
        .as_ref()
        .map(|selected| (selected.folder_id.clone(), selected.read_only))
    else {
        return Ok(());
    };

    let requests = match fetch_requests(macro_or_item_names) {
        Ok(requests) => requests,
        Err(error_text) => {
            connection.status(tag, "BAD", error_text).await?;
            return Ok(());
        }
    };

    let messages = match context.store.list_messages(&mailbox_id, &folder_id).await {
        Ok(messages) => messages,
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    };
    let max_value = if uid {
        messages
            .last()
            .and_then(|message| u32::try_from(message.uid).ok())
            .unwrap_or(0)
    } else {
        u32::try_from(messages.len()).unwrap_or(u32::MAX)
    };
    let requested_values = protocol::sequence_set_values(sequence_set, max_value);
    let has_uid = requests
        .iter()
        .any(|request| matches!(request, FetchRequest::Uid));
    let has_flags = requests
        .iter()
        .any(|request| matches!(request, FetchRequest::Flags));
    let marks_seen = requests.iter().any(FetchRequest::marks_seen);

    for (index, candidate) in messages.iter().enumerate() {
        let sequence_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let uid_value = u32::try_from(candidate.uid).unwrap_or(u32::MAX);
        let selected = if uid {
            requested_values.contains(&uid_value)
        } else {
            requested_values.contains(&sequence_number)
        };
        if !selected {
            continue;
        }

        let raw = match context.store.read_message(candidate).await {
            Ok(raw) => raw,
            Err(error) => {
                return send_internal_error(connection, tag, error)
                    .await
                    .map(|_| ());
            }
        };

        let mut current = candidate.clone();
        let mut flags_changed = false;
        if marks_seen && !read_only && !has_flag(&current.flags, FLAG_SEEN) {
            match context
                .store
                .add_flags(&current.id, &[FLAG_SEEN.to_string()])
                .await
            {
                Ok(flags) => {
                    current.flags = flags;
                    flags_changed = true;
                }
                Err(error) => {
                    return send_internal_error(connection, tag, error)
                        .await
                        .map(|_| ());
                }
            }
        }

        let parsed = MessageParser::default().parse(&raw);
        let mut out = Vec::new();
        out.extend_from_slice(format!("* {sequence_number} FETCH (").as_bytes());
        let mut first = true;
        for request in &requests {
            if !first {
                out.push(b' ');
            }
            first = false;
            append_fetch_request(&mut out, request, &current, &raw, parsed.as_ref());
        }

        if uid && !has_uid {
            if !first {
                out.push(b' ');
            }
            first = false;
            out.extend_from_slice(format!("UID {}", current.uid).as_bytes());
        }
        if flags_changed && !has_flags {
            if !first {
                out.push(b' ');
            }
            append_flags(&mut out, &current.flags);
        }
        out.extend_from_slice(b")\r\n");
        connection.send(&out).await?;
    }

    connection.status(tag, "OK", "FETCH completed").await
}

fn append_fetch_request(
    out: &mut Vec<u8>,
    request: &FetchRequest,
    message: &Message,
    raw: &[u8],
    parsed: Option<&mail_parser::Message<'_>>,
) {
    match request {
        FetchRequest::Uid => out.extend_from_slice(format!("UID {}", message.uid).as_bytes()),
        FetchRequest::Flags => append_flags(out, &message.flags),
        FetchRequest::InternalDate => {
            out.extend_from_slice(b"INTERNALDATE ");
            protocol::push_imap_string(
                out,
                &protocol::format_internal_date(&message.internal_date),
            );
        }
        FetchRequest::Rfc822Size => {
            out.extend_from_slice(format!("RFC822.SIZE {}", message.size_bytes).as_bytes());
        }
        FetchRequest::Envelope => {
            out.extend_from_slice(b"ENVELOPE ");
            message::append_envelope(out, raw);
        }
        FetchRequest::BodyStructure { extended } => {
            out.extend_from_slice(if *extended {
                b"BODYSTRUCTURE "
            } else {
                b"BODY "
            });
            message::append_body_structure(out, raw, *extended);
        }
        FetchRequest::BodySection {
            section,
            partial,
            peek: _,
        } => {
            let mut data = match section {
                Some(section) => message::section_data(raw, parsed, section),
                None => Some(raw.to_vec()),
            };
            if let Some((origin, length)) = partial
                && let Some(contents) = data.as_mut()
            {
                let start = usize::try_from(*origin).unwrap_or(usize::MAX);
                if start >= contents.len() {
                    contents.clear();
                } else {
                    contents.drain(..start);
                }
                contents.truncate(usize::try_from(length.get()).unwrap_or(usize::MAX));
            }

            out.extend_from_slice(b"BODY[");
            if let Some(section) = section {
                append_section_label(out, section);
            }
            out.push(b']');
            if let Some((origin, _)) = partial {
                out.extend_from_slice(format!("<{origin}>").as_bytes());
            }
            out.push(b' ');
            match data {
                Some(data) => protocol::push_imap_literal(out, &data),
                None => out.extend_from_slice(b"NIL"),
            }
        }
        FetchRequest::Rfc822 => {
            out.extend_from_slice(b"RFC822 ");
            protocol::push_imap_literal(out, raw);
        }
        FetchRequest::Rfc822Header => {
            out.extend_from_slice(b"RFC822.HEADER ");
            protocol::push_imap_literal(out, message::raw_headers(raw));
        }
        FetchRequest::Rfc822Text => {
            out.extend_from_slice(b"RFC822.TEXT ");
            protocol::push_imap_literal(out, message::raw_body(raw));
        }
    }
}

fn append_flags(out: &mut Vec<u8>, flags: &[String]) {
    out.extend_from_slice(b"FLAGS (");
    for (index, flag) in flags.iter().enumerate() {
        if index > 0 {
            out.push(b' ');
        }
        out.extend_from_slice(flag.as_bytes());
    }
    out.push(b')');
}

fn append_section_label(out: &mut Vec<u8>, section: &Section<'_>) {
    match section {
        Section::Part(part) => append_part_label(out, part),
        Section::Header(part) => {
            if let Some(part) = part {
                append_part_label(out, part);
                out.push(b'.');
            }
            out.extend_from_slice(b"HEADER");
        }
        Section::HeaderFields(part, fields) => {
            if let Some(part) = part {
                append_part_label(out, part);
                out.push(b'.');
            }
            out.extend_from_slice(b"HEADER.FIELDS (");
            append_header_field_names(out, fields);
            out.push(b')');
        }
        Section::HeaderFieldsNot(part, fields) => {
            if let Some(part) = part {
                append_part_label(out, part);
                out.push(b'.');
            }
            out.extend_from_slice(b"HEADER.FIELDS.NOT (");
            append_header_field_names(out, fields);
            out.push(b')');
        }
        Section::Text(part) => {
            if let Some(part) = part {
                append_part_label(out, part);
                out.push(b'.');
            }
            out.extend_from_slice(b"TEXT");
        }
        Section::Mime(part) => {
            append_part_label(out, part);
            out.extend_from_slice(b".MIME");
        }
    }
}

fn append_header_field_names(
    out: &mut Vec<u8>,
    fields: &imap_types::core::Vec1<imap_types::core::AString<'_>>,
) {
    for (index, field) in fields.as_ref().iter().enumerate() {
        if index > 0 {
            out.push(b' ');
        }
        match field {
            imap_types::core::AString::Atom(atom) => {
                let atom: &str = atom.as_ref();
                out.extend_from_slice(atom.as_bytes());
            }
            imap_types::core::AString::String(value) => match std::str::from_utf8(value.as_ref()) {
                Ok(value) => protocol::push_imap_string(out, value),
                Err(_) => out.extend_from_slice(b"\"\""),
            },
        }
    }
}

fn append_part_label(out: &mut Vec<u8>, part: &imap_types::fetch::Part) {
    for (index, segment) in part.0.as_ref().iter().enumerate() {
        if index > 0 {
            out.push(b'.');
        }
        out.extend_from_slice(segment.get().to_string().as_bytes());
    }
}

struct StoreRequest<'a> {
    sequence_set: &'a imap_types::sequence::SequenceSet,
    kind: StoreType,
    response: StoreResponse,
    flags: &'a [Flag<'static>],
    uid: bool,
}

async fn handle_store(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    request: &StoreRequest<'_>,
) -> io::Result<()> {
    if !require_selected(connection, tag).await? {
        return Ok(());
    }

    let Some(mailbox_id) = connection
        .session
        .as_ref()
        .map(|session| session.id.clone())
    else {
        return Ok(());
    };
    let Some((folder_id, read_only)) = connection
        .selected
        .as_ref()
        .map(|selected| (selected.folder_id.clone(), selected.read_only))
    else {
        return Ok(());
    };
    if read_only {
        connection
            .status(tag, "NO", "[READ-ONLY] Mailbox is read-only")
            .await?;
        return Ok(());
    }

    let flags = match request
        .flags
        .iter()
        .map(protocol::flag_to_stored)
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(flags) => flags,
        Err(()) => {
            connection.status(tag, "BAD", "Unsupported flag").await?;
            return Ok(());
        }
    };

    let messages = match context.store.list_messages(&mailbox_id, &folder_id).await {
        Ok(messages) => messages,
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    };
    let max_value = if request.uid {
        messages
            .last()
            .and_then(|message| u32::try_from(message.uid).ok())
            .unwrap_or(0)
    } else {
        u32::try_from(messages.len()).unwrap_or(u32::MAX)
    };
    let requested_values = protocol::sequence_set_values(request.sequence_set, max_value);

    for (index, message) in messages.iter().enumerate() {
        let sequence_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let uid_value = u32::try_from(message.uid).unwrap_or(u32::MAX);
        let selected = if request.uid {
            requested_values.contains(&uid_value)
        } else {
            requested_values.contains(&sequence_number)
        };
        if !selected {
            continue;
        }

        let updated_flags = match request.kind {
            StoreType::Replace => context.store.set_flags(&message.id, &flags).await,
            StoreType::Add => context.store.add_flags(&message.id, &flags).await,
            StoreType::Remove => context.store.remove_flags(&message.id, &flags).await,
        };
        let updated_flags = match updated_flags {
            Ok(flags) => flags,
            Err(error) => {
                return send_internal_error(connection, tag, error)
                    .await
                    .map(|_| ());
            }
        };

        if request.response == StoreResponse::Answer {
            let mut out = Vec::new();
            out.extend_from_slice(format!("* {sequence_number} FETCH (").as_bytes());
            append_flags(&mut out, &updated_flags);
            if request.uid {
                out.extend_from_slice(format!(" UID {}", message.uid).as_bytes());
            }
            out.extend_from_slice(b")\r\n");
            connection.send(&out).await?;
        }
    }

    connection.status(tag, "OK", "STORE completed").await
}

async fn handle_search(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    charset: Option<Charset<'static>>,
    criteria: &imap_types::core::Vec1<SearchKey<'static>>,
    uid: bool,
) -> io::Result<()> {
    if !require_selected(connection, tag).await? {
        return Ok(());
    }

    if let Some(charset) = charset {
        let charset_name: &str = charset.as_ref();
        if !charset_name.eq_ignore_ascii_case("UTF-8")
            && !charset_name.eq_ignore_ascii_case("US-ASCII")
        {
            connection
                .status(
                    tag,
                    "NO",
                    "[BADCHARSET (UTF-8 US-ASCII)] Unsupported charset",
                )
                .await?;
            return Ok(());
        }
    }

    let Some(mailbox_id) = connection
        .session
        .as_ref()
        .map(|session| session.id.clone())
    else {
        return Ok(());
    };
    let Some(folder_id) = connection
        .selected
        .as_ref()
        .map(|selected| selected.folder_id.clone())
    else {
        return Ok(());
    };

    let messages = match context.store.list_messages(&mailbox_id, &folder_id).await {
        Ok(messages) => messages,
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    };
    let max_sequence = u32::try_from(messages.len()).unwrap_or(u32::MAX);
    let max_uid = messages
        .last()
        .and_then(|message| u32::try_from(message.uid).ok())
        .unwrap_or(0);
    let criteria: &[SearchKey<'_>] = criteria.as_ref();
    let mut results = Vec::new();

    for (index, message) in messages.iter().enumerate() {
        let raw = match context.store.read_message(message).await {
            Ok(raw) => raw,
            Err(error) => {
                return send_internal_error(connection, tag, error)
                    .await
                    .map(|_| ());
            }
        };
        let parsed = MessageParser::default().parse(&raw);
        let sequence_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
        if criteria.iter().all(|key| {
            search_matches(
                key,
                message,
                &raw,
                parsed.as_ref(),
                sequence_number,
                max_sequence,
                max_uid,
            )
        }) {
            if uid {
                results.push(u32::try_from(message.uid).unwrap_or(u32::MAX));
            } else {
                results.push(sequence_number);
            }
        }
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"* SEARCH");
    for result in results {
        out.extend_from_slice(format!(" {result}").as_bytes());
    }
    out.extend_from_slice(b"\r\n");
    push_tagged(&mut out, tag, "OK", "SEARCH completed");
    connection.send(&out).await?;
    Ok(())
}

fn search_matches(
    key: &SearchKey<'_>,
    message: &Message,
    raw: &[u8],
    parsed: Option<&ParsedMessage<'_>>,
    sequence: u32,
    max_sequence: u32,
    max_uid: u32,
) -> bool {
    match key {
        SearchKey::All => true,
        SearchKey::Answered => has_flag(&message.flags, FLAG_ANSWERED),
        SearchKey::Unanswered => !has_flag(&message.flags, FLAG_ANSWERED),
        SearchKey::Deleted => has_flag(&message.flags, FLAG_DELETED),
        SearchKey::Undeleted => !has_flag(&message.flags, FLAG_DELETED),
        SearchKey::Draft => has_flag(&message.flags, FLAG_DRAFT),
        SearchKey::Undraft => !has_flag(&message.flags, FLAG_DRAFT),
        SearchKey::Flagged => has_flag(&message.flags, FLAG_FLAGGED),
        SearchKey::Unflagged => !has_flag(&message.flags, FLAG_FLAGGED),
        SearchKey::Seen => has_flag(&message.flags, FLAG_SEEN),
        SearchKey::Unseen => !has_flag(&message.flags, FLAG_SEEN),
        SearchKey::Recent => false,
        SearchKey::New => false,
        SearchKey::Old => true,
        SearchKey::Bcc(value) => search_header_text(parsed, "Bcc", value),
        SearchKey::Cc(value) => search_header_text(parsed, "Cc", value),
        SearchKey::From(value) => search_header_text(parsed, "From", value),
        SearchKey::To(value) => search_header_text(parsed, "To", value),
        SearchKey::Subject(value) => parsed
            .and_then(|message| message.subject())
            .map(|subject| contains_case_insensitive(subject, &astring_value(value)))
            .unwrap_or(false),
        SearchKey::Body(value) => contains_case_insensitive(
            &message::searchable_body(raw, parsed),
            &astring_value(value),
        ),
        SearchKey::Text(value) => contains_case_insensitive(
            &message::searchable_text(raw, parsed),
            &astring_value(value),
        ),
        SearchKey::Header(name, value) => {
            let Some(name) = protocol::astring_to_string(name).ok() else {
                return false;
            };
            search_header_text(parsed, &name, value)
        }
        SearchKey::Keyword(atom) => has_flag(&message.flags, atom.as_ref()),
        SearchKey::Unkeyword(atom) => !has_flag(&message.flags, atom.as_ref()),
        SearchKey::Larger(size) => message.size_bytes > i64::from(*size),
        SearchKey::Smaller(size) => message.size_bytes < i64::from(*size),
        SearchKey::Before(date) => internal_date(&message.internal_date)
            .map(|value| value.date_naive() < *date.as_ref())
            .unwrap_or(false),
        SearchKey::On(date) => internal_date(&message.internal_date)
            .map(|value| value.date_naive() == *date.as_ref())
            .unwrap_or(false),
        SearchKey::Since(date) => internal_date(&message.internal_date)
            .map(|value| value.date_naive() >= *date.as_ref())
            .unwrap_or(false),
        SearchKey::SentBefore(date) => message_date(parsed)
            .map(|value| value < *date.as_ref())
            .unwrap_or(false),
        SearchKey::SentOn(date) => message_date(parsed)
            .map(|value| value == *date.as_ref())
            .unwrap_or(false),
        SearchKey::SentSince(date) => message_date(parsed)
            .map(|value| value >= *date.as_ref())
            .unwrap_or(false),
        SearchKey::SequenceSet(sequence_set) => {
            protocol::sequence_set_values(sequence_set, max_sequence).contains(&sequence)
        }
        SearchKey::Uid(sequence_set) => {
            let uid = u32::try_from(message.uid).unwrap_or(u32::MAX);
            protocol::sequence_set_values(sequence_set, max_uid).contains(&uid)
        }
        SearchKey::Not(inner) => {
            !search_matches(inner, message, raw, parsed, sequence, max_sequence, max_uid)
        }
        SearchKey::Or(left, right) => {
            search_matches(left, message, raw, parsed, sequence, max_sequence, max_uid)
                || search_matches(right, message, raw, parsed, sequence, max_sequence, max_uid)
        }
        SearchKey::And(values) => values
            .as_ref()
            .iter()
            .all(|key| search_matches(key, message, raw, parsed, sequence, max_sequence, max_uid)),
    }
}

fn astring_value(value: &imap_types::core::AString<'_>) -> String {
    protocol::astring_to_string(value).unwrap_or_default()
}

fn search_header_text(
    parsed: Option<&ParsedMessage<'_>>,
    field: &str,
    value: &imap_types::core::AString<'_>,
) -> bool {
    parsed
        .and_then(|message| message.header_raw(field))
        .map(|text| contains_case_insensitive(text, &astring_value(value)))
        .unwrap_or(false)
}

fn contains_case_insensitive(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn internal_date(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|value| value.with_timezone(&Utc))
}

fn message_date(parsed: Option<&ParsedMessage<'_>>) -> Option<chrono::NaiveDate> {
    let date = parsed?.date()?;
    chrono::NaiveDate::from_ymd_opt(
        i32::from(date.year),
        u32::from(date.month),
        u32::from(date.day),
    )
}

async fn handle_append(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    mailbox: &ImapMailbox<'_>,
    flags: &[Flag<'static>],
    _date: Option<imap_types::datetime::DateTime>,
    message: LiteralOrLiteral8<'static>,
) -> io::Result<()> {
    if !require_authenticated(connection, tag).await? {
        return Ok(());
    }

    let Some(mailbox_id) = connection
        .session
        .as_ref()
        .map(|session| session.id.clone())
    else {
        return Ok(());
    };
    let name = match protocol::mailbox_name(mailbox) {
        Ok(name) => name,
        Err(_) => {
            connection
                .status(tag, "BAD", "Invalid mailbox name")
                .await?;
            return Ok(());
        }
    };
    let folder = match find_folder(&context.store, &mailbox_id, &name).await {
        Ok(Some(folder)) => folder,
        Ok(None) => {
            connection
                .status(tag, "NO", "[TRYCREATE] No such mailbox")
                .await?;
            return Ok(());
        }
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    };
    if connection
        .selected
        .as_ref()
        .is_some_and(|selected| selected.read_only && selected.folder_id == folder.id)
    {
        connection
            .status(tag, "NO", "[READ-ONLY] Mailbox is read-only")
            .await?;
        return Ok(());
    }

    let flags = match flags
        .iter()
        .map(protocol::flag_to_stored)
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(flags) => flags,
        Err(()) => {
            connection.status(tag, "BAD", "Unsupported flag").await?;
            return Ok(());
        }
    };

    let data = match &message {
        LiteralOrLiteral8::Literal(literal) => literal.data(),
        LiteralOrLiteral8::Literal8(literal) => literal.data.as_ref(),
    };
    if data.len() > context.max_message_bytes {
        connection
            .status(tag, "NO", "[TOOBIG] Message is too large")
            .await?;
        return Ok(());
    }

    match context
        .store
        .append_message(&mailbox_id, &folder.id, data, &flags)
        .await
    {
        Ok(message) => {
            if let Err(error) = refresh_selected(connection, context).await {
                tracing::error!(error = %error, "IMAP APPEND refresh failed");
            }
            connection
                .status(
                    tag,
                    "OK",
                    &format!(
                        "[APPENDUID {} {}] APPEND completed",
                        folder.uid_validity, message.uid
                    ),
                )
                .await?;
        }
        Err(CoreError::Validation(message)) => {
            connection
                .status(tag, "NO", &format!("[CANNOT] {message}"))
                .await?;
        }
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    }

    Ok(())
}

async fn handle_expunge(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    uid_set: Option<&imap_types::sequence::SequenceSet>,
) -> io::Result<()> {
    if !require_selected(connection, tag).await? {
        return Ok(());
    }

    let Some(mailbox_id) = connection
        .session
        .as_ref()
        .map(|session| session.id.clone())
    else {
        return Ok(());
    };
    let Some((folder_id, read_only)) = connection
        .selected
        .as_ref()
        .map(|selected| (selected.folder_id.clone(), selected.read_only))
    else {
        return Ok(());
    };
    if read_only {
        connection
            .status(tag, "NO", "[READ-ONLY] Mailbox is read-only")
            .await?;
        return Ok(());
    }

    let messages = match context.store.list_messages(&mailbox_id, &folder_id).await {
        Ok(messages) => messages,
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    };
    let requested_uids: Option<Vec<i64>> = uid_set.map(|sequence_set| {
        let max_uid = messages
            .last()
            .and_then(|message| u32::try_from(message.uid).ok())
            .unwrap_or(0);
        let requested: BTreeSet<u32> = protocol::sequence_set_values(sequence_set, max_uid)
            .into_iter()
            .collect();
        messages
            .iter()
            .filter(|message| u32::try_from(message.uid).is_ok_and(|uid| requested.contains(&uid)))
            .map(|message| message.uid)
            .collect()
    });

    let removed_uids = match requested_uids {
        Some(uids) => {
            context
                .store
                .expunge_deleted_uids(&mailbox_id, &folder_id, &uids)
                .await
        }
        None => context.store.expunge_deleted(&mailbox_id, &folder_id).await,
    };
    let removed_uids = match removed_uids {
        Ok(removed_uids) => removed_uids,
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    };
    let removed: BTreeSet<u32> = removed_uids
        .iter()
        .filter_map(|uid| u32::try_from(*uid).ok())
        .collect();

    let mut out = Vec::new();
    let mut removed_so_far = 0u32;
    for (index, message) in messages.iter().enumerate() {
        let uid = u32::try_from(message.uid).unwrap_or(u32::MAX);
        if removed.contains(&uid) {
            let original_sequence = u32::try_from(index + 1).unwrap_or(u32::MAX);
            let sequence = original_sequence.saturating_sub(removed_so_far);
            out.extend_from_slice(format!("* {sequence} EXPUNGE\r\n").as_bytes());
            removed_so_far = removed_so_far.saturating_add(1);
        }
    }

    if let Some(selected) = connection.selected.as_mut() {
        selected.known_uids = messages
            .iter()
            .filter(|message| {
                u32::try_from(message.uid)
                    .map(|uid| !removed.contains(&uid))
                    .unwrap_or(true)
            })
            .map(|message| message.uid)
            .collect();
    }
    push_tagged(&mut out, tag, "OK", "EXPUNGE completed");
    connection.send(&out).await?;
    Ok(())
}

struct CopyOutcome {
    source_folder_id: String,
    source_uids: Vec<i64>,
    destination_uid_validity: i64,
    destination_uids: Vec<i64>,
}

async fn copy_messages(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    sequence_set: &imap_types::sequence::SequenceSet,
    mailbox: &ImapMailbox<'_>,
    uid: bool,
    move_command: bool,
) -> io::Result<Option<CopyOutcome>> {
    if !require_selected(connection, tag).await? {
        return Ok(None);
    }

    let Some(mailbox_id) = connection
        .session
        .as_ref()
        .map(|session| session.id.clone())
    else {
        return Ok(None);
    };
    let Some(folder_id) = connection
        .selected
        .as_ref()
        .map(|selected| selected.folder_id.clone())
    else {
        return Ok(None);
    };

    let name = match protocol::mailbox_name(mailbox) {
        Ok(name) => name,
        Err(_) => {
            connection
                .status(tag, "BAD", "Invalid mailbox name")
                .await?;
            return Ok(None);
        }
    };
    let destination = match find_folder(&context.store, &mailbox_id, &name).await {
        Ok(Some(folder)) => folder,
        Ok(None) => {
            connection
                .status(tag, "NO", "[TRYCREATE] No such mailbox")
                .await?;
            return Ok(None);
        }
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| None);
        }
    };
    if move_command && destination.id == folder_id {
        connection
            .status(
                tag,
                "NO",
                "[CANNOT] Source and destination mailboxes are the same",
            )
            .await?;
        return Ok(None);
    }

    let messages = match context.store.list_messages(&mailbox_id, &folder_id).await {
        Ok(messages) => messages,
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| None);
        }
    };
    let max_value = if uid {
        messages
            .last()
            .and_then(|message| u32::try_from(message.uid).ok())
            .unwrap_or(0)
    } else {
        u32::try_from(messages.len()).unwrap_or(u32::MAX)
    };
    let requested_values = protocol::sequence_set_values(sequence_set, max_value);

    let mut outcome = CopyOutcome {
        source_folder_id: folder_id,
        source_uids: Vec::new(),
        destination_uid_validity: destination.uid_validity,
        destination_uids: Vec::new(),
    };

    for (index, message) in messages.iter().enumerate() {
        let sequence_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let uid_value = u32::try_from(message.uid).unwrap_or(u32::MAX);
        let selected = if uid {
            requested_values.contains(&uid_value)
        } else {
            requested_values.contains(&sequence_number)
        };
        if !selected {
            continue;
        }

        let raw = match context.store.read_message(message).await {
            Ok(raw) => raw,
            Err(error) => {
                return send_internal_error(connection, tag, error)
                    .await
                    .map(|_| None);
            }
        };
        let copied = match context
            .store
            .append_message(&mailbox_id, &destination.id, &raw, &message.flags)
            .await
        {
            Ok(copied) => copied,
            Err(error) => {
                return send_internal_error(connection, tag, error)
                    .await
                    .map(|_| None);
            }
        };
        outcome.source_uids.push(message.uid);
        outcome.destination_uids.push(copied.uid);
    }

    Ok(Some(outcome))
}

fn copyuid_response(verb: &str, outcome: &CopyOutcome) -> String {
    if outcome.source_uids.is_empty() {
        return format!("{verb} completed");
    }

    format!(
        "[COPYUID {} {} {}] {verb} completed",
        outcome.destination_uid_validity,
        protocol::format_uid_set(&outcome.source_uids),
        protocol::format_uid_set(&outcome.destination_uids)
    )
}

async fn handle_copy(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    sequence_set: &imap_types::sequence::SequenceSet,
    mailbox: &ImapMailbox<'_>,
    uid: bool,
) -> io::Result<()> {
    let Some(outcome) =
        copy_messages(connection, context, tag, sequence_set, mailbox, uid, false).await?
    else {
        return Ok(());
    };

    if let Err(error) = refresh_selected(connection, context).await {
        tracing::error!(error = %error, "IMAP COPY refresh failed");
    }
    connection
        .status(tag, "OK", &copyuid_response("COPY", &outcome))
        .await
}

async fn handle_move(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    sequence_set: &imap_types::sequence::SequenceSet,
    mailbox: &ImapMailbox<'_>,
    uid: bool,
) -> io::Result<()> {
    if !require_selected(connection, tag).await? {
        return Ok(());
    }
    if connection
        .selected
        .as_ref()
        .is_some_and(|selected| selected.read_only)
    {
        connection
            .status(tag, "NO", "[READ-ONLY] Mailbox is read-only")
            .await?;
        return Ok(());
    }
    let Some(mailbox_id) = connection
        .session
        .as_ref()
        .map(|session| session.id.clone())
    else {
        return Ok(());
    };

    let Some(outcome) =
        copy_messages(connection, context, tag, sequence_set, mailbox, uid, true).await?
    else {
        return Ok(());
    };

    if let Err(error) = context
        .store
        .remove_messages_by_uids(&mailbox_id, &outcome.source_folder_id, &outcome.source_uids)
        .await
    {
        return send_internal_error(connection, tag, error)
            .await
            .map(|_| ());
    }

    if let Err(error) = refresh_selected(connection, context).await {
        tracing::error!(error = %error, "IMAP MOVE refresh failed");
    }
    connection
        .status(tag, "OK", &copyuid_response("MOVE", &outcome))
        .await
}

async fn handle_create(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    mailbox: &ImapMailbox<'_>,
) -> io::Result<()> {
    if !require_authenticated(connection, tag).await? {
        return Ok(());
    }
    let Some(session) = connection.session.as_ref() else {
        return Ok(());
    };
    let mailbox_id = session.id.clone();

    let name = match protocol::mailbox_name(mailbox) {
        Ok(name) => name,
        Err(_) => {
            connection
                .status(tag, "BAD", "Invalid mailbox name")
                .await?;
            return Ok(());
        }
    };

    if name.eq_ignore_ascii_case("INBOX") {
        connection
            .status(tag, "NO", "[ALREADYEXISTS] INBOX already exists")
            .await?;
        return Ok(());
    }

    match context
        .store
        .create_folder(&mailbox_id, &name, None, None)
        .await
    {
        Ok(_) => {
            connection.status(tag, "OK", "CREATE completed").await?;
        }
        Err(CoreError::Conflict(_)) => {
            connection
                .status(tag, "NO", "[ALREADYEXISTS] Mailbox already exists")
                .await?;
        }
        Err(CoreError::Validation(message)) => {
            connection
                .status(tag, "NO", &format!("[CANNOT] {message}"))
                .await?;
        }
        Err(error) => {
            tracing::error!(error = %error, "IMAP CREATE failed");
            connection
                .status(tag, "NO", "[SERVERBUG] Internal error")
                .await?;
        }
    }

    Ok(())
}

async fn handle_delete(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    mailbox: &ImapMailbox<'_>,
) -> io::Result<()> {
    if !require_authenticated(connection, tag).await? {
        return Ok(());
    }
    let Some(mailbox_id) = connection
        .session
        .as_ref()
        .map(|session| session.id.clone())
    else {
        return Ok(());
    };
    let name = match protocol::mailbox_name(mailbox) {
        Ok(name) => name,
        Err(_) => {
            connection
                .status(tag, "BAD", "Invalid mailbox name")
                .await?;
            return Ok(());
        }
    };
    if name.eq_ignore_ascii_case("INBOX") {
        connection
            .status(tag, "NO", "[CANNOT] INBOX cannot be deleted")
            .await?;
        return Ok(());
    }

    let folder = match find_folder(&context.store, &mailbox_id, &name).await {
        Ok(Some(folder)) => folder,
        Ok(None) => {
            connection
                .status(tag, "NO", "[NONEXISTENT] No such mailbox")
                .await?;
            return Ok(());
        }
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    };
    if connection
        .selected
        .as_ref()
        .is_some_and(|selected| selected.folder_id == folder.id)
    {
        connection
            .status(tag, "NO", "[CANNOT] Selected mailbox cannot be deleted")
            .await?;
        return Ok(());
    }

    match context.store.delete_folder(&mailbox_id, &folder.id).await {
        Ok(_) => {
            connection.status(tag, "OK", "DELETE completed").await?;
        }
        Err(CoreError::NotFound(_)) => {
            connection
                .status(tag, "NO", "[NONEXISTENT] No such mailbox")
                .await?;
        }
        Err(CoreError::Validation(message)) | Err(CoreError::Conflict(message)) => {
            connection
                .status(tag, "NO", &format!("[CANNOT] {message}"))
                .await?;
        }
        Err(error) => {
            tracing::error!(error = %error, "IMAP DELETE failed");
            connection
                .status(tag, "NO", "[SERVERBUG] Internal error")
                .await?;
        }
    }

    Ok(())
}

async fn handle_rename(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    from: &ImapMailbox<'_>,
    to: &ImapMailbox<'_>,
) -> io::Result<()> {
    if !require_authenticated(connection, tag).await? {
        return Ok(());
    }
    let Some(mailbox_id) = connection
        .session
        .as_ref()
        .map(|session| session.id.clone())
    else {
        return Ok(());
    };

    let from_name = match protocol::mailbox_name(from) {
        Ok(name) => name,
        Err(_) => {
            connection
                .status(tag, "BAD", "Invalid source mailbox name")
                .await?;
            return Ok(());
        }
    };
    let to_name = match protocol::mailbox_name(to) {
        Ok(name) => name,
        Err(_) => {
            connection
                .status(tag, "BAD", "Invalid destination mailbox name")
                .await?;
            return Ok(());
        }
    };
    if from_name.eq_ignore_ascii_case("INBOX") {
        connection
            .status(tag, "NO", "[CANNOT] INBOX cannot be renamed")
            .await?;
        return Ok(());
    }
    if to_name.eq_ignore_ascii_case("INBOX") {
        connection
            .status(tag, "NO", "[ALREADYEXISTS] INBOX already exists")
            .await?;
        return Ok(());
    }

    let folder = match find_folder(&context.store, &mailbox_id, &from_name).await {
        Ok(Some(folder)) => folder,
        Ok(None) => {
            connection
                .status(tag, "NO", "[NONEXISTENT] No such mailbox")
                .await?;
            return Ok(());
        }
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    };
    if connection
        .selected
        .as_ref()
        .is_some_and(|selected| selected.folder_id == folder.id)
    {
        connection
            .status(tag, "NO", "[CANNOT] Selected mailbox cannot be renamed")
            .await?;
        return Ok(());
    }

    match context
        .store
        .rename_folder(&mailbox_id, &folder.id, &to_name)
        .await
    {
        Ok(_) => {
            connection.status(tag, "OK", "RENAME completed").await?;
        }
        Err(CoreError::Conflict(_)) => {
            connection
                .status(tag, "NO", "[ALREADYEXISTS] Mailbox already exists")
                .await?;
        }
        Err(CoreError::Validation(message)) => {
            connection
                .status(tag, "NO", &format!("[CANNOT] {message}"))
                .await?;
        }
        Err(CoreError::NotFound(_)) => {
            connection
                .status(tag, "NO", "[NONEXISTENT] No such mailbox")
                .await?;
        }
        Err(error) => {
            tracing::error!(error = %error, "IMAP RENAME failed");
            connection
                .status(tag, "NO", "[SERVERBUG] Internal error")
                .await?;
        }
    }

    Ok(())
}

async fn handle_subscription(
    connection: &mut ImapConnection,
    context: &ImapContext,
    tag: &str,
    mailbox: &ImapMailbox<'_>,
    subscribe: bool,
) -> io::Result<()> {
    if !require_authenticated(connection, tag).await? {
        return Ok(());
    }
    let Some(mailbox_id) = connection
        .session
        .as_ref()
        .map(|session| session.id.clone())
    else {
        return Ok(());
    };
    let name = match protocol::mailbox_name(mailbox) {
        Ok(name) => name,
        Err(_) => {
            connection
                .status(tag, "BAD", "Invalid mailbox name")
                .await?;
            return Ok(());
        }
    };
    let folder = match find_folder(&context.store, &mailbox_id, &name).await {
        Ok(folder) => folder,
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    };

    let result = if subscribe {
        match folder {
            Some(folder) => {
                context
                    .store
                    .subscribe_folder(&mailbox_id, &folder.id)
                    .await
            }
            None => {
                connection
                    .status(tag, "NO", "[NONEXISTENT] No such mailbox")
                    .await?;
                return Ok(());
            }
        }
    } else if let Some(folder) = folder {
        context
            .store
            .unsubscribe_folder(&mailbox_id, &folder.id)
            .await
    } else {
        Ok(())
    };

    match result {
        Ok(()) => {
            connection
                .status(
                    tag,
                    "OK",
                    if subscribe {
                        "SUBSCRIBE completed"
                    } else {
                        "UNSUBSCRIBE completed"
                    },
                )
                .await?;
        }
        Err(error) => {
            return send_internal_error(connection, tag, error)
                .await
                .map(|_| ());
        }
    }

    Ok(())
}

async fn refresh_selected(
    connection: &mut ImapConnection,
    context: &ImapContext,
) -> Result<(), CoreError> {
    let Some(mailbox_id) = connection
        .session
        .as_ref()
        .map(|session| session.id.clone())
    else {
        return Ok(());
    };
    let Some((folder_id, known_uids)) = connection
        .selected
        .as_ref()
        .map(|selected| (selected.folder_id.clone(), selected.known_uids.clone()))
    else {
        return Ok(());
    };

    let messages = context.store.list_messages(&mailbox_id, &folder_id).await?;
    let current_uids: Vec<i64> = messages.iter().map(|message| message.uid).collect();
    let mut out = Vec::new();
    let mut removed_so_far = 0u32;
    let mut removed_any = false;
    for (index, uid) in known_uids.iter().enumerate() {
        if !current_uids.contains(uid) {
            let sequence = u32::try_from(index + 1)
                .unwrap_or(u32::MAX)
                .saturating_sub(removed_so_far);
            out.extend_from_slice(format!("* {sequence} EXPUNGE\r\n").as_bytes());
            removed_so_far = removed_so_far.saturating_add(1);
            removed_any = true;
        }
    }

    let added = current_uids.iter().any(|uid| !known_uids.contains(uid));
    if removed_any || added {
        out.extend_from_slice(format!("* {} EXISTS\r\n", current_uids.len()).as_bytes());
    }

    if !out.is_empty() {
        connection.send(&out).await?;
    }
    if let Some(selected) = connection.selected.as_mut() {
        selected.known_uids = current_uids;
    }

    Ok(())
}

fn has_flag(flags: &[String], flag: &str) -> bool {
    flags.iter().any(|value| value.eq_ignore_ascii_case(flag))
}
