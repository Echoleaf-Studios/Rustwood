use std::{io, net::SocketAddr, sync::Arc, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use rustwood_core::{
    accounts,
    error::CoreError,
    mailstore::MessageStore,
    metrics,
    models::Mailbox,
    queue::DeliveryQueue,
    rate_limit::AuthLimiter,
    routing::{self, RecipientRoute},
};
use rustwood_tls::{ConnectionStream, TlsAcceptor};
use sqlx::AnyPool;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Semaphore,
    time::timeout,
};

use crate::protocol::{parse_mail_from, parse_rcpt_to};

const MAX_COMMAND_LINE_BYTES: usize = 4096;
const MAX_AUTH_LINE_BYTES: usize = 4096;
const MAX_DATA_LINE_BYTES: usize = 64 * 1024;
const MAX_RECIPIENTS: usize = 100;

#[derive(Clone)]
pub struct SmtpContext {
    pub hostname: String,
    pub pool: AnyPool,
    pub store: MessageStore,
    pub delivery_queue: DeliveryQueue,
    pub max_message_bytes: usize,
    pub command_timeout: Duration,
    pub max_connections: usize,
    pub tls: Option<TlsAcceptor>,
    pub auth_limiter: AuthLimiter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SmtpMode {
    Inbound,
    Submission,
}

pub struct SmtpServer {
    listener: TcpListener,
    context: SmtpContext,
    connections: Arc<Semaphore>,
    mode: SmtpMode,
    secure: bool,
}

impl SmtpServer {
    pub async fn bind(address: SocketAddr, context: SmtpContext) -> io::Result<Self> {
        Self::bind_with_mode(address, context, SmtpMode::Inbound, false).await
    }

    pub async fn bind_submission(address: SocketAddr, context: SmtpContext) -> io::Result<Self> {
        Self::bind_with_mode(address, context, SmtpMode::Submission, false).await
    }

    pub async fn bind_submission_tls(
        address: SocketAddr,
        context: SmtpContext,
    ) -> io::Result<Self> {
        if context.tls.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "SMTP TLS is not configured",
            ));
        }
        Self::bind_with_mode(address, context, SmtpMode::Submission, true).await
    }

    async fn bind_with_mode(
        address: SocketAddr,
        context: SmtpContext,
        mode: SmtpMode,
        secure: bool,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind(address).await?;
        Ok(Self {
            listener,
            connections: Arc::new(Semaphore::new(context.max_connections)),
            context,
            mode,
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
                    tracing::warn!(peer = %peer, "SMTP connection limit reached");
                    if self.secure {
                        drop(stream);
                    } else {
                        let timeout_duration = self.context.command_timeout;
                        tokio::spawn(async move {
                            let mut stream = stream;
                            let _ = timeout(timeout_duration, async {
                                let _ = stream
                                    .write_all(
                                        b"421 4.7.0 Too many connections, try again later\r\n",
                                    )
                                    .await;
                                let _ = stream.shutdown().await;
                            })
                            .await;
                        });
                    }
                    continue;
                }
            };

            let context = self.context.clone();
            let secure = self.secure;
            let mode = self.mode;
            tokio::spawn(async move {
                let _permit = permit;
                let _ = stream.set_nodelay(true);
                let stream = if secure {
                    let Some(acceptor) = context.tls.as_ref() else {
                        tracing::error!("SMTP TLS listener has no TLS context");
                        return;
                    };
                    match ConnectionStream::accept_tls(stream, acceptor).await {
                        Ok(stream) => stream,
                        Err(error) => {
                            tracing::debug!(peer = %peer, error = %error, "SMTP TLS handshake failed");
                            return;
                        }
                    }
                } else {
                    ConnectionStream::Plain(stream)
                };

                if let Err(error) = handle_connection(stream, peer, context, mode).await {
                    tracing::debug!(peer = %peer, error = %error, "SMTP connection ended with an error");
                }
            });
        }
    }
}

struct SmtpConnection {
    stream: ConnectionStream,
    read_buffer: Vec<u8>,
    authenticated: Option<Mailbox>,
    peer: SocketAddr,
}

impl SmtpConnection {
    fn new(stream: ConnectionStream, peer: SocketAddr) -> Self {
        Self {
            stream,
            read_buffer: Vec::new(),
            authenticated: None,
            peer,
        }
    }

    fn is_tls(&self) -> bool {
        self.stream.is_tls()
    }

    fn clear_buffered_input(&mut self) {
        self.read_buffer.clear();
    }

    async fn reply(&mut self, code: u16, message: &str) -> io::Result<()> {
        let line = format!("{code} {message}\r\n");
        self.stream.write_all(line.as_bytes()).await?;
        self.stream.flush().await
    }

    async fn write_lines(&mut self, lines: &[String]) -> io::Result<()> {
        for line in lines {
            self.stream.write_all(line.as_bytes()).await?;
            self.stream.write_all(b"\r\n").await?;
        }
        self.stream.flush().await
    }

    async fn read_line(&mut self, max_len: usize) -> Result<Option<Vec<u8>>, LineError> {
        loop {
            if let Some(index) = self.read_buffer.iter().position(|byte| *byte == b'\n') {
                let mut line = self.read_buffer[..index].to_vec();
                self.read_buffer.drain(..=index);

                if line.ends_with(b"\r") {
                    line.pop();
                }

                if line.len() > max_len {
                    return Err(LineError::TooLong);
                }

                return Ok(Some(line));
            }

            if self.read_buffer.len() > max_len {
                return Err(LineError::TooLong);
            }

            let mut chunk = [0u8; 8192];
            let read = self.stream.read(&mut chunk).await.map_err(LineError::Io)?;

            if read == 0 {
                if self.read_buffer.is_empty() {
                    return Ok(None);
                }

                return Err(LineError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "connection closed before the end of a line",
                )));
            }

            self.read_buffer.extend_from_slice(&chunk[..read]);
        }
    }

    async fn read_data(&mut self, context: &SmtpContext) -> Result<DataOutcome, DataReadError> {
        let mut message = Vec::new();
        let mut too_large = false;

        loop {
            let line =
                match timeout(context.command_timeout, self.read_line(MAX_DATA_LINE_BYTES)).await {
                    Ok(Ok(Some(line))) => line,
                    Ok(Ok(None)) => {
                        return Err(DataReadError::Io(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "connection closed during DATA",
                        )));
                    }
                    Ok(Err(LineError::TooLong)) => return Err(DataReadError::LineTooLong),
                    Ok(Err(LineError::Io(error))) => return Err(DataReadError::Io(error)),
                    Err(_) => return Err(DataReadError::Timeout),
                };

            if line == b"." {
                break;
            }

            let content = if line.first() == Some(&b'.') {
                &line[1..]
            } else {
                &line[..]
            };

            if too_large {
                continue;
            }

            let required = message
                .len()
                .saturating_add(content.len())
                .saturating_add(2);

            if required > context.max_message_bytes {
                too_large = true;
                message.clear();
                continue;
            }

            message.extend_from_slice(content);
            message.extend_from_slice(b"\r\n");
        }

        if too_large {
            Ok(DataOutcome::TooLarge)
        } else {
            Ok(DataOutcome::Message(message))
        }
    }
}

enum LineError {
    Io(io::Error),
    TooLong,
}

enum DataOutcome {
    Message(Vec<u8>),
    TooLarge,
}

enum DataReadError {
    Io(io::Error),
    Timeout,
    LineTooLong,
}

struct Recipient {
    email: String,
    route: RecipientRoute,
}

struct Transaction {
    sender: String,
    recipients: Vec<Recipient>,
}

enum AuthOutcome {
    Done,
    Close,
}

async fn handle_auth(
    connection: &mut SmtpConnection,
    context: &SmtpContext,
    mode: SmtpMode,
    arguments: &str,
) -> io::Result<AuthOutcome> {
    if mode != SmtpMode::Submission {
        connection
            .reply(502, "5.5.1 AUTH is not available here")
            .await?;
        return Ok(AuthOutcome::Done);
    }

    if connection.authenticated.is_some() {
        connection.reply(503, "5.5.1 Already authenticated").await?;
        return Ok(AuthOutcome::Done);
    }

    if context.tls.is_some() && !connection.is_tls() {
        connection
            .reply(538, "5.7.11 Encryption required for authentication")
            .await?;
        return Ok(AuthOutcome::Done);
    }

    let mut parts = arguments.split_whitespace();
    let Some(mechanism) = parts.next() else {
        connection
            .reply(501, "5.5.4 AUTH requires a mechanism")
            .await?;
        return Ok(AuthOutcome::Done);
    };
    let initial = parts.next();
    if parts.next().is_some() {
        connection
            .reply(501, "5.5.4 Too many AUTH arguments")
            .await?;
        return Ok(AuthOutcome::Done);
    }

    if initial == Some("*") {
        connection
            .reply(501, "5.7.0 Authentication cancelled")
            .await?;
        return Ok(AuthOutcome::Done);
    }

    let (username, password) = match mechanism.to_ascii_uppercase().as_str() {
        "PLAIN" => {
            let response = match initial {
                Some(value) => value.to_string(),
                None => {
                    connection.reply(334, "").await?;
                    match read_auth_response(connection, context.command_timeout).await {
                        Ok(response) => response,
                        Err(outcome) => return Ok(outcome),
                    }
                }
            };

            if response == "*" {
                connection
                    .reply(501, "5.7.0 Authentication cancelled")
                    .await?;
                return Ok(AuthOutcome::Done);
            }

            let decoded = match BASE64.decode(response.as_bytes()) {
                Ok(decoded) => decoded,
                Err(_) => {
                    connection
                        .reply(501, "5.5.2 Cannot decode authentication response")
                        .await?;
                    return Ok(AuthOutcome::Done);
                }
            };

            let mut fields = decoded.split(|byte| *byte == 0);
            let (Some(authzid), Some(authcid), Some(password), None) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                connection
                    .reply(535, "5.7.8 Authentication credentials invalid")
                    .await?;
                return Ok(AuthOutcome::Done);
            };

            if !authzid.is_empty() && authzid != authcid {
                connection
                    .reply(535, "5.7.8 Authentication credentials invalid")
                    .await?;
                return Ok(AuthOutcome::Done);
            }

            let Ok(username) = std::str::from_utf8(authcid) else {
                connection
                    .reply(535, "5.7.8 Authentication credentials invalid")
                    .await?;
                return Ok(AuthOutcome::Done);
            };
            let Ok(password) = std::str::from_utf8(password) else {
                connection
                    .reply(535, "5.7.8 Authentication credentials invalid")
                    .await?;
                return Ok(AuthOutcome::Done);
            };

            (username.to_string(), password.to_string())
        }
        "LOGIN" => {
            let username = match initial {
                Some("=") | None => {
                    connection.reply(334, "VXNlcm5hbWU6").await?;
                    match read_auth_response(connection, context.command_timeout).await {
                        Ok(response) => response,
                        Err(outcome) => return Ok(outcome),
                    }
                }
                Some(value) => value.to_string(),
            };
            if username == "*" {
                connection
                    .reply(501, "5.7.0 Authentication cancelled")
                    .await?;
                return Ok(AuthOutcome::Done);
            }

            connection.reply(334, "UGFzc3dvcmQ6").await?;
            let password = match read_auth_response(connection, context.command_timeout).await {
                Ok(response) => response,
                Err(outcome) => return Ok(outcome),
            };
            if password == "*" {
                connection
                    .reply(501, "5.7.0 Authentication cancelled")
                    .await?;
                return Ok(AuthOutcome::Done);
            }

            let Ok(username) = decode_auth_string(&username) else {
                connection
                    .reply(535, "5.7.8 Authentication credentials invalid")
                    .await?;
                return Ok(AuthOutcome::Done);
            };
            let Ok(password) = decode_auth_string(&password) else {
                connection
                    .reply(535, "5.7.8 Authentication credentials invalid")
                    .await?;
                return Ok(AuthOutcome::Done);
            };

            (username, password)
        }
        _ => {
            connection
                .reply(504, "5.5.4 Unrecognized authentication type")
                .await?;
            return Ok(AuthOutcome::Done);
        }
    };

    let ip_key = format!("smtp:ip:{}", connection.peer.ip());
    let account_key = format!("smtp:account:{}", username.trim().to_ascii_lowercase());
    for key in [&ip_key, &account_key] {
        if let Err(retry_after) = context.auth_limiter.check(key) {
            let seconds = retry_after.as_secs().max(1);
            tracing::warn!(
                peer = %connection.peer,
                account = %account_key,
                retry_after_secs = seconds,
                "SMTP login rate limited"
            );
            connection
                .reply(
                    454,
                    &format!(
                        "4.7.0 Too many failed authentication attempts; try again in {seconds} seconds"
                    ),
                )
                .await?;
            return Ok(AuthOutcome::Done);
        }
    }

    match accounts::authenticate_mailbox(&context.pool, &username, &password).await {
        Ok(Some(mailbox)) => {
            context.auth_limiter.record_success(&ip_key);
            context.auth_limiter.record_success(&account_key);
            connection.authenticated = Some(mailbox);
            connection
                .reply(235, "2.7.0 Authentication successful")
                .await?;
        }
        Ok(None) | Err(CoreError::Authentication) => {
            context.auth_limiter.record_failure(&ip_key);
            context.auth_limiter.record_failure(&account_key);
            tracing::warn!(
                peer = %connection.peer,
                account = %account_key,
                "SMTP login failed"
            );
            connection
                .reply(535, "5.7.8 Authentication credentials invalid")
                .await?;
        }
        Err(error) => {
            tracing::error!(error = %error, "SMTP authentication failed");
            connection
                .reply(454, "4.7.0 Temporary authentication failure")
                .await?;
        }
    }

    Ok(AuthOutcome::Done)
}

async fn read_auth_response(
    connection: &mut SmtpConnection,
    timeout_duration: Duration,
) -> Result<String, AuthOutcome> {
    match timeout(timeout_duration, connection.read_line(MAX_AUTH_LINE_BYTES)).await {
        Ok(Ok(Some(line))) => match String::from_utf8(line) {
            Ok(line) => Ok(line.trim().to_string()),
            Err(_) => {
                let _ = connection
                    .reply(501, "5.5.2 Authentication response must be ASCII")
                    .await;
                Err(AuthOutcome::Done)
            }
        },
        Ok(Ok(None)) => Err(AuthOutcome::Close),
        Ok(Err(LineError::TooLong)) => {
            let _ = connection
                .reply(500, "5.5.2 Authentication response too long")
                .await;
            Err(AuthOutcome::Close)
        }
        Ok(Err(LineError::Io(_))) => Err(AuthOutcome::Close),
        Err(_) => {
            let _ = connection
                .reply(421, "4.4.2 Timeout waiting for authentication response")
                .await;
            Err(AuthOutcome::Close)
        }
    }
}

fn decode_auth_string(value: &str) -> Result<String, ()> {
    let decoded = BASE64.decode(value.as_bytes()).map_err(|_| ())?;
    String::from_utf8(decoded).map_err(|_| ())
}

async fn handle_connection(
    stream: ConnectionStream,
    peer: SocketAddr,
    context: SmtpContext,
    mode: SmtpMode,
) -> io::Result<()> {
    let mut connection = SmtpConnection::new(stream, peer);

    connection
        .reply(220, &format!("{} ESMTP Rustwood", context.hostname))
        .await?;

    let mut greeted = false;
    let mut transaction: Option<Transaction> = None;

    loop {
        let line = match timeout(
            context.command_timeout,
            connection.read_line(MAX_COMMAND_LINE_BYTES),
        )
        .await
        {
            Ok(Ok(Some(line))) => line,
            Ok(Ok(None)) => break,
            Ok(Err(LineError::TooLong)) => {
                let _ = connection.reply(500, "5.5.2 Command line too long").await;
                break;
            }
            Ok(Err(LineError::Io(error))) => return Err(error),
            Err(_) => {
                let _ = connection
                    .reply(421, "4.4.2 Idle timeout, closing connection")
                    .await;
                break;
            }
        };

        let command = match std::str::from_utf8(&line) {
            Ok(command) => {
                command.trim_matches(|character: char| character == ' ' || character == '\t')
            }
            Err(_) => {
                connection.reply(500, "5.5.2 Command must be ASCII").await?;
                continue;
            }
        };

        if command.is_empty() {
            connection.reply(500, "5.5.2 Empty command").await?;
            continue;
        }

        let (verb, arguments) =
            match command.find(|character: char| character.is_ascii_whitespace()) {
                Some(index) => (&command[..index], command[index + 1..].trim()),
                None => (command, ""),
            };

        match verb.to_ascii_uppercase().as_str() {
            "EHLO" => {
                if arguments.is_empty() {
                    connection
                        .reply(501, "5.5.4 EHLO requires a domain")
                        .await?;
                    continue;
                }

                greeted = true;
                transaction = None;
                let mut lines = vec![
                    format!("250-{} Hello", context.hostname),
                    format!("250-SIZE {}", context.max_message_bytes),
                    "250-8BITMIME".to_string(),
                    "250-ENHANCEDSTATUSCODES".to_string(),
                ];
                if context.tls.is_some() && !connection.is_tls() {
                    lines.push("250-STARTTLS".to_string());
                }
                if mode == SmtpMode::Submission && (context.tls.is_none() || connection.is_tls()) {
                    lines.push("250-AUTH PLAIN LOGIN".to_string());
                }
                lines.push("250 HELP".to_string());
                connection.write_lines(&lines).await?;
            }
            "HELO" => {
                if arguments.is_empty() {
                    connection
                        .reply(501, "5.5.4 HELO requires a domain")
                        .await?;
                    continue;
                }

                greeted = true;
                transaction = None;
                connection
                    .reply(250, &format!("{} Hello", context.hostname))
                    .await?;
            }
            "MAIL" => {
                if !greeted {
                    connection.reply(503, "5.5.1 Send EHLO/HELO first").await?;
                    continue;
                }

                if transaction.is_some() {
                    connection.reply(503, "5.5.1 Nested MAIL command").await?;
                    continue;
                }

                if mode == SmtpMode::Submission && connection.authenticated.is_none() {
                    connection
                        .reply(530, "5.7.0 Authentication required")
                        .await?;
                    continue;
                }

                match parse_mail_from(arguments) {
                    Ok(mail) => {
                        if mode == SmtpMode::Submission {
                            let authenticated_email = connection
                                .authenticated
                                .as_ref()
                                .map(|mailbox| mailbox.email.as_str())
                                .unwrap_or_default();
                            if mail.address.is_empty()
                                || !mail.address.eq_ignore_ascii_case(authenticated_email)
                            {
                                connection
                                    .reply(
                                        553,
                                        "5.7.1 Sender address must match authenticated user",
                                    )
                                    .await?;
                                continue;
                            }
                        }

                        if mail
                            .declared_size
                            .is_some_and(|size| size > context.max_message_bytes)
                        {
                            connection
                                .reply(552, "5.3.4 Message size exceeds fixed maximum")
                                .await?;
                            continue;
                        }

                        transaction = Some(Transaction {
                            sender: mail.address,
                            recipients: Vec::new(),
                        });
                        connection.reply(250, "2.1.0 Sender accepted").await?;
                    }
                    Err(error) => {
                        connection.reply(501, &format!("5.5.4 {error}")).await?;
                    }
                }
            }
            "RCPT" => {
                if !greeted {
                    connection.reply(503, "5.5.1 Send EHLO/HELO first").await?;
                    continue;
                }

                if transaction.is_none() {
                    connection
                        .reply(503, "5.5.1 Need MAIL command first")
                        .await?;
                    continue;
                }

                let recipient = match parse_rcpt_to(arguments) {
                    Ok(recipient) => recipient,
                    Err(error) => {
                        connection.reply(501, &format!("5.5.4 {error}")).await?;
                        continue;
                    }
                };

                let route =
                    match routing::resolve_recipient(&context.pool, &recipient.address).await {
                        Ok(route) => route,
                        Err(error) => {
                            tracing::error!(error = %error, "SMTP recipient lookup failed");
                            connection
                                .reply(451, "4.3.0 Temporary directory failure")
                                .await?;
                            continue;
                        }
                    };

                let unroutable = match &route {
                    RecipientRoute::UnroutableLocal => true,
                    RecipientRoute::Remote if mode == SmtpMode::Inbound => true,
                    RecipientRoute::Local(local)
                        if local.mailboxes.is_empty() && local.forward_targets.is_empty() =>
                    {
                        true
                    }
                    _ => false,
                };
                if unroutable {
                    connection.reply(550, "5.1.1 No such user here").await?;
                    continue;
                }

                let Some(transaction) = transaction.as_mut() else {
                    continue;
                };

                if transaction
                    .recipients
                    .iter()
                    .any(|existing| existing.email == recipient.address)
                {
                    connection.reply(250, "2.1.5 Duplicate recipient").await?;
                } else if transaction.recipients.len() >= MAX_RECIPIENTS {
                    connection.reply(452, "4.5.3 Too many recipients").await?;
                } else {
                    transaction.recipients.push(Recipient {
                        route,
                        email: recipient.address,
                    });
                    connection.reply(250, "2.1.5 Recipient accepted").await?;
                }
            }
            "DATA" => {
                let Some(current) = transaction.take() else {
                    connection
                        .reply(503, "5.5.1 Need MAIL and RCPT first")
                        .await?;
                    continue;
                };

                if current.recipients.is_empty() {
                    transaction = Some(current);
                    connection
                        .reply(503, "5.5.1 Need at least one RCPT command")
                        .await?;
                    continue;
                }

                connection
                    .reply(354, "End data with <CR><LF>.<CR><LF>")
                    .await?;

                match connection.read_data(&context).await {
                    Ok(DataOutcome::Message(message)) => {
                        let delivery_result = if mode == SmtpMode::Inbound {
                            deliver_message(&context, &current, &message).await
                        } else {
                            let mailbox_id = connection
                                .authenticated
                                .as_ref()
                                .map(|mailbox| mailbox.id.clone());
                            let mut recipients = Vec::new();
                            for recipient in &current.recipients {
                                match &recipient.route {
                                    RecipientRoute::Remote => {
                                        recipients.push(recipient.email.clone())
                                    }
                                    RecipientRoute::Local(local) => {
                                        recipients.extend(
                                            local
                                                .mailboxes
                                                .iter()
                                                .map(|mailbox| mailbox.email.clone()),
                                        );
                                        recipients.extend(local.forward_targets.iter().cloned());
                                    }
                                    RecipientRoute::UnroutableLocal => {}
                                }
                            }
                            context
                                .delivery_queue
                                .enqueue(
                                    mailbox_id.as_deref(),
                                    &current.sender,
                                    &message,
                                    &recipients,
                                )
                                .await
                                .map(|_| ())
                        };

                        match delivery_result {
                            Ok(()) => {
                                let message_bytes =
                                    i64::try_from(message.len()).unwrap_or(i64::MAX);
                                let metric_entries = if mode == SmtpMode::Inbound {
                                    vec![
                                        (metrics::INBOUND_MESSAGES, 1),
                                        (metrics::INBOUND_BYTES, message_bytes),
                                    ]
                                } else {
                                    vec![
                                        (metrics::SUBMITTED_MESSAGES, 1),
                                        (metrics::SUBMITTED_BYTES, message_bytes),
                                    ]
                                };
                                if let Err(error) =
                                    metrics::record_many(&context.pool, &metric_entries).await
                                {
                                    tracing::warn!(
                                        error = %error,
                                        "failed to record SMTP traffic metrics"
                                    );
                                }

                                tracing::info!(
                                    peer = %peer,
                                    sender = %current.sender,
                                    recipients = current.recipients.len(),
                                    bytes = message.len(),
                                    queued = mode == SmtpMode::Submission,
                                    "SMTP message accepted"
                                );
                                connection
                                    .reply(
                                        250,
                                        if mode == SmtpMode::Submission {
                                            "2.0.0 OK: queued"
                                        } else {
                                            "2.0.0 OK: message accepted"
                                        },
                                    )
                                    .await?;
                            }
                            Err(CoreError::QuotaExceeded) => {
                                tracing::warn!(
                                    peer = %peer,
                                    recipients = current.recipients.len(),
                                    "SMTP delivery rejected because a mailbox quota is full"
                                );
                                connection.reply(452, "4.2.2 Mailbox full").await?;
                            }
                            Err(error) => {
                                tracing::error!(
                                    peer = %peer,
                                    recipients = current.recipients.len(),
                                    error = %error,
                                    "SMTP delivery failed"
                                );
                                connection
                                    .reply(451, "4.3.0 Temporary delivery failure")
                                    .await?;
                            }
                        }
                    }
                    Ok(DataOutcome::TooLarge) => {
                        connection
                            .reply(552, "5.3.4 Message size exceeds fixed maximum")
                            .await?;
                    }
                    Err(DataReadError::Timeout) => {
                        let _ = connection
                            .reply(421, "4.4.2 Timeout while receiving message data")
                            .await;
                        break;
                    }
                    Err(DataReadError::LineTooLong) => {
                        let _ = connection
                            .reply(500, "5.5.2 Message data line too long")
                            .await;
                        break;
                    }
                    Err(DataReadError::Io(error)) => return Err(error),
                }
            }
            "RSET" => {
                transaction = None;
                connection.reply(250, "2.0.0 Reset state").await?;
            }
            "NOOP" => {
                connection.reply(250, "2.0.0 OK").await?;
            }
            "VRFY" => {
                connection
                    .reply(252, "2.5.0 Cannot VRFY user; try RCPT to")
                    .await?;
            }
            "HELP" => {
                connection
                    .reply(214, "2.0.0 Supported commands: EHLO HELO MAIL RCPT DATA RSET NOOP VRFY HELP QUIT")
                    .await?;
            }
            "STARTTLS" => {
                if connection.is_tls() {
                    connection.reply(503, "5.5.1 TLS is already active").await?;
                    continue;
                }
                if !greeted {
                    connection.reply(503, "5.5.1 Send EHLO first").await?;
                    continue;
                }
                if transaction.is_some() {
                    connection
                        .reply(
                            503,
                            "5.5.1 STARTTLS is not allowed during a mail transaction",
                        )
                        .await?;
                    continue;
                }
                let Some(acceptor) = context.tls.as_ref().cloned() else {
                    connection
                        .reply(502, "5.5.1 Command not implemented")
                        .await?;
                    continue;
                };

                connection.reply(220, "2.0.0 Ready to start TLS").await?;
                let stream = std::mem::replace(&mut connection.stream, ConnectionStream::Closed);
                match stream.upgrade(&acceptor).await {
                    Ok(stream) => {
                        connection.stream = stream;
                        connection.clear_buffered_input();
                        connection.authenticated = None;
                        greeted = false;
                        transaction = None;
                    }
                    Err(error) => {
                        tracing::debug!(peer = %peer, error = %error, "SMTP STARTTLS handshake failed");
                        break;
                    }
                }
            }
            "AUTH" => {
                if !greeted {
                    connection.reply(503, "5.5.1 Send EHLO first").await?;
                    continue;
                }
                if transaction.is_some() {
                    connection
                        .reply(503, "5.5.1 AUTH is not allowed during a mail transaction")
                        .await?;
                    continue;
                }
                match handle_auth(&mut connection, &context, mode, arguments).await? {
                    AuthOutcome::Done => {}
                    AuthOutcome::Close => break,
                }
            }
            "QUIT" => {
                connection.reply(221, "2.0.0 Bye").await?;
                break;
            }
            _ => {
                connection.reply(500, "5.5.1 Command unrecognized").await?;
            }
        }
    }

    Ok(())
}

async fn deliver_message(
    context: &SmtpContext,
    transaction: &Transaction,
    message: &[u8],
) -> Result<(), CoreError> {
    let mut inboxes = Vec::new();
    let mut seen_mailboxes = std::collections::HashSet::new();
    let mut forward_targets = Vec::new();

    for recipient in &transaction.recipients {
        match &recipient.route {
            RecipientRoute::Local(local) => {
                for mailbox in &local.mailboxes {
                    if !seen_mailboxes.insert(mailbox.id.clone()) {
                        continue;
                    }
                    let inbox = context
                        .store
                        .folder_by_name(&mailbox.id, "INBOX")
                        .await?
                        .ok_or_else(|| CoreError::NotFound("INBOX folder".to_string()))?;
                    inboxes.push((mailbox.id.clone(), inbox.id));
                }
                forward_targets.extend(local.forward_targets.iter().cloned());
            }
            RecipientRoute::Remote | RecipientRoute::UnroutableLocal => {
                return Err(CoreError::NotFound("local recipient".to_string()));
            }
        }
    }

    if !forward_targets.is_empty() {
        context
            .delivery_queue
            .enqueue(None, &transaction.sender, message, &forward_targets)
            .await?;
    }

    for (mailbox_id, inbox_id) in inboxes {
        context
            .store
            .append_message(&mailbox_id, &inbox_id, message, &[])
            .await?;
    }

    Ok(())
}
