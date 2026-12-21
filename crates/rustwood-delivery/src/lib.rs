use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, SecondsFormat, Utc};
use hickory_resolver::{TokioResolver, proto::rr::RData};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Tokio1Executor,
    address::{Address, Envelope},
    transport::smtp::{
        client::{Tls, TlsParameters},
        extension::ClientId,
    },
};
use rustwood_core::{
    accounts, bounce, dkim,
    error::CoreError,
    mailstore::MessageStore,
    metrics,
    queue::{ClaimedDelivery, DeliveryQueue},
};
use sqlx::AnyPool;

#[derive(Debug, Clone)]
pub enum ResolverError {
    Temporary(String),
    Permanent(String),
}

#[async_trait]
pub trait MailResolver: Send + Sync {
    async fn resolve_mx(&self, domain: &str) -> Result<Vec<String>, ResolverError>;
}

pub struct DnsResolver {
    resolver: TokioResolver,
}

impl DnsResolver {
    pub fn new() -> Result<Self, String> {
        let resolver = TokioResolver::builder_tokio()
            .map_err(|error| format!("cannot load system DNS configuration: {error}"))?
            .build()
            .map_err(|error| format!("cannot build DNS resolver: {error}"))?;
        Ok(Self { resolver })
    }
}

#[async_trait]
impl MailResolver for DnsResolver {
    async fn resolve_mx(&self, domain: &str) -> Result<Vec<String>, ResolverError> {
        let lookup = self
            .resolver
            .mx_lookup(domain.to_string())
            .await
            .map_err(|error| {
                ResolverError::Temporary(format!("MX lookup for {domain} failed: {error}"))
            })?;

        let mut records = Vec::new();
        for record in lookup.answers() {
            if let RData::MX(mx) = &record.data {
                if mx.exchange.is_root() {
                    return Err(ResolverError::Permanent(format!(
                        "{domain} publishes a null MX record"
                    )));
                }
                records.push((
                    mx.preference,
                    mx.exchange.to_ascii().trim_end_matches('.').to_string(),
                ));
            }
        }

        records.sort_by_key(|(preference, _)| *preference);
        let mut hosts = Vec::new();
        for (_, host) in records {
            if !hosts.contains(&host) {
                hosts.push(host);
            }
        }

        if hosts.is_empty() {
            hosts.push(domain.to_string());
        }
        Ok(hosts)
    }
}

#[derive(Debug, Clone)]
pub struct DeliveryWorkerConfig {
    pub poll_interval: Duration,
    pub lease: Duration,
    pub max_attempts: i64,
    pub smtp_port: u16,
    pub retry_base: Duration,
}

impl Default for DeliveryWorkerConfig {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(5),
            lease: Duration::from_secs(600),
            max_attempts: 5,
            smtp_port: 25,
            retry_base: Duration::from_secs(60),
        }
    }
}

#[derive(Clone)]
pub struct DeliveryWorker {
    queue: DeliveryQueue,
    pool: AnyPool,
    store: MessageStore,
    hostname: String,
    resolver: Arc<dyn MailResolver>,
    config: DeliveryWorkerConfig,
}

#[derive(Debug)]
enum DeliveryFailure {
    Temporary(String),
    Permanent(String),
}

impl DeliveryWorker {
    pub fn new(
        queue: DeliveryQueue,
        pool: AnyPool,
        store: MessageStore,
        hostname: String,
        resolver: Arc<dyn MailResolver>,
        config: DeliveryWorkerConfig,
    ) -> Self {
        Self {
            queue,
            pool,
            store,
            hostname,
            resolver,
            config,
        }
    }

    pub async fn run(self) {
        loop {
            match self.deliver_next().await {
                Ok(true) => {}
                Ok(false) => tokio::time::sleep(self.config.poll_interval).await,
                Err(error) => {
                    tracing::error!(error = %error, "delivery worker iteration failed");
                    tokio::time::sleep(self.config.poll_interval).await;
                }
            }
        }
    }

    pub async fn deliver_next(&self) -> Result<bool, CoreError> {
        let Some(job) = self.queue.claim_next(self.config.lease).await? else {
            return Ok(false);
        };

        let blob_path = self.queue.root().join(&job.blob_path);
        let raw_message = match tokio::fs::read(&blob_path).await {
            Ok(message) => message,
            Err(error) => {
                let failure = if error.kind() == std::io::ErrorKind::NotFound {
                    DeliveryFailure::Permanent(format!("queued message file is missing: {error}"))
                } else {
                    DeliveryFailure::Temporary(format!("cannot read queued message: {error}"))
                };
                self.record_failure(&job, failure, None).await?;
                return Ok(true);
            }
        };

        let outcome = self.deliver_job(&job, &raw_message).await;
        match outcome {
            Ok(()) => {
                self.queue.mark_delivered(&job.recipient_id).await?;
                self.record_metric(metrics::DELIVERED_MESSAGES, 1).await;
                tracing::info!(
                    recipient = %job.recipient,
                    attempts = job.attempts,
                    "queued message delivered"
                );
            }
            Err(failure) => {
                self.record_failure(&job, failure, Some(&raw_message))
                    .await?;
            }
        }

        Ok(true)
    }

    async fn deliver_job(
        &self,
        job: &ClaimedDelivery,
        raw_message: &[u8],
    ) -> Result<(), DeliveryFailure> {
        if let Some(mailbox) = accounts::find_active_mailbox_by_email(&self.pool, &job.recipient)
            .await
            .map_err(|error| DeliveryFailure::Temporary(error.to_string()))?
        {
            return self.deliver_local(&mailbox.id, raw_message).await;
        }

        let domain = job
            .recipient
            .rsplit_once('@')
            .map(|(_, domain)| domain)
            .ok_or_else(|| {
                DeliveryFailure::Permanent("queued recipient has no domain".to_string())
            })?;

        if accounts::domain_exists(&self.pool, domain)
            .await
            .map_err(|error| DeliveryFailure::Temporary(error.to_string()))?
        {
            return Err(DeliveryFailure::Permanent(format!(
                "no such local mailbox: {}",
                job.recipient
            )));
        }

        self.deliver_remote(job, raw_message).await
    }

    async fn deliver_local(
        &self,
        mailbox_id: &str,
        raw_message: &[u8],
    ) -> Result<(), DeliveryFailure> {
        let inbox = self
            .store
            .folder_by_name(mailbox_id, "INBOX")
            .await
            .map_err(|error| DeliveryFailure::Temporary(error.to_string()))?
            .ok_or_else(|| DeliveryFailure::Temporary("recipient INBOX is missing".to_string()))?;
        self.store
            .append_message(mailbox_id, &inbox.id, raw_message, &[])
            .await
            .map_err(|error| DeliveryFailure::Temporary(error.to_string()))?;
        Ok(())
    }

    async fn deliver_remote(
        &self,
        job: &ClaimedDelivery,
        raw_message: &[u8],
    ) -> Result<(), DeliveryFailure> {
        let domain = job
            .recipient
            .rsplit_once('@')
            .map(|(_, domain)| domain)
            .ok_or_else(|| {
                DeliveryFailure::Permanent("queued recipient has no domain".to_string())
            })?;

        let signed_message = self.sign_remote_message(job, raw_message).await;
        let hosts = self
            .resolver
            .resolve_mx(domain)
            .await
            .map_err(|error| match error {
                ResolverError::Temporary(message) => DeliveryFailure::Temporary(message),
                ResolverError::Permanent(message) => DeliveryFailure::Permanent(message),
            })?;

        let mut last_temporary_error = None;
        for host in hosts {
            match self.deliver_to_host(&host, job, &signed_message).await {
                Ok(()) => return Ok(()),
                Err(DeliveryFailure::Permanent(message)) => {
                    return Err(DeliveryFailure::Permanent(message));
                }
                Err(DeliveryFailure::Temporary(message)) => {
                    last_temporary_error = Some(message);
                }
            }
        }

        Err(DeliveryFailure::Temporary(
            last_temporary_error.unwrap_or_else(|| "no MX host accepted the message".to_string()),
        ))
    }

    async fn sign_remote_message(&self, job: &ClaimedDelivery, raw_message: &[u8]) -> Vec<u8> {
        let Some(domain) = job.sender.rsplit_once('@').map(|(_, domain)| domain) else {
            return raw_message.to_vec();
        };

        let key = match dkim::get_dkim_key(&self.pool, domain).await {
            Ok(Some(key)) => key,
            Ok(None) => return raw_message.to_vec(),
            Err(error) => {
                tracing::warn!(
                    domain = %domain,
                    error = %error,
                    "DKIM key lookup failed; sending message unsigned"
                );
                return raw_message.to_vec();
            }
        };

        let unsigned = raw_message.to_vec();
        let signing_input = raw_message.to_vec();
        let selector = key.selector.clone();
        match tokio::task::spawn_blocking(move || dkim::sign_message(&key, &signing_input)).await {
            Ok(Ok(signed)) => {
                tracing::debug!(domain = %domain, selector = %selector, "message signed with DKIM");
                signed
            }
            Ok(Err(error)) => {
                tracing::warn!(
                    domain = %domain,
                    selector = %selector,
                    error = %error,
                    "DKIM signing failed; sending message unsigned"
                );
                unsigned
            }
            Err(error) => {
                tracing::warn!(
                    domain = %domain,
                    selector = %selector,
                    error = %error,
                    "DKIM signing task failed; sending message unsigned"
                );
                unsigned
            }
        }
    }

    async fn deliver_to_host(
        &self,
        host: &str,
        job: &ClaimedDelivery,
        raw_message: &[u8],
    ) -> Result<(), DeliveryFailure> {
        let from = if job.sender.is_empty() {
            None
        } else {
            Some(job.sender.parse::<Address>().map_err(|error| {
                DeliveryFailure::Permanent(format!("invalid queued sender address: {error}"))
            })?)
        };
        let to = job.recipient.parse::<Address>().map_err(|error| {
            DeliveryFailure::Permanent(format!("invalid queued recipient address: {error}"))
        })?;
        let envelope = Envelope::new(from, vec![to])
            .map_err(|error| DeliveryFailure::Permanent(error.to_string()))?;

        let tls_parameters = TlsParameters::new(host.to_string()).map_err(|error| {
            DeliveryFailure::Temporary(format!("invalid MX host name {host}: {error}"))
        })?;
        let transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
            .port(self.config.smtp_port)
            .hello_name(ClientId::Domain(self.hostname.clone()))
            .tls(Tls::Opportunistic(tls_parameters))
            .timeout(Some(Duration::from_secs(30)))
            .build();

        match transport.send_raw(&envelope, raw_message).await {
            Ok(_) => Ok(()),
            Err(error) if error.is_permanent() => {
                Err(DeliveryFailure::Permanent(format!("{host}: {error}")))
            }
            Err(error) => Err(DeliveryFailure::Temporary(format!("{host}: {error}"))),
        }
    }

    async fn record_failure(
        &self,
        job: &ClaimedDelivery,
        failure: DeliveryFailure,
        raw_message: Option<&[u8]>,
    ) -> Result<(), CoreError> {
        match failure {
            DeliveryFailure::Permanent(message) => {
                self.queue.mark_failed(&job.recipient_id, &message).await?;
                self.record_metric(metrics::FAILED_DELIVERIES, 1).await;
                tracing::warn!(
                    recipient = %job.recipient,
                    attempts = job.attempts,
                    error = %message,
                    "queued message permanently failed"
                );
                self.enqueue_bounce(job, &message, raw_message).await;
            }
            DeliveryFailure::Temporary(message) => {
                if job.attempts >= self.config.max_attempts {
                    self.queue.mark_failed(&job.recipient_id, &message).await?;
                    self.record_metric(metrics::FAILED_DELIVERIES, 1).await;
                    tracing::warn!(
                        recipient = %job.recipient,
                        attempts = job.attempts,
                        error = %message,
                        "queued message exhausted retries"
                    );
                    self.enqueue_bounce(job, &message, raw_message).await;
                } else {
                    let delay = self.retry_delay(job.attempts);
                    let next_attempt = ChronoDuration::from_std(delay).map_err(|_| {
                        CoreError::Validation("delivery retry delay is too large".to_string())
                    })?;
                    let next_attempt_at =
                        (Utc::now() + next_attempt).to_rfc3339_opts(SecondsFormat::Millis, true);
                    self.queue
                        .mark_retry(&job.recipient_id, &next_attempt_at, &message)
                        .await?;
                    self.record_metric(metrics::DEFERRED_DELIVERIES, 1).await;
                    tracing::info!(
                        recipient = %job.recipient,
                        attempts = job.attempts,
                        next_attempt_at = %next_attempt_at,
                        error = %message,
                        "queued message scheduled for retry"
                    );
                }
            }
        }
        Ok(())
    }

    async fn enqueue_bounce(&self, job: &ClaimedDelivery, error: &str, raw_message: Option<&[u8]>) {
        let Some(raw_message) = raw_message else {
            return;
        };
        if job.sender.is_empty() {
            return;
        }

        let dsn = bounce::build_failure_dsn(
            &self.hostname,
            &job.sender,
            &job.recipient,
            error,
            raw_message,
        );
        match self
            .queue
            .enqueue(None, "", &dsn, std::slice::from_ref(&job.sender))
            .await
        {
            Ok(_) => {
                self.record_metric(metrics::BOUNCES_ENQUEUED, 1).await;
                tracing::info!(
                    recipient = %job.recipient,
                    sender = %job.sender,
                    "delivery failure bounce enqueued"
                );
            }
            Err(error) => {
                tracing::error!(
                    recipient = %job.recipient,
                    sender = %job.sender,
                    error = %error,
                    "failed to enqueue delivery failure bounce"
                );
            }
        }
    }

    async fn record_metric(&self, name: &str, amount: i64) {
        if let Err(error) = metrics::record(&self.pool, name, amount).await {
            tracing::warn!(
                metric = name,
                error = %error,
                "failed to record delivery metric"
            );
        }
    }

    fn retry_delay(&self, attempts: i64) -> Duration {
        let exponent = (attempts - 1).clamp(0, 8) as u32;
        let multiplier = 1u32.checked_shl(exponent).unwrap_or(u32::MAX);
        self.config.retry_base.saturating_mul(multiplier)
    }
}
