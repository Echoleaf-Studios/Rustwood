use std::collections::HashMap;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{SecondsFormat, Utc};
use clap::ValueEnum;
use imap::types::Flag;
use rustwood_core::{error::CoreError, mailstore::MessageStore, models::Mailbox};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ImapSecurity {
    Auto,
    Tls,
    #[value(name = "starttls")]
    StartTls,
    Plaintext,
}

#[derive(Debug, Clone)]
pub struct ImapImportOptions {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub security: ImapSecurity,
    pub insecure: bool,
    pub folder: Option<String>,
}

#[derive(Debug, Default)]
pub struct ImportReport {
    pub folders: usize,
    pub fetched: usize,
    pub imported: usize,
}

struct ImportedMessage {
    folder: String,
    raw: Vec<u8>,
    flags: Vec<String>,
    internal_date: Option<String>,
}

pub async fn import_from_imap(
    store: &MessageStore,
    target: &Mailbox,
    options: ImapImportOptions,
) -> Result<ImportReport> {
    let (sender, mut receiver) = mpsc::channel::<ImportedMessage>(64);
    let fetch_handle = tokio::task::spawn_blocking(move || fetch_messages(options, sender));

    let mut folder_ids: HashMap<String, String> = HashMap::new();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut imported = 0usize;

    while let Some(message) = receiver.recv().await {
        let folder_id = if let Some(id) = folder_ids.get(&message.folder) {
            id.clone()
        } else {
            let folder = match store.folder_by_name(&target.id, &message.folder).await? {
                Some(folder) => folder,
                None => {
                    store
                        .create_folder(&target.id, &message.folder, None, None)
                        .await?
                }
            };
            folder_ids.insert(message.folder.clone(), folder.id.clone());
            folder.id
        };

        store
            .append_message_at(
                &target.id,
                &folder_id,
                &message.raw,
                &message.flags,
                message.internal_date.as_deref().unwrap_or(&now),
            )
            .await
            .with_context(|| {
                format!(
                    "failed to import a message into folder {} for {}",
                    message.folder, target.email
                )
            })?;
        imported += 1;
    }

    let fetched = fetch_handle.await.context("IMAP import task failed")??;
    Ok(ImportReport {
        folders: fetched.folders,
        fetched: fetched.fetched,
        imported,
    })
}

fn fetch_messages(
    options: ImapImportOptions,
    sender: mpsc::Sender<ImportedMessage>,
) -> Result<ImportReport> {
    let mode = match options.security {
        ImapSecurity::Auto => imap::ConnectionMode::AutoTls,
        ImapSecurity::Tls => imap::ConnectionMode::Tls,
        ImapSecurity::StartTls => imap::ConnectionMode::StartTls,
        ImapSecurity::Plaintext => imap::ConnectionMode::Plaintext,
    };

    let client = imap::ClientBuilder::new(&options.host, options.port)
        .mode(mode)
        .tls_kind(imap::TlsKind::Rust)
        .danger_skip_tls_verify(options.insecure)
        .connect()
        .with_context(|| format!("failed to connect to {}:{}", options.host, options.port))?;
    let mut session = client
        .login(&options.username, &options.password)
        .map_err(|(error, _)| anyhow!("IMAP login failed: {error}"))?;

    let folders = if let Some(folder) = options.folder {
        vec![folder]
    } else {
        let names = session
            .list(None, Some("*"))
            .context("failed to list source IMAP folders")?;
        names
            .iter()
            .map(|name| name.name().to_string())
            .filter(|name| !name.is_empty())
            .collect()
    };

    let mut report = ImportReport::default();
    for folder in folders {
        if session.select(&folder).is_err() {
            continue;
        }

        let mut uids = session
            .uid_search("ALL")
            .with_context(|| format!("failed to search source folder {folder}"))?
            .into_iter()
            .collect::<Vec<_>>();
        uids.sort_unstable();

        let mut imported_folder = false;
        for chunk in uids.chunks(100) {
            let uid_set = chunk
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let messages = session
                .uid_fetch(&uid_set, "(BODY.PEEK[] FLAGS INTERNALDATE)")
                .with_context(|| format!("failed to fetch messages from source folder {folder}"))?;
            for message in messages.iter() {
                let Some(body) = message.body() else {
                    continue;
                };
                let flags = message
                    .flags()
                    .iter()
                    .filter_map(flag_to_rustwood)
                    .collect();
                let internal_date = message
                    .internal_date()
                    .map(|date| date.to_rfc3339_opts(SecondsFormat::Millis, true));
                if sender
                    .blocking_send(ImportedMessage {
                        folder: folder.clone(),
                        raw: body.to_vec(),
                        flags,
                        internal_date,
                    })
                    .is_err()
                {
                    bail!("import writer stopped unexpectedly");
                }
                report.fetched += 1;
                imported_folder = true;
            }
        }

        if imported_folder {
            report.folders += 1;
        }
    }

    session
        .logout()
        .context("failed to log out of the source IMAP server")?;
    Ok(report)
}

fn flag_to_rustwood(flag: &Flag<'_>) -> Option<String> {
    match flag {
        Flag::Recent | Flag::MayCreate => None,
        other => Some(other.to_string()),
    }
}

pub async fn target_mailbox(pool: &sqlx::AnyPool, email: &str) -> Result<Mailbox, CoreError> {
    rustwood_core::accounts::find_active_mailbox_by_email(pool, email)
        .await?
        .ok_or_else(|| CoreError::NotFound(format!("mailbox {email}")))
}
