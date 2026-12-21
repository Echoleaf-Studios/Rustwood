use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::Context;
use clap::{Parser, Subcommand};
use rustwood_core::{
    accounts, audit, config::Config, db, mailstore::MessageStore, queue::DeliveryQueue,
    rate_limit::AuthLimiter,
};
use rustwood_delivery::{DeliveryWorker, DeliveryWorkerConfig, DnsResolver, MailResolver};
use rustwood_imap::{ImapContext, ImapServer};
use rustwood_server::{
    AppState,
    acme::AcmeManager,
    backup::{create_backup, restore_backup},
    https::{PeerAddr, TlsListener},
    imap_import::{self, ImapImportOptions, ImapSecurity},
    router,
};
use rustwood_smtp::{SmtpContext, SmtpServer};
use rustwood_tls::{TlsAcceptor, acceptor, load_server_config};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "rustwood", version, about = "Rustwood mail server")]
struct Cli {
    /// Optional path to a TOML configuration file.
    #[arg(long, env = "RUSTWOOD_CONFIG", global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create a compressed archive of the data directory. Stop the server first.
    Backup {
        #[arg(long)]
        output: PathBuf,
    },
    /// Restore a compressed data-directory archive. Stop the server first.
    Restore {
        #[arg(long)]
        input: PathBuf,
        /// Replace an existing data directory.
        #[arg(long)]
        force: bool,
    },
    /// Import messages from another IMAP server into a Rustwood mailbox.
    ImportImap {
        #[arg(long)]
        host: String,
        #[arg(long, default_value_t = 993)]
        port: u16,
        #[arg(long)]
        user: String,
        #[arg(long, env = "RUSTWOOD_IMPORT_PASSWORD", hide_env_values = true)]
        password: String,
        #[arg(long, value_enum, default_value_t = ImapSecurity::Auto)]
        security: ImapSecurity,
        /// Skip TLS certificate validation on the source server.
        #[arg(long)]
        insecure: bool,
        /// Target Rustwood mailbox address.
        #[arg(long)]
        mailbox: String,
        /// Import only this source folder.
        #[arg(long)]
        folder: Option<String>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    init_tracing();

    let config_path = cli
        .config
        .or_else(|| std::env::var_os("MAILCORE_CONFIG").map(PathBuf::from))
        .or_else(|| {
            let default_path = PathBuf::from("rustwood.toml");
            default_path.exists().then_some(default_path)
        })
        .or_else(|| {
            let legacy_path = PathBuf::from("mailcore.toml");
            legacy_path.exists().then_some(legacy_path)
        });

    let config = Config::load(config_path.as_deref())?;

    if let Some(command) = cli.command {
        match command {
            Command::Backup { output } => {
                create_backup(&config.data_dir, &output)
                    .with_context(|| format!("failed to back up {}", config.data_dir.display()))?;
                println!("Backup written to {}", output.display());
                return Ok(());
            }
            Command::Restore { input, force } => {
                restore_backup(&config.data_dir, &input, force)
                    .with_context(|| format!("failed to restore {}", config.data_dir.display()))?;
                println!("Backup restored to {}", config.data_dir.display());
                return Ok(());
            }
            Command::ImportImap {
                host,
                port,
                user,
                password,
                security,
                insecure,
                mailbox,
                folder,
            } => {
                std::fs::create_dir_all(&config.data_dir).with_context(|| {
                    format!(
                        "failed to create data directory {}",
                        config.data_dir.display()
                    )
                })?;
                let pool = db::connect(&config).await.with_context(|| {
                    format!("failed to open database {}", config.database_target())
                })?;
                let store = MessageStore::new(pool.clone(), config.data_dir.clone());
                let target = imap_import::target_mailbox(&pool, &mailbox).await?;
                let report = imap_import::import_from_imap(
                    &store,
                    &target,
                    ImapImportOptions {
                        host,
                        port,
                        username: user,
                        password,
                        security,
                        insecure,
                        folder,
                    },
                )
                .await?;
                println!(
                    "Imported {} messages from {} folders into {} ({} messages fetched)",
                    report.imported, report.folders, target.email, report.fetched
                );
                return Ok(());
            }
        }
    }

    std::fs::create_dir_all(&config.data_dir).with_context(|| {
        format!(
            "failed to create data directory {}",
            config.data_dir.display()
        )
    })?;

    if config.acme.enabled {
        let acme = AcmeManager::new(&config);
        match acme.ensure_certificate().await {
            Ok(true) => {}
            Ok(false) => tracing::info!(
                domain = %config.hostname,
                "ACME certificate is current"
            ),
            Err(error) => {
                if acme.has_usable_certificate() {
                    tracing::warn!(
                        error = %error,
                        "ACME certificate update failed; continuing with the existing certificate"
                    );
                } else {
                    return Err(error).context("failed to obtain an ACME TLS certificate");
                }
            }
        }

        let background = acme.clone();
        tokio::spawn(async move {
            background.run().await;
        });
    } else {
        tracing::debug!("ACME certificate management is disabled");
    }

    let tls_acceptor = if config.tls.is_enabled() {
        let cert_path = config
            .tls
            .cert_path
            .as_ref()
            .expect("validated TLS certificate path");
        let key_path = config
            .tls
            .key_path
            .as_ref()
            .expect("validated TLS key path");
        let server_config = load_server_config(cert_path, key_path)
            .with_context(|| format!("failed to load TLS certificate {}", cert_path.display()))?;
        tracing::info!(
            certificate = %cert_path.display(),
            "TLS configured"
        );
        Some(acceptor(server_config))
    } else {
        tracing::warn!(
            "TLS is not configured; SMTP and IMAP listeners are plaintext and HTTPS admin is disabled"
        );
        None
    };

    if let Some(acceptor) = tls_acceptor.clone()
        && config.tls.reload_interval_seconds > 0
    {
        let cert_path = config
            .tls
            .cert_path
            .clone()
            .expect("validated TLS certificate path");
        let key_path = config.tls.key_path.clone().expect("validated TLS key path");
        tokio::spawn(watch_certificates(
            acceptor,
            cert_path,
            key_path,
            Duration::from_secs(config.tls.reload_interval_seconds),
        ));
    }

    let pool = db::connect(&config)
        .await
        .with_context(|| format!("failed to open database {}", config.database_target()))?;

    let setup_required = accounts::setup_required(&pool).await?;

    let message_store = MessageStore::new(pool.clone(), config.data_dir.clone());
    let delivery_queue = DeliveryQueue::new(pool.clone(), config.data_dir.clone());
    let recovery = message_store
        .recover()
        .await
        .with_context(|| "failed to reconcile message storage")?;
    let initialized_folders = message_store.initialize_missing_folders().await?;
    let queue_recovery = delivery_queue
        .recover()
        .await
        .with_context(|| "failed to reconcile delivery queue storage")?;
    tracing::info!(
        orphan_files_removed = recovery.orphan_files_removed,
        temporary_files_removed = recovery.temporary_files_removed,
        missing_blobs = recovery.missing_blobs.len(),
        initialized_folders,
        queue_orphan_files_removed = queue_recovery.orphan_files_removed,
        "message storage reconciled"
    );

    let auth_limiter = AuthLimiter::default();
    let smtp_context = SmtpContext {
        hostname: config.hostname.clone(),
        pool: pool.clone(),
        store: message_store.clone(),
        delivery_queue: delivery_queue.clone(),
        max_message_bytes: config.smtp.max_message_bytes,
        command_timeout: Duration::from_secs(config.smtp.command_timeout_seconds),
        max_connections: config.smtp.max_connections,
        tls: tls_acceptor.clone(),
        auth_limiter: auth_limiter.clone(),
    };
    let smtp_server = SmtpServer::bind(config.smtp.bind, smtp_context.clone())
        .await
        .with_context(|| format!("failed to bind SMTP listener on {}", config.smtp.bind))?;
    let smtp_address = smtp_server.local_addr()?;
    tracing::info!(
        address = %smtp_address,
        max_message_bytes = config.smtp.max_message_bytes,
        "SMTP inbound listening"
    );

    tokio::spawn(async move {
        if let Err(error) = smtp_server.serve().await {
            tracing::error!(error = %error, "SMTP inbound server stopped");
        }
    });

    if let Some(bind) = config.smtp.submission_bind {
        let submission_server = SmtpServer::bind_submission(bind, smtp_context.clone())
            .await
            .with_context(|| format!("failed to bind SMTP submission listener on {bind}"))?;
        tracing::info!(
            address = %submission_server.local_addr()?,
            "SMTP submission listening"
        );
        tokio::spawn(async move {
            if let Err(error) = submission_server.serve().await {
                tracing::error!(error = %error, "SMTP submission server stopped");
            }
        });
    }

    if let Some(bind) = config.smtp.smtps_bind {
        if tls_acceptor.is_some() {
            let smtps_server = SmtpServer::bind_submission_tls(bind, smtp_context)
                .await
                .with_context(|| format!("failed to bind SMTPS listener on {bind}"))?;
            tracing::info!(address = %smtps_server.local_addr()?, "SMTPS listening");
            tokio::spawn(async move {
                if let Err(error) = smtps_server.serve().await {
                    tracing::error!(error = %error, "SMTPS server stopped");
                }
            });
        } else {
            tracing::warn!(
                address = %bind,
                "SMTPS listener is configured but TLS is not; listener is disabled"
            );
        }
    }

    let imap_context = ImapContext {
        hostname: config.hostname.clone(),
        pool: pool.clone(),
        store: message_store.clone(),
        max_message_bytes: config.imap.max_message_bytes,
        max_connections: config.imap.max_connections,
        idle_poll_interval: Duration::from_secs(config.imap.idle_poll_interval_seconds),
        tls: tls_acceptor.clone(),
        auth_limiter: auth_limiter.clone(),
    };
    let imap_server = ImapServer::bind(config.imap.bind, imap_context.clone())
        .await
        .with_context(|| format!("failed to bind IMAP listener on {}", config.imap.bind))?;
    let imap_address = imap_server.local_addr()?;
    tracing::info!(
        address = %imap_address,
        max_message_bytes = config.imap.max_message_bytes,
        "IMAP listening"
    );

    tokio::spawn(async move {
        if let Err(error) = imap_server.serve().await {
            tracing::error!(error = %error, "IMAP server stopped");
        }
    });

    if let Some(bind) = config.imap.imaps_bind {
        if tls_acceptor.is_some() {
            let imaps_server = ImapServer::bind_tls(bind, imap_context)
                .await
                .with_context(|| format!("failed to bind IMAPS listener on {bind}"))?;
            tracing::info!(address = %imaps_server.local_addr()?, "IMAPS listening");
            tokio::spawn(async move {
                if let Err(error) = imaps_server.serve().await {
                    tracing::error!(error = %error, "IMAPS server stopped");
                }
            });
        } else {
            tracing::warn!(
                address = %bind,
                "IMAPS listener is configured but TLS is not; listener is disabled"
            );
        }
    }

    if config.queue.enabled {
        let resolver = DnsResolver::new()
            .map_err(anyhow::Error::msg)
            .context("failed to initialize the DNS resolver for outbound delivery")?;
        let worker = DeliveryWorker::new(
            delivery_queue,
            pool.clone(),
            message_store.clone(),
            config.hostname.clone(),
            Arc::new(resolver) as Arc<dyn MailResolver>,
            DeliveryWorkerConfig {
                poll_interval: Duration::from_secs(config.queue.poll_interval_seconds),
                lease: Duration::from_secs(config.queue.lease_seconds),
                max_attempts: config.queue.max_attempts,
                smtp_port: 25,
                retry_base: Duration::from_secs(60),
            },
        );
        tracing::info!("outbound delivery worker started");
        tokio::spawn(worker.run());
    } else {
        tracing::warn!("outbound delivery worker is disabled; queued mail will not be delivered");
    }

    if config.retention.enabled {
        let retention = config.retention.clone();
        let store = message_store;
        let pool = pool.clone();
        tracing::info!(
            trash_days = retention.trash_days,
            spam_days = retention.spam_days,
            poll_interval_seconds = retention.poll_interval_seconds,
            "mailbox retention worker started"
        );
        tokio::spawn(async move {
            let mut interval =
                tokio::time::interval(Duration::from_secs(retention.poll_interval_seconds));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                interval.tick().await;
                match store
                    .purge_expired_messages_with_folder_policy(
                        retention.trash_days,
                        retention.spam_days,
                    )
                    .await
                {
                    Ok(purged) => {
                        for purge in purged {
                            if purge.removed == 0 {
                                continue;
                            }
                            tracing::info!(
                                folder = %purge.folder_name,
                                special_use = purge.special_use.as_deref().unwrap_or("none"),
                                removed = purge.removed,
                                retention_days = purge.retention_days,
                                "retention removed messages"
                            );
                            let details = format!(
                                "{} messages removed from {} by configured retention policy ({} days)",
                                purge.removed, purge.folder_name, purge.retention_days
                            );
                            audit::record(
                                &pool,
                                audit::AuditEventInput {
                                    actor_type: "system",
                                    actor_id: None,
                                    actor_label: Some("retention worker"),
                                    action: "retention.purged",
                                    target_type: Some("folder"),
                                    target_id: Some(&purge.folder_id),
                                    target_label: Some(&purge.folder_name),
                                    client_ip: None,
                                    details: Some(&details),
                                },
                            )
                            .await;
                        }
                    }
                    Err(error) => {
                        tracing::warn!(error = %error, "retention cleanup failed");
                    }
                }
            }
        });
    } else {
        tracing::warn!("mailbox retention worker is disabled");
    }

    let app = router(AppState {
        pool: pool.clone(),
        config: config.clone(),
        auth_limiter,
    });

    let listener = TcpListener::bind(config.http.bind)
        .await
        .with_context(|| format!("failed to bind HTTP listener on {}", config.http.bind))?;
    let address = listener.local_addr()?;

    tracing::info!(
        address = %address,
        database = %config.database_target(),
        "Rustwood server listening"
    );
    if config.http.admin_dir.join("index.html").is_file() {
        tracing::info!(
            admin_dir = %config.http.admin_dir.display(),
            "admin interface available at /"
        );
    } else {
        tracing::warn!(
            admin_dir = %config.http.admin_dir.display(),
            "admin interface assets are missing; run npm install and npm run build in admin/"
        );
    }
    if setup_required {
        tracing::info!("initial setup is required; POST the first administrator to /api/v1/setup");
    }

    if let Some(bind) = config.http.https_bind {
        if let Some(tls_acceptor) = tls_acceptor.clone() {
            let tls_listener = TcpListener::bind(bind)
                .await
                .with_context(|| format!("failed to bind HTTPS listener on {bind}"))?;
            let https_address = tls_listener.local_addr()?;
            tracing::info!(
                address = %https_address,
                "HTTPS admin/API listening"
            );
            let https_listener = TlsListener::new(tls_listener, tls_acceptor);
            let https_app = app.clone();
            tokio::spawn(async move {
                if let Err(error) = axum::serve(
                    https_listener,
                    https_app.into_make_service_with_connect_info::<PeerAddr>(),
                )
                .await
                {
                    tracing::error!(error = %error, "HTTPS admin/API server stopped");
                }
            });
        } else {
            tracing::warn!(
                address = %bind,
                "HTTPS listener is configured but TLS is not; listener is disabled"
            );
        }
    }

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<PeerAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .context("HTTP server failed")?;

    Ok(())
}

async fn watch_certificates(
    acceptor: TlsAcceptor,
    cert_path: PathBuf,
    key_path: PathBuf,
    interval: Duration,
) {
    let mut last = certificate_fingerprint(&cert_path, &key_path).await;
    loop {
        tokio::time::sleep(interval).await;
        let current = certificate_fingerprint(&cert_path, &key_path).await;
        if current == last {
            continue;
        }
        match load_server_config(&cert_path, &key_path) {
            Ok(config) => {
                acceptor.reload(config);
                last = current;
                tracing::info!(
                    certificate = %cert_path.display(),
                    "TLS certificate reloaded"
                );
            }
            Err(error) => {
                tracing::warn!(
                    certificate = %cert_path.display(),
                    error = %error,
                    "could not reload TLS certificate; keeping the previous certificate"
                );
            }
        }
    }
}

async fn certificate_fingerprint(
    cert_path: &Path,
    key_path: &Path,
) -> Option<(
    u64,
    Option<std::time::SystemTime>,
    u64,
    Option<std::time::SystemTime>,
)> {
    let cert = tokio::fs::metadata(cert_path).await.ok()?;
    let key = tokio::fs::metadata(key_path).await.ok()?;
    Some((
        cert.len(),
        cert.modified().ok(),
        key.len(),
        key.modified().ok(),
    ))
}

fn init_tracing() {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %error, "failed to listen for Ctrl+C");
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::error!(error = %error, "failed to listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("shutdown signal received");
}
