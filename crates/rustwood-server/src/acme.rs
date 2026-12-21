use std::{
    fs::{self, File},
    io::{self, BufReader},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use chrono::{SecondsFormat, Utc};
use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, NewAccount,
    NewOrder, Order, OrderStatus, RetryPolicy,
};
use reqwest::Client;
use rustwood_core::config::{AcmeConfig, Config};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};
use x509_parser::parse_x509_certificate;

const CLOUDFLARE_API_BASE: &str = "https://api.cloudflare.com/client/v4";
const ACCOUNT_FILE: &str = "account.json";
const CERTIFICATE_MARKER: &str = "certificate.json";

#[derive(Clone)]
pub struct AcmeManager {
    config: Config,
}

#[derive(Debug, Serialize, Deserialize)]
struct ManagedCertificate {
    domain: String,
    cert_path: String,
    key_path: String,
    issued_at: String,
}

#[derive(Debug)]
struct DnsRecord {
    id: String,
}

impl AcmeManager {
    pub fn new(config: &Config) -> Self {
        Self {
            config: config.clone(),
        }
    }

    /// Obtain a certificate when ACME is enabled and the current certificate
    /// is missing, not ACME-managed, or close to expiry.
    pub async fn ensure_certificate(&self) -> Result<bool> {
        if !self.config.acme.enabled {
            bail!("ACME is not enabled");
        }
        if !self.needs_issuance() {
            return Ok(false);
        }

        let account = self.load_or_create_account().await?;
        let (certificate, private_key) = self.issue_certificate(&account).await?;
        self.write_certificate(&certificate, &private_key)?;
        self.write_marker()?;
        info!(
            domain = %self.domain(),
            renew_before_days = self.config.acme.renew_before_days,
            "ACME certificate issued or renewed"
        );
        Ok(true)
    }

    pub fn has_usable_certificate(&self) -> bool {
        let Some((cert_path, key_path)) = self.tls_paths() else {
            return false;
        };
        if !key_path.exists() {
            return false;
        }
        certificate_days_remaining(cert_path).is_some_and(|days| days > 0)
    }

    pub async fn run(self) {
        let interval = Duration::from_secs(self.config.acme.check_interval_seconds);
        loop {
            tokio::time::sleep(interval).await;
            match self.ensure_certificate().await {
                Ok(true) => {}
                Ok(false) => {}
                Err(error) => {
                    warn!(error = %error, "ACME certificate renewal check failed");
                }
            }
        }
    }

    fn domain(&self) -> String {
        self.config
            .hostname
            .trim_end_matches('.')
            .to_ascii_lowercase()
    }

    fn state_dir(&self) -> PathBuf {
        self.config.data_dir.join("acme")
    }

    fn tls_paths(&self) -> Option<(&Path, &Path)> {
        Some((
            self.config.tls.cert_path.as_deref()?,
            self.config.tls.key_path.as_deref()?,
        ))
    }

    fn needs_issuance(&self) -> bool {
        let Some((cert_path, key_path)) = self.tls_paths() else {
            return true;
        };
        if !cert_path.exists() || !key_path.exists() {
            return true;
        }

        let marker_path = self.state_dir().join(CERTIFICATE_MARKER);
        let marker = fs::read_to_string(marker_path)
            .ok()
            .and_then(|contents| serde_json::from_str::<ManagedCertificate>(&contents).ok());
        let Some(marker) = marker else {
            return true;
        };

        if marker.domain != self.domain()
            || marker.cert_path != cert_path.display().to_string()
            || marker.key_path != key_path.display().to_string()
        {
            return true;
        }

        let Some(days) = certificate_days_remaining(cert_path) else {
            return true;
        };
        days <= i64::try_from(self.config.acme.renew_before_days).unwrap_or(i64::MAX)
    }

    async fn load_or_create_account(&self) -> Result<Account> {
        let directory = self.state_dir();
        create_private_directory(&directory)
            .with_context(|| format!("create ACME state directory {}", directory.display()))?;
        let account_path = directory.join(ACCOUNT_FILE);

        if account_path.exists() {
            let contents = fs::read_to_string(&account_path).with_context(|| {
                format!("read ACME account credentials {}", account_path.display())
            })?;
            let credentials: AccountCredentials =
                serde_json::from_str(&contents).with_context(|| {
                    format!("parse ACME account credentials {}", account_path.display())
                })?;
            return Account::builder()
                .context("create ACME HTTP client")?
                .from_credentials(credentials)
                .await
                .context("load ACME account");
        }

        let contact = self
            .config
            .acme
            .email
            .as_ref()
            .map(|email| format!("mailto:{email}"));
        let contacts = contact.iter().map(String::as_str).collect::<Vec<_>>();
        let (account, credentials) = Account::builder()
            .context("create ACME HTTP client")?
            .create(
                &NewAccount {
                    contact: &contacts,
                    terms_of_service_agreed: true,
                    only_return_existing: false,
                },
                self.config.acme.directory_url.clone(),
                None,
            )
            .await
            .context("create ACME account")?;

        let payload = serde_json::to_vec_pretty(&credentials)
            .context("serialize ACME account credentials")?;
        atomic_write(&account_path, &payload, 0o600).with_context(|| {
            format!("write ACME account credentials {}", account_path.display())
        })?;
        info!(
            domain = %self.domain(),
            email = self.config.acme.email.as_deref().unwrap_or("<none>"),
            "ACME account created"
        );
        Ok(account)
    }

    async fn issue_certificate(&self, account: &Account) -> Result<(String, String)> {
        let domain = self.domain();
        let identifiers = [Identifier::Dns(domain.clone())];
        let mut order = account
            .new_order(&NewOrder::new(&identifiers))
            .await
            .context("create ACME order")?;
        let cloudflare = CloudflareDns::new(&self.config.acme, &domain).await?;
        let retry = RetryPolicy::new()
            .initial_delay(Duration::from_secs(2))
            .backoff(1.5)
            .timeout(Duration::from_secs(180));
        let propagation = Duration::from_secs(self.config.acme.dns_propagation_seconds);
        let mut records = Vec::new();

        let prepare_result =
            prepare_authorizations(&mut order, &cloudflare, propagation, &mut records).await;
        let finish_result = if prepare_result.is_ok() {
            finish_order(&mut order, &retry).await
        } else {
            Err(anyhow!("ACME authorization failed"))
        };
        cleanup_records(&cloudflare, &records).await;
        prepare_result?;

        finish_result
    }

    fn write_certificate(&self, certificate: &str, private_key: &str) -> Result<()> {
        let (cert_path, key_path) = self
            .tls_paths()
            .context("TLS certificate paths are not configured")?;
        atomic_write(key_path, private_key.as_bytes(), 0o600)
            .with_context(|| format!("write TLS private key {}", key_path.display()))?;
        atomic_write(cert_path, certificate.as_bytes(), 0o644)
            .with_context(|| format!("write TLS certificate {}", cert_path.display()))?;
        Ok(())
    }

    fn write_marker(&self) -> Result<()> {
        let (cert_path, key_path) = self
            .tls_paths()
            .context("TLS certificate paths are not configured")?;
        let marker = ManagedCertificate {
            domain: self.domain(),
            cert_path: cert_path.display().to_string(),
            key_path: key_path.display().to_string(),
            issued_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        };
        let directory = self.state_dir();
        create_private_directory(&directory)
            .with_context(|| format!("create ACME state directory {}", directory.display()))?;
        let payload = serde_json::to_vec_pretty(&marker).context("serialize ACME marker")?;
        let marker_path = directory.join(CERTIFICATE_MARKER);
        atomic_write(&marker_path, &payload, 0o644)
            .with_context(|| format!("write ACME marker {}", marker_path.display()))?;
        Ok(())
    }
}

async fn prepare_authorizations(
    order: &mut Order,
    cloudflare: &CloudflareDns,
    propagation: Duration,
    records: &mut Vec<DnsRecord>,
) -> Result<()> {
    let mut authorizations = order.authorizations();
    while let Some(result) = authorizations.next().await {
        let mut authorization = result.context("read ACME authorization")?;
        match &authorization.status {
            AuthorizationStatus::Pending => {
                let mut challenge = authorization
                    .challenge(ChallengeType::Dns01)
                    .context("ACME authorization has no DNS-01 challenge")?;
                let identifier = challenge.identifier().to_string();
                let record_name = format!("_acme-challenge.{}", identifier.trim_end_matches('.'));
                let record_value = challenge.key_authorization().dns_value();
                let record = cloudflare.create_txt(&record_name, &record_value).await?;
                records.push(record);
                if !propagation.is_zero() {
                    tokio::time::sleep(propagation).await;
                }
                challenge
                    .set_ready()
                    .await
                    .context("mark ACME DNS-01 challenge ready")?;
            }
            AuthorizationStatus::Valid => {}
            other => bail!("unexpected ACME authorization status: {other:?}"),
        }
    }
    Ok(())
}

async fn finish_order(order: &mut Order, retry: &RetryPolicy) -> Result<(String, String)> {
    let status = order.poll_ready(retry).await.context("poll ACME order")?;
    if status != OrderStatus::Ready {
        bail!("ACME order did not become ready: {status:?}");
    }
    let private_key = order.finalize().await.context("finalize ACME order")?;
    let certificate = order
        .poll_certificate(retry)
        .await
        .context("download ACME certificate")?;
    Ok((certificate, private_key))
}

async fn cleanup_records(cloudflare: &CloudflareDns, records: &[DnsRecord]) {
    for record in records.iter().rev() {
        if let Err(error) = cloudflare.delete_txt(&record.id).await {
            warn!(
                record_id = %record.id,
                error = %error,
                "failed to remove ACME DNS-01 TXT record"
            );
        }
    }
}

fn certificate_days_remaining(cert_path: &Path) -> Option<i64> {
    let file = File::open(cert_path).ok()?;
    let certificates = rustls_pemfile::certs(&mut BufReader::new(file))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let certificate = certificates.first()?;
    let (_, parsed) = parse_x509_certificate(certificate.as_ref()).ok()?;
    let expires = parsed.tbs_certificate.validity.not_after.timestamp();
    Some((expires - Utc::now().timestamp()) / 86_400)
}

fn create_private_directory(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn atomic_write(path: &Path, contents: &[u8], mode: u32) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    let mut temporary_name = file_name;
    temporary_name.push(".tmp");
    let temporary = path.with_file_name(temporary_name);

    fs::write(&temporary, contents)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = mode;

    if let Err(error) = fs::rename(&temporary, path) {
        #[cfg(windows)]
        {
            if path.exists() {
                fs::remove_file(path)?;
                fs::rename(&temporary, path)?;
                return Ok(());
            }
        }
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

struct CloudflareDns {
    client: Client,
    token: String,
    zone_id: String,
}

impl CloudflareDns {
    async fn new(config: &AcmeConfig, hostname: &str) -> Result<Self> {
        let token = config
            .cloudflare_api_token
            .as_deref()
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .context("Cloudflare API token is not configured")?
            .to_string();
        let client = Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(concat!("Rustwood/", env!("CARGO_PKG_VERSION")))
            .build()
            .context("build Cloudflare HTTP client")?;
        let zone_id = match config
            .cloudflare_zone_id
            .as_deref()
            .map(str::trim)
            .filter(|zone_id| !zone_id.is_empty())
        {
            Some(zone_id) => zone_id.to_string(),
            None => resolve_zone(&client, &token, hostname).await?,
        };
        Ok(Self {
            client,
            token,
            zone_id,
        })
    }

    async fn create_txt(&self, name: &str, value: &str) -> Result<DnsRecord> {
        let url = format!("{CLOUDFLARE_API_BASE}/zones/{}/dns_records", self.zone_id);
        let response = self
            .client
            .post(url)
            .bearer_auth(&self.token)
            .json(&serde_json::json!({
                "type": "TXT",
                "name": name,
                "content": value,
                "ttl": 120,
                "proxied": false,
            }))
            .send()
            .await
            .context("create Cloudflare DNS-01 TXT record")?;
        let status = response.status();
        let body = response
            .text()
            .await
            .context("read Cloudflare DNS-01 response")?;
        if !status.is_success() {
            bail!(
                "Cloudflare DNS record creation failed ({status}): {}",
                cloudflare_error_message(&body)
            );
        }
        let envelope: CloudflareEnvelope<CloudflareRecord> =
            serde_json::from_str(&body).context("parse Cloudflare DNS record response")?;
        if !envelope.success {
            bail!(
                "Cloudflare DNS record creation failed: {}",
                format_cloudflare_errors(&envelope.errors)
            );
        }
        let record = envelope
            .result
            .context("Cloudflare DNS record response did not include a record")?;
        Ok(DnsRecord { id: record.id })
    }

    async fn delete_txt(&self, record_id: &str) -> Result<()> {
        let url = format!(
            "{CLOUDFLARE_API_BASE}/zones/{}/dns_records/{record_id}",
            self.zone_id
        );
        let response = self
            .client
            .delete(url)
            .bearer_auth(&self.token)
            .send()
            .await
            .context("delete Cloudflare DNS-01 TXT record")?;
        let status = response.status();
        let body = response
            .text()
            .await
            .context("read Cloudflare DNS delete response")?;
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(());
        }
        if !status.is_success() {
            bail!(
                "Cloudflare DNS record deletion failed ({status}): {}",
                cloudflare_error_message(&body)
            );
        }
        let envelope: CloudflareEnvelope<CloudflareRecord> =
            serde_json::from_str(&body).context("parse Cloudflare DNS delete response")?;
        if !envelope.success {
            bail!(
                "Cloudflare DNS record deletion failed: {}",
                format_cloudflare_errors(&envelope.errors)
            );
        }
        Ok(())
    }
}

async fn resolve_zone(client: &Client, token: &str, hostname: &str) -> Result<String> {
    let candidates = zone_candidates(hostname);
    if candidates.is_empty() {
        bail!(
            "cannot derive a Cloudflare zone from {hostname}; set RUSTWOOD_ACME_CLOUDFLARE_ZONE_ID"
        );
    }

    for candidate in candidates {
        let response = client
            .get(format!("{CLOUDFLARE_API_BASE}/zones"))
            .query(&[("name", candidate.as_str()), ("per_page", "1")])
            .bearer_auth(token)
            .send()
            .await
            .with_context(|| format!("look up Cloudflare zone {candidate}"))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .with_context(|| format!("read Cloudflare zone lookup for {candidate}"))?;
        if !status.is_success() {
            bail!(
                "Cloudflare zone lookup for {candidate} failed ({status}): {}",
                cloudflare_error_message(&body)
            );
        }
        let envelope: CloudflareEnvelope<Vec<CloudflareZone>> =
            serde_json::from_str(&body).context("parse Cloudflare zone response")?;
        if !envelope.success {
            bail!(
                "Cloudflare zone lookup for {candidate} failed: {}",
                format_cloudflare_errors(&envelope.errors)
            );
        }
        if let Some(zone) = envelope.result.unwrap_or_default().into_iter().next() {
            return Ok(zone.id);
        }
    }

    bail!("no Cloudflare zone found for {hostname}; set RUSTWOOD_ACME_CLOUDFLARE_ZONE_ID")
}

fn zone_candidates(hostname: &str) -> Vec<String> {
    let labels = hostname
        .trim_end_matches('.')
        .split('.')
        .filter(|label| !label.is_empty())
        .collect::<Vec<_>>();
    let mut candidates = Vec::new();
    for start in 0..labels.len().saturating_sub(1) {
        if labels.len() - start >= 2 {
            candidates.push(labels[start..].join("."));
        }
    }
    candidates
}

#[derive(Deserialize)]
struct CloudflareEnvelope<T> {
    success: bool,
    errors: Vec<CloudflareError>,
    result: Option<T>,
}

#[derive(Deserialize)]
struct CloudflareError {
    code: u64,
    message: String,
}

#[derive(Deserialize)]
struct CloudflareRecord {
    id: String,
}

#[derive(Deserialize)]
struct CloudflareZone {
    id: String,
}

fn format_cloudflare_errors(errors: &[CloudflareError]) -> String {
    if errors.is_empty() {
        return "Cloudflare reported an unspecified error".to_string();
    }
    errors
        .iter()
        .map(|error| format!("{}: {}", error.code, error.message))
        .collect::<Vec<_>>()
        .join("; ")
}

fn cloudflare_error_message(body: &str) -> String {
    if let Ok(envelope) = serde_json::from_str::<CloudflareEnvelope<serde_json::Value>>(body) {
        if !envelope.errors.is_empty() {
            return format_cloudflare_errors(&envelope.errors);
        }
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        "empty response".to_string()
    } else {
        trimmed.chars().take(240).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_an_acme_http_client() {
        Account::builder().expect("ACME HTTP client should initialize");
    }

    #[test]
    fn derives_cloudflare_zone_candidates_from_the_hostname() {
        assert_eq!(
            zone_candidates("mail.echoleafstudios.dev"),
            vec!["mail.echoleafstudios.dev", "echoleafstudios.dev"]
        );
        assert_eq!(
            zone_candidates("echoleafstudios.dev"),
            vec!["echoleafstudios.dev"]
        );
    }

    #[test]
    fn issues_when_no_marker_exists_then_accepts_a_managed_certificate() {
        let directory = tempfile::tempdir().unwrap();
        let generated =
            rcgen::generate_simple_self_signed(vec!["mail.example.test".to_string()]).unwrap();
        let cert_path = directory.path().join("fullchain.pem");
        let key_path = directory.path().join("privkey.pem");
        fs::write(&cert_path, generated.cert.pem()).unwrap();
        fs::write(&key_path, generated.signing_key.serialize_pem()).unwrap();

        let mut config = Config::default();
        config.hostname = "mail.example.test".to_string();
        config.data_dir = directory.path().join("data");
        config.tls.cert_path = Some(cert_path.clone());
        config.tls.key_path = Some(key_path.clone());
        config.acme.enabled = true;
        config.acme.cloudflare_api_token = Some("test-token".to_string());

        let manager = AcmeManager::new(&config);
        assert!(manager.needs_issuance());
        assert!(manager.has_usable_certificate());

        manager.write_marker().unwrap();
        assert!(!manager.needs_issuance());
    }
}
