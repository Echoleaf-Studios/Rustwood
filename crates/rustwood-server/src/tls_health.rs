use std::{fs::File, io::BufReader};

use chrono::{DateTime, Utc};
use rustwood_core::config::TlsConfig;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct TlsHealth {
    pub configured: bool,
    pub certificate_path: Option<String>,
    pub expires_at: Option<String>,
    pub days_remaining: Option<i64>,
    pub error: Option<String>,
}

pub fn inspect(tls: &TlsConfig) -> TlsHealth {
    let (Some(cert_path), Some(_key_path)) = (&tls.cert_path, &tls.key_path) else {
        return TlsHealth {
            configured: false,
            certificate_path: tls
                .cert_path
                .as_ref()
                .map(|path| path.display().to_string()),
            expires_at: None,
            days_remaining: None,
            error: None,
        };
    };

    let path = cert_path.display().to_string();
    let file = match File::open(cert_path) {
        Ok(file) => file,
        Err(error) => {
            return TlsHealth {
                configured: true,
                certificate_path: Some(path),
                expires_at: None,
                days_remaining: None,
                error: Some(format!("could not open certificate: {error}")),
            };
        }
    };

    let mut reader = BufReader::new(file);
    let certificates = match rustls_pemfile::certs(&mut reader).collect::<Result<Vec<_>, _>>() {
        Ok(certificates) => certificates,
        Err(error) => {
            return TlsHealth {
                configured: true,
                certificate_path: Some(path),
                expires_at: None,
                days_remaining: None,
                error: Some(format!("could not read certificate PEM: {error}")),
            };
        }
    };
    let Some(certificate) = certificates.first() else {
        return TlsHealth {
            configured: true,
            certificate_path: Some(path),
            expires_at: None,
            days_remaining: None,
            error: Some("certificate file contains no certificates".to_string()),
        };
    };

    let parsed = match x509_parser::parse_x509_certificate(certificate.as_ref()) {
        Ok((_, parsed)) => parsed,
        Err(error) => {
            return TlsHealth {
                configured: true,
                certificate_path: Some(path),
                expires_at: None,
                days_remaining: None,
                error: Some(format!("could not parse certificate: {error}")),
            };
        }
    };

    let expires_timestamp = parsed.tbs_certificate.validity.not_after.timestamp();
    let expires_at = DateTime::<Utc>::from_timestamp(expires_timestamp, 0)
        .map(|value| value.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    let days_remaining = Some((expires_timestamp - Utc::now().timestamp()) / 86_400);

    TlsHealth {
        configured: true,
        certificate_path: Some(path),
        expires_at,
        days_remaining,
        error: None,
    }
}
