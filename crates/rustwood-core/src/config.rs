use std::{
    env, fmt, fs,
    net::SocketAddr,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::error::CoreError;

fn env_var(name: &str) -> Option<String> {
    env::var(format!("RUSTWOOD_{name}"))
        .or_else(|_| env::var(format!("MAILCORE_{name}")))
        .ok()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub hostname: String,
    pub data_dir: PathBuf,
    pub http: HttpConfig,
    pub smtp: SmtpConfig,
    pub imap: ImapConfig,
    pub tls: TlsConfig,
    pub acme: AcmeConfig,
    pub queue: QueueConfig,
    pub retention: RetentionConfig,
    pub admin_session_ttl_hours: u64,
    pub database: DatabaseConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hostname: "localhost".to_string(),
            data_dir: PathBuf::from("data"),
            http: HttpConfig::default(),
            smtp: SmtpConfig::default(),
            imap: ImapConfig::default(),
            tls: TlsConfig::default(),
            acme: AcmeConfig::default(),
            queue: QueueConfig::default(),
            retention: RetentionConfig::default(),
            admin_session_ttl_hours: 12,
            database: DatabaseConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseDriver {
    #[default]
    Sqlite,
    Postgres,
}

impl DatabaseDriver {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(default)]
pub struct DatabaseConfig {
    pub driver: DatabaseDriver,
    pub path: Option<PathBuf>,
    pub url: Option<String>,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            driver: DatabaseDriver::Sqlite,
            path: None,
            url: None,
        }
    }
}

impl fmt::Debug for DatabaseConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DatabaseConfig")
            .field("driver", &self.driver)
            .field("path", &self.path)
            .field("url", &self.url.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct HttpConfig {
    pub bind: SocketAddr,
    pub https_bind: Option<SocketAddr>,
    pub admin_dir: PathBuf,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:8081"
                .parse()
                .expect("valid default HTTP bind address"),
            https_bind: None,
            admin_dir: PathBuf::from("admin/dist"),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SmtpConfig {
    pub bind: SocketAddr,
    pub submission_bind: Option<SocketAddr>,
    pub smtps_bind: Option<SocketAddr>,
    pub max_message_bytes: usize,
    pub command_timeout_seconds: u64,
    pub max_connections: usize,
}

impl Default for SmtpConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:2525"
                .parse()
                .expect("valid default SMTP bind address"),
            submission_bind: Some(
                "127.0.0.1:2587"
                    .parse()
                    .expect("valid default SMTP submission bind address"),
            ),
            smtps_bind: None,
            max_message_bytes: 25 * 1024 * 1024,
            command_timeout_seconds: 300,
            max_connections: 100,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ImapConfig {
    pub bind: SocketAddr,
    pub imaps_bind: Option<SocketAddr>,
    pub max_message_bytes: usize,
    pub max_connections: usize,
    pub idle_poll_interval_seconds: u64,
}

impl Default for ImapConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:1143"
                .parse()
                .expect("valid default IMAP bind address"),
            imaps_bind: None,
            max_message_bytes: 25 * 1024 * 1024,
            max_connections: 100,
            idle_poll_interval_seconds: 5,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct QueueConfig {
    pub enabled: bool,
    pub poll_interval_seconds: u64,
    pub max_attempts: i64,
    pub lease_seconds: u64,
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            poll_interval_seconds: 5,
            max_attempts: 5,
            lease_seconds: 600,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct RetentionConfig {
    pub enabled: bool,
    pub trash_days: i64,
    pub spam_days: i64,
    pub poll_interval_seconds: u64,
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            trash_days: 30,
            spam_days: 30,
            poll_interval_seconds: 3600,
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(default)]
pub struct AcmeConfig {
    pub enabled: bool,
    pub directory_url: String,
    pub email: Option<String>,
    pub cloudflare_api_token: Option<String>,
    pub cloudflare_zone_id: Option<String>,
    pub renew_before_days: u64,
    pub check_interval_seconds: u64,
    pub dns_propagation_seconds: u64,
}

impl Default for AcmeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            directory_url: "https://acme-v02.api.letsencrypt.org/directory".to_string(),
            email: None,
            cloudflare_api_token: None,
            cloudflare_zone_id: None,
            renew_before_days: 30,
            check_interval_seconds: 3600,
            dns_propagation_seconds: 30,
        }
    }
}

impl fmt::Debug for AcmeConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AcmeConfig")
            .field("enabled", &self.enabled)
            .field("directory_url", &self.directory_url)
            .field("email", &self.email)
            .field(
                "cloudflare_api_token",
                &self.cloudflare_api_token.as_ref().map(|_| "<redacted>"),
            )
            .field("cloudflare_zone_id", &self.cloudflare_zone_id)
            .field("renew_before_days", &self.renew_before_days)
            .field("check_interval_seconds", &self.check_interval_seconds)
            .field("dns_propagation_seconds", &self.dns_propagation_seconds)
            .finish()
    }
}

impl AcmeConfig {
    fn validate(&self, tls: &TlsConfig) -> Result<(), CoreError> {
        if !self.enabled {
            return Ok(());
        }

        if !tls.is_enabled() {
            return Err(CoreError::Config(
                "tls.cert_path and tls.key_path are required when acme.enabled is true".to_string(),
            ));
        }

        if self.directory_url.trim().is_empty() {
            return Err(CoreError::Config(
                "acme.directory_url must not be empty".to_string(),
            ));
        }

        if !self.directory_url.starts_with("https://") {
            return Err(CoreError::Config(
                "acme.directory_url must use https://".to_string(),
            ));
        }

        if self
            .cloudflare_api_token
            .as_deref()
            .is_none_or(|token| token.trim().is_empty())
        {
            return Err(CoreError::Config(
                "acme.cloudflare_api_token is required when acme.enabled is true".to_string(),
            ));
        }

        if self.renew_before_days == 0 || self.renew_before_days > 90 {
            return Err(CoreError::Config(
                "acme.renew_before_days must be between 1 and 90".to_string(),
            ));
        }

        if self.check_interval_seconds < 60 || self.check_interval_seconds > 86_400 {
            return Err(CoreError::Config(
                "acme.check_interval_seconds must be between 60 and 86400".to_string(),
            ));
        }

        if self.dns_propagation_seconds > 600 {
            return Err(CoreError::Config(
                "acme.dns_propagation_seconds must be at most 600".to_string(),
            ));
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct TlsConfig {
    pub cert_path: Option<PathBuf>,
    pub key_path: Option<PathBuf>,
    pub reload_interval_seconds: u64,
}

impl Default for TlsConfig {
    fn default() -> Self {
        Self {
            cert_path: None,
            key_path: None,
            reload_interval_seconds: 60,
        }
    }
}

impl TlsConfig {
    pub fn is_enabled(&self) -> bool {
        self.cert_path.is_some() && self.key_path.is_some()
    }

    fn validate(&self) -> Result<(), CoreError> {
        match (&self.cert_path, &self.key_path) {
            (None, None) => Ok(()),
            (Some(cert_path), Some(key_path)) => {
                if cert_path.as_os_str().is_empty() || key_path.as_os_str().is_empty() {
                    return Err(CoreError::Config(
                        "tls.cert_path and tls.key_path must not be empty".to_string(),
                    ));
                }
                Ok(())
            }
            _ => Err(CoreError::Config(
                "tls.cert_path and tls.key_path must either both be set or both be omitted"
                    .to_string(),
            )),
        }
    }
}

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Self, CoreError> {
        let mut config = match path {
            Some(path) => {
                let contents = fs::read_to_string(path).map_err(|error| {
                    CoreError::Config(format!("cannot read {}: {error}", path.display()))
                })?;
                Self::from_toml_str(&contents)?
            }
            None => Self::default(),
        };

        if let Some(value) = env_var("HOSTNAME")
            && !value.is_empty()
        {
            config.hostname = value;
        }

        if let Some(value) = env_var("DATA_DIR")
            && !value.is_empty()
        {
            config.data_dir = PathBuf::from(value);
        }

        if let Some(value) = env_var("HTTP_BIND") {
            config.http.bind = value.parse().map_err(|_| {
                CoreError::Config(format!(
                    "RUSTWOOD_HTTP_BIND is not a valid address: {value}"
                ))
            })?;
        }

        if let Some(value) = env_var("HTTPS_BIND") {
            let value = value.trim();
            config.http.https_bind = if value.is_empty() {
                None
            } else {
                Some(value.parse().map_err(|_| {
                    CoreError::Config(format!(
                        "RUSTWOOD_HTTPS_BIND is not a valid address: {value}"
                    ))
                })?)
            };
        }

        if let Some(value) = env_var("SMTP_BIND") {
            config.smtp.bind = value.parse().map_err(|_| {
                CoreError::Config(format!(
                    "RUSTWOOD_SMTP_BIND is not a valid address: {value}"
                ))
            })?;
        }

        if let Some(value) = env_var("SMTP_MAX_MESSAGE_BYTES")
            && !value.is_empty()
        {
            config.smtp.max_message_bytes = value.parse().map_err(|_| {
                CoreError::Config(format!(
                    "RUSTWOOD_SMTP_MAX_MESSAGE_BYTES is not a valid number: {value}"
                ))
            })?;
        }

        if let Some(value) = env_var("IMAP_BIND") {
            config.imap.bind = value.parse().map_err(|_| {
                CoreError::Config(format!(
                    "RUSTWOOD_IMAP_BIND is not a valid address: {value}"
                ))
            })?;
        }

        if let Some(value) = env_var("IMAP_MAX_MESSAGE_BYTES")
            && !value.is_empty()
        {
            config.imap.max_message_bytes = value.parse().map_err(|_| {
                CoreError::Config(format!(
                    "RUSTWOOD_IMAP_MAX_MESSAGE_BYTES is not a valid number: {value}"
                ))
            })?;
        }

        if let Some(value) = env_var("IMAP_IDLE_POLL_SECONDS")
            && !value.is_empty()
        {
            config.imap.idle_poll_interval_seconds = value.parse().map_err(|_| {
                CoreError::Config(format!(
                    "RUSTWOOD_IMAP_IDLE_POLL_SECONDS is not a valid number: {value}"
                ))
            })?;
        }

        if let Some(value) = env_var("SUBMISSION_BIND") {
            let value = value.trim();
            config.smtp.submission_bind = if value.is_empty() {
                None
            } else {
                Some(value.parse().map_err(|_| {
                    CoreError::Config(format!(
                        "RUSTWOOD_SUBMISSION_BIND is not a valid address: {value}"
                    ))
                })?)
            };
        }

        if let Some(value) = env_var("SMTPS_BIND") {
            let value = value.trim();
            config.smtp.smtps_bind = if value.is_empty() {
                None
            } else {
                Some(value.parse().map_err(|_| {
                    CoreError::Config(format!(
                        "RUSTWOOD_SMTPS_BIND is not a valid address: {value}"
                    ))
                })?)
            };
        }

        if let Some(value) = env_var("IMAPS_BIND") {
            let value = value.trim();
            config.imap.imaps_bind = if value.is_empty() {
                None
            } else {
                Some(value.parse().map_err(|_| {
                    CoreError::Config(format!(
                        "RUSTWOOD_IMAPS_BIND is not a valid address: {value}"
                    ))
                })?)
            };
        }

        if let Some(value) = env_var("TLS_CERT") {
            let value = value.trim();
            config.tls.cert_path = (!value.is_empty()).then(|| PathBuf::from(value));
        }

        if let Some(value) = env_var("TLS_KEY") {
            let value = value.trim();
            config.tls.key_path = (!value.is_empty()).then(|| PathBuf::from(value));
        }

        if let Some(value) = env_var("TLS_RELOAD_SECONDS") {
            config.tls.reload_interval_seconds = value.trim().parse::<u64>().map_err(|_| {
                CoreError::Config(format!(
                    "RUSTWOOD_TLS_RELOAD_SECONDS is not a number: {value}"
                ))
            })?;
        }

        if let Some(value) = env_var("ACME_ENABLED") {
            let value = value.trim();
            if !value.is_empty() {
                config.acme.enabled = match value.to_ascii_lowercase().as_str() {
                    "1" | "true" | "yes" | "on" => true,
                    "0" | "false" | "no" | "off" => false,
                    _ => {
                        return Err(CoreError::Config(format!(
                            "RUSTWOOD_ACME_ENABLED is not a boolean: {value}"
                        )));
                    }
                };
            }
        }

        if let Some(value) = env_var("ACME_DIRECTORY_URL")
            && !value.trim().is_empty()
        {
            config.acme.directory_url = value.trim().to_string();
        }

        if let Some(value) = env_var("ACME_EMAIL") {
            let value = value.trim();
            config.acme.email = (!value.is_empty()).then(|| value.to_string());
        }

        if let Some(value) = env_var("ACME_CLOUDFLARE_API_TOKEN") {
            let value = value.trim();
            config.acme.cloudflare_api_token = (!value.is_empty()).then(|| value.to_string());
        }

        if let Some(value) = env_var("ACME_CLOUDFLARE_ZONE_ID") {
            let value = value.trim();
            config.acme.cloudflare_zone_id = (!value.is_empty()).then(|| value.to_string());
        }

        if let Some(value) = env_var("ACME_RENEW_DAYS")
            && !value.trim().is_empty()
        {
            config.acme.renew_before_days = value.trim().parse().map_err(|_| {
                CoreError::Config(format!("RUSTWOOD_ACME_RENEW_DAYS is not a number: {value}"))
            })?;
        }

        if let Some(value) = env_var("ACME_CHECK_SECONDS")
            && !value.trim().is_empty()
        {
            config.acme.check_interval_seconds = value.trim().parse().map_err(|_| {
                CoreError::Config(format!(
                    "RUSTWOOD_ACME_CHECK_SECONDS is not a number: {value}"
                ))
            })?;
        }

        if let Some(value) = env_var("ACME_DNS_PROPAGATION_SECONDS")
            && !value.trim().is_empty()
        {
            config.acme.dns_propagation_seconds = value.trim().parse().map_err(|_| {
                CoreError::Config(format!(
                    "RUSTWOOD_ACME_DNS_PROPAGATION_SECONDS is not a number: {value}"
                ))
            })?;
        }

        if let Some(value) = env_var("ADMIN_DIR")
            && !value.is_empty()
        {
            config.http.admin_dir = PathBuf::from(value);
        }

        if let Some(value) = env_var("RETENTION_ENABLED") {
            config.retention.enabled = match value.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" | "on" => true,
                "0" | "false" | "no" | "off" => false,
                _ => {
                    return Err(CoreError::Config(format!(
                        "RUSTWOOD_RETENTION_ENABLED is not a boolean: {value}"
                    )));
                }
            };
        }
        if let Some(value) = env_var("RETENTION_TRASH_DAYS")
            && !value.is_empty()
        {
            config.retention.trash_days = value.parse().map_err(|_| {
                CoreError::Config(format!(
                    "RUSTWOOD_RETENTION_TRASH_DAYS is not a number: {value}"
                ))
            })?;
        }
        if let Some(value) = env_var("RETENTION_SPAM_DAYS")
            && !value.is_empty()
        {
            config.retention.spam_days = value.parse().map_err(|_| {
                CoreError::Config(format!(
                    "RUSTWOOD_RETENTION_SPAM_DAYS is not a number: {value}"
                ))
            })?;
        }
        if let Some(value) = env_var("RETENTION_POLL_SECONDS")
            && !value.is_empty()
        {
            config.retention.poll_interval_seconds = value.parse().map_err(|_| {
                CoreError::Config(format!(
                    "RUSTWOOD_RETENTION_POLL_SECONDS is not a number: {value}"
                ))
            })?;
        }

        if let Some(value) = env_var("DATABASE_URL") {
            let value = value.trim();
            if !value.is_empty() {
                config.database.driver = DatabaseDriver::Postgres;
                config.database.path = None;
                config.database.url = Some(value.to_string());
            }
        }

        config.validate()?;
        Ok(config)
    }

    pub fn from_toml_str(contents: &str) -> Result<Self, CoreError> {
        let config: Self = toml::from_str(contents)
            .map_err(|error| CoreError::Config(format!("invalid TOML: {error}")))?;
        config.validate()?;
        Ok(config)
    }

    pub fn sqlite_path(&self) -> Option<PathBuf> {
        if self.database.driver != DatabaseDriver::Sqlite {
            return None;
        }

        let configured = self
            .database
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from("rustwood.db"));

        if configured.is_absolute() {
            Some(configured)
        } else {
            Some(self.data_dir.join(configured))
        }
    }

    pub fn database_target(&self) -> String {
        match self.database.driver {
            DatabaseDriver::Sqlite => format!(
                "sqlite ({})",
                self.sqlite_path()
                    .expect("SQLite driver always resolves a path")
                    .display()
            ),
            DatabaseDriver::Postgres => "postgres".to_string(),
        }
    }

    fn validate(&self) -> Result<(), CoreError> {
        if self.hostname.trim().is_empty() {
            return Err(CoreError::Config("hostname must not be empty".to_string()));
        }

        if self.hostname.len() > 253
            || !self
                .hostname
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
        {
            return Err(CoreError::Config(
                "hostname must contain only letters, digits, dots and hyphens, and be at most 253 bytes"
                    .to_string(),
            ));
        }

        if self.admin_session_ttl_hours == 0 || self.admin_session_ttl_hours > 720 {
            return Err(CoreError::Config(
                "admin_session_ttl_hours must be between 1 and 720".to_string(),
            ));
        }

        if self.data_dir.as_os_str().is_empty() {
            return Err(CoreError::Config("data_dir must not be empty".to_string()));
        }

        if self.http.admin_dir.as_os_str().is_empty() {
            return Err(CoreError::Config(
                "http.admin_dir must not be empty".to_string(),
            ));
        }

        if self.http.https_bind == Some(self.http.bind) {
            return Err(CoreError::Config(
                "http.bind and http.https_bind must not be the same address".to_string(),
            ));
        }

        if self.smtp.max_message_bytes < 1024 || self.smtp.max_message_bytes > 1024 * 1024 * 1024 {
            return Err(CoreError::Config(
                "smtp.max_message_bytes must be between 1024 and 1073741824".to_string(),
            ));
        }

        if self.smtp.command_timeout_seconds == 0 || self.smtp.command_timeout_seconds > 3600 {
            return Err(CoreError::Config(
                "smtp.command_timeout_seconds must be between 1 and 3600".to_string(),
            ));
        }

        if self.smtp.max_connections == 0 {
            return Err(CoreError::Config(
                "smtp.max_connections must be greater than zero".to_string(),
            ));
        }

        if self.imap.idle_poll_interval_seconds == 0 || self.imap.idle_poll_interval_seconds > 600 {
            return Err(CoreError::Config(
                "imap.idle_poll_interval_seconds must be between 1 and 600".to_string(),
            ));
        }

        if self.retention.poll_interval_seconds < 5 || self.retention.poll_interval_seconds > 86_400
        {
            return Err(CoreError::Config(
                "retention.poll_interval_seconds must be between 5 and 86400".to_string(),
            ));
        }

        if self.retention.trash_days < 0 || self.retention.trash_days > 3650 {
            return Err(CoreError::Config(
                "retention.trash_days must be between 0 and 3650".to_string(),
            ));
        }

        if self.retention.spam_days < 0 || self.retention.spam_days > 3650 {
            return Err(CoreError::Config(
                "retention.spam_days must be between 0 and 3650".to_string(),
            ));
        }

        if self.queue.poll_interval_seconds == 0 || self.queue.poll_interval_seconds > 3600 {
            return Err(CoreError::Config(
                "queue.poll_interval_seconds must be between 1 and 3600".to_string(),
            ));
        }

        if self.queue.max_attempts < 1 || self.queue.max_attempts > 100 {
            return Err(CoreError::Config(
                "queue.max_attempts must be between 1 and 100".to_string(),
            ));
        }

        if self.queue.lease_seconds < 30 || self.queue.lease_seconds > 86_400 {
            return Err(CoreError::Config(
                "queue.lease_seconds must be between 30 and 86400".to_string(),
            ));
        }

        if self.imap.max_message_bytes < 1024 || self.imap.max_message_bytes > 1024 * 1024 * 1024 {
            return Err(CoreError::Config(
                "imap.max_message_bytes must be between 1024 and 1073741824".to_string(),
            ));
        }

        if self.imap.max_connections == 0 {
            return Err(CoreError::Config(
                "imap.max_connections must be greater than zero".to_string(),
            ));
        }

        self.tls.validate()?;
        self.acme.validate(&self.tls)?;
        self.database.validate()?;
        Ok(())
    }
}

impl DatabaseConfig {
    fn validate(&self) -> Result<(), CoreError> {
        match self.driver {
            DatabaseDriver::Sqlite => {
                if self.url.is_some() {
                    return Err(CoreError::Config(
                        "database.url is only valid with driver = \"postgres\"; use database.path for SQLite"
                            .to_string(),
                    ));
                }
            }
            DatabaseDriver::Postgres => {
                if self.path.is_some() {
                    return Err(CoreError::Config(
                        "database.path is only valid with driver = \"sqlite\"".to_string(),
                    ));
                }

                let url = self
                    .url
                    .as_deref()
                    .map(str::trim)
                    .filter(|url| !url.is_empty())
                    .ok_or_else(|| {
                        CoreError::Config(
                            "database.url is required when driver = \"postgres\"".to_string(),
                        )
                    })?;

                let scheme = url.split_once("://").map(|(scheme, _)| scheme);
                if !matches!(
                    scheme.map(str::to_ascii_lowercase).as_deref(),
                    Some("postgres" | "postgresql")
                ) {
                    return Err(CoreError::Config(
                        "database.url must use the postgres:// or postgresql:// scheme".to_string(),
                    ));
                }
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_usable() {
        let config = Config::default();
        assert_eq!(config.hostname, "localhost");
        assert_eq!(config.http.bind, "127.0.0.1:8081".parse().unwrap());
        assert_eq!(config.http.https_bind, None);
        assert_eq!(config.http.admin_dir, PathBuf::from("admin/dist"));
        assert_eq!(config.smtp.bind, "127.0.0.1:2525".parse().unwrap());
        assert_eq!(
            config.smtp.submission_bind,
            Some("127.0.0.1:2587".parse().unwrap())
        );
        assert_eq!(config.smtp.smtps_bind, None);
        assert_eq!(config.smtp.max_message_bytes, 25 * 1024 * 1024);
        assert_eq!(config.smtp.command_timeout_seconds, 300);
        assert_eq!(config.smtp.max_connections, 100);
        assert_eq!(config.imap.bind, "127.0.0.1:1143".parse().unwrap());
        assert_eq!(config.imap.imaps_bind, None);
        assert_eq!(config.imap.max_message_bytes, 25 * 1024 * 1024);
        assert_eq!(config.imap.max_connections, 100);
        assert_eq!(config.imap.idle_poll_interval_seconds, 5);
        assert_eq!(config.tls.cert_path, None);
        assert_eq!(config.tls.key_path, None);
        assert!(!config.acme.enabled);
        assert_eq!(
            config.acme.directory_url,
            "https://acme-v02.api.letsencrypt.org/directory"
        );
        assert_eq!(config.acme.renew_before_days, 30);
        assert_eq!(config.acme.check_interval_seconds, 3600);
        assert_eq!(config.acme.dns_propagation_seconds, 30);
        assert!(config.queue.enabled);
        assert_eq!(config.queue.poll_interval_seconds, 5);
        assert_eq!(config.queue.max_attempts, 5);
        assert_eq!(config.queue.lease_seconds, 600);
        assert_eq!(config.admin_session_ttl_hours, 12);
        assert_eq!(config.database.driver, DatabaseDriver::Sqlite);
        assert_eq!(
            config.sqlite_path().unwrap(),
            PathBuf::from("data/rustwood.db")
        );
    }

    #[test]
    fn tls_configuration_requires_both_certificate_and_key() {
        let error = Config::from_toml_str(
            r#"
            [tls]
            cert_path = "cert.pem"
            "#,
        )
        .unwrap_err();
        assert!(matches!(error, CoreError::Config(_)));
    }

    #[test]
    fn parses_postgres_configuration_and_redacts_url_in_debug() {
        let url = "postgresql://rustwood:secret@db.example.test/rustwood?sslmode=require";
        let config = Config::from_toml_str(&format!(
            r#"
            [database]
            driver = "postgres"
            url = "{url}"
            "#
        ))
        .unwrap();

        assert_eq!(config.database.driver, DatabaseDriver::Postgres);
        assert!(config.sqlite_path().is_none());
        assert_eq!(config.database.url.as_deref(), Some(url));

        let debug = format!("{:?}", config.database);
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("secret"));
    }

    #[test]
    fn requires_a_postgres_url_when_postgres_is_selected() {
        let error = Config::from_toml_str(
            r#"
            [database]
            driver = "postgres"
            "#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("database.url"));
    }

    #[test]
    fn rejects_a_non_postgres_url() {
        let error = Config::from_toml_str(
            r#"
            [database]
            driver = "postgres"
            url = "mysql://rustwood:secret@db/rustwood"
            "#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("postgres://"));
    }

    #[test]
    fn parses_partial_configuration_with_defaults() {
        let config = Config::from_toml_str(
            r#"
            hostname = "mail.example.test"
            [http]
            bind = "127.0.0.1:18080"
            https_bind = "127.0.0.1:18443"
            admin_dir = "ui/dist"
            "#,
        )
        .unwrap();

        assert_eq!(config.hostname, "mail.example.test");
        assert_eq!(config.http.bind, "127.0.0.1:18080".parse().unwrap());
        assert_eq!(
            config.http.https_bind,
            Some("127.0.0.1:18443".parse().unwrap())
        );
        assert_eq!(config.http.admin_dir, PathBuf::from("ui/dist"));
        assert_eq!(config.data_dir, PathBuf::from("data"));
    }

    #[test]
    fn rejects_duplicate_http_and_https_bind() {
        let error = Config::from_toml_str(
            r#"
            [http]
            bind = "127.0.0.1:18080"
            https_bind = "127.0.0.1:18080"
            "#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("https_bind"));
    }

    #[test]
    fn rejects_invalid_session_ttl() {
        let error = Config::from_toml_str("admin_session_ttl_hours = 0").unwrap_err();
        assert!(error.to_string().contains("admin_session_ttl_hours"));
    }

    #[test]
    fn acme_requires_tls_and_cloudflare_configuration() {
        let error = Config::from_toml_str(
            r#"
            [acme]
            enabled = true
            "#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("tls.cert_path"));

        let error = Config::from_toml_str(
            r#"
            [tls]
            cert_path = "cert.pem"
            key_path = "key.pem"
            [acme]
            enabled = true
            "#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("cloudflare_api_token"));
    }

    #[test]
    fn acme_accepts_valid_configuration_and_redacts_the_token() {
        let config = Config::from_toml_str(
            r#"
            [tls]
            cert_path = "cert.pem"
            key_path = "key.pem"
            [acme]
            enabled = true
            cloudflare_api_token = "super-secret-token"
            email = "admin@example.test"
            "#,
        )
        .unwrap();

        assert!(config.acme.enabled);
        assert_eq!(
            config.acme.directory_url,
            "https://acme-v02.api.letsencrypt.org/directory"
        );
        let debug = format!("{:?}", config.acme);
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("super-secret-token"));
    }
}
