use std::{net::IpAddr, time::Duration};

use chrono::{SecondsFormat, Utc};
use hickory_resolver::{TokioResolver, proto::rr::RData};
use rustwood_core::error::CoreError;
use serde::Serialize;
use tokio::time::timeout;

const DNS_TIMEOUT: Duration = Duration::from_secs(5);
const SPF_EXPECTED: &str = "v=spf1 mx ~all";
const DMARC_EXPECTED: &str = "v=DMARC1; p=none";

#[derive(Debug, Serialize)]
pub struct DnsVerification {
    pub domain: String,
    pub checked_at: String,
    pub resolver: String,
    pub checks: Vec<DnsCheck>,
}

#[derive(Debug, Serialize)]
pub struct DnsCheck {
    pub key: String,
    pub label: String,
    pub status: String,
    pub expected: String,
    pub found: Vec<String>,
    pub message: String,
}

pub async fn verify(
    domain: &str,
    mail_hostname: &str,
    dkim: Option<(&str, &str)>,
    ipv4: Option<IpAddr>,
    ipv6: Option<IpAddr>,
) -> Result<DnsVerification, CoreError> {
    let resolver = build_resolver()?;
    let mut checks = Vec::new();
    checks.push(check_mx(&resolver, domain, mail_hostname).await);
    checks.push(check_spf(&resolver, domain).await);
    checks.push(check_dkim(&resolver, dkim).await);
    checks.push(check_dmarc(&resolver, domain).await);
    checks.push(check_ptr(&resolver, mail_hostname, ipv4, ipv6).await);

    Ok(DnsVerification {
        domain: domain.to_string(),
        checked_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        resolver: "system resolver".to_string(),
        checks,
    })
}

pub async fn lookup_mx(domain: &str) -> Result<Vec<(u16, String)>, String> {
    let resolver = build_resolver().map_err(|error| error.to_string())?;
    mx_records(&resolver, domain).await
}

fn build_resolver() -> Result<TokioResolver, CoreError> {
    TokioResolver::builder_tokio()
        .map_err(|error| {
            CoreError::Config(format!("cannot load system DNS configuration: {error}"))
        })?
        .build()
        .map_err(|error| CoreError::Config(format!("cannot build DNS resolver: {error}")))
}

async fn check_mx(resolver: &TokioResolver, domain: &str, mail_hostname: &str) -> DnsCheck {
    let expected = mail_hostname.to_string();
    match mx_records(resolver, domain).await {
        Ok(records) => {
            let found = records
                .iter()
                .map(|(priority, host)| format!("{priority} {host}"))
                .collect::<Vec<_>>();
            let status = if records
                .iter()
                .any(|(_, host)| host.eq_ignore_ascii_case(mail_hostname.trim_end_matches('.')))
            {
                "valid"
            } else if records.is_empty() {
                "missing"
            } else {
                "warning"
            };
            let message = match status {
                "valid" => "MX points to the configured Rustwood hostname.".to_string(),
                "missing" => "No MX records found for this domain.".to_string(),
                _ => "MX records exist but do not point to the configured Rustwood hostname."
                    .to_string(),
            };
            DnsCheck {
                key: "mx".to_string(),
                label: "MX Record".to_string(),
                status: status.to_string(),
                expected,
                found,
                message,
            }
        }
        Err(error) => failed_check("mx", "MX Record", expected, error),
    }
}

async fn check_spf(resolver: &TokioResolver, domain: &str) -> DnsCheck {
    match txt_records(resolver, domain).await {
        Ok(records) => {
            let found = records
                .iter()
                .filter(|record| record.to_ascii_lowercase().starts_with("v=spf1"))
                .cloned()
                .collect::<Vec<_>>();
            let (status, message) = if found.is_empty() {
                ("missing", "No SPF TXT record found for this domain.")
            } else if found.len() > 1 {
                (
                    "warning",
                    "Multiple SPF records found; SPF requires exactly one.",
                )
            } else if normalize_txt(&found[0]) == normalize_txt(SPF_EXPECTED) {
                ("valid", "SPF record matches the Rustwood guidance.")
            } else {
                (
                    "warning",
                    "SPF record found, but it differs from the Rustwood guidance.",
                )
            };
            DnsCheck {
                key: "spf".to_string(),
                label: "SPF Policy".to_string(),
                status: status.to_string(),
                expected: SPF_EXPECTED.to_string(),
                found,
                message: message.to_string(),
            }
        }
        Err(error) => failed_check("spf", "SPF Policy", SPF_EXPECTED.to_string(), error),
    }
}

async fn check_dkim(resolver: &TokioResolver, dkim: Option<(&str, &str)>) -> DnsCheck {
    let Some((dns_name, expected_record)) = dkim else {
        return DnsCheck {
            key: "dkim".to_string(),
            label: "DKIM Signing".to_string(),
            status: "missing".to_string(),
            expected: "DKIM key".to_string(),
            found: Vec::new(),
            message: "Generate a DKIM key for this domain first.".to_string(),
        };
    };

    match txt_records(resolver, dns_name).await {
        Ok(records) => {
            let status = if records
                .iter()
                .any(|record| normalize_txt(record) == normalize_txt(expected_record))
            {
                "valid"
            } else if records.is_empty() {
                "missing"
            } else {
                "warning"
            };
            let message = match status {
                "valid" => "DKIM public key matches the configured key.".to_string(),
                "missing" => "DKIM TXT record was not found.".to_string(),
                _ => "DKIM TXT record exists but does not match the configured key.".to_string(),
            };
            DnsCheck {
                key: "dkim".to_string(),
                label: "DKIM Signing".to_string(),
                status: status.to_string(),
                expected: expected_record.to_string(),
                found: records,
                message,
            }
        }
        Err(error) => failed_check("dkim", "DKIM Signing", expected_record.to_string(), error),
    }
}

async fn check_dmarc(resolver: &TokioResolver, domain: &str) -> DnsCheck {
    let name = format!("_dmarc.{domain}");
    match txt_records(resolver, &name).await {
        Ok(records) => {
            let found = records
                .iter()
                .filter(|record| record.to_ascii_lowercase().starts_with("v=dmarc1"))
                .cloned()
                .collect::<Vec<_>>();
            let status = if found.is_empty() { "missing" } else { "valid" };
            let message = if found.is_empty() {
                "No DMARC TXT record found at _dmarc."
            } else if found
                .iter()
                .any(|record| normalize_txt(record) == normalize_txt(DMARC_EXPECTED))
            {
                "DMARC record matches the starting Rustwood policy."
            } else {
                "DMARC record found; review its policy and reporting address."
            };
            DnsCheck {
                key: "dmarc".to_string(),
                label: "DMARC Policy".to_string(),
                status: status.to_string(),
                expected: DMARC_EXPECTED.to_string(),
                found,
                message: message.to_string(),
            }
        }
        Err(error) => failed_check("dmarc", "DMARC Policy", DMARC_EXPECTED.to_string(), error),
    }
}

async fn check_ptr(
    resolver: &TokioResolver,
    mail_hostname: &str,
    ipv4: Option<IpAddr>,
    ipv6: Option<IpAddr>,
) -> DnsCheck {
    let expected = mail_hostname.to_string();
    let addresses = ipv4.into_iter().chain(ipv6).collect::<Vec<_>>();
    if addresses.is_empty() {
        return DnsCheck {
            key: "ptr".to_string(),
            label: "Reverse DNS (PTR)".to_string(),
            status: "skipped".to_string(),
            expected,
            found: Vec::new(),
            message: "Enter a public IPv4 or IPv6 address to check PTR.".to_string(),
        };
    }

    let mut found = Vec::new();
    let mut errors = Vec::new();
    for address in addresses {
        match ptr_records(resolver, address).await {
            Ok(records) => found.extend(records),
            Err(error) => errors.push(format!("{address}: {error}")),
        }
    }

    if !errors.is_empty() && found.is_empty() {
        return DnsCheck {
            key: "ptr".to_string(),
            label: "Reverse DNS (PTR)".to_string(),
            status: "error".to_string(),
            expected,
            found,
            message: errors.join("; "),
        };
    }

    let status = if found
        .iter()
        .any(|name| name.eq_ignore_ascii_case(mail_hostname.trim_end_matches('.')))
    {
        "valid"
    } else if found.is_empty() {
        "missing"
    } else {
        "warning"
    };
    let message = match status {
        "valid" => "Reverse DNS matches the configured mail hostname.".to_string(),
        "missing" => "No PTR record found for the supplied address.".to_string(),
        _ => "PTR record exists but does not match the configured mail hostname.".to_string(),
    };
    DnsCheck {
        key: "ptr".to_string(),
        label: "Reverse DNS (PTR)".to_string(),
        status: status.to_string(),
        expected,
        found,
        message,
    }
}

fn failed_check(key: &str, label: &str, expected: String, error: String) -> DnsCheck {
    DnsCheck {
        key: key.to_string(),
        label: label.to_string(),
        status: "error".to_string(),
        expected,
        found: Vec::new(),
        message: error,
    }
}

async fn mx_records(resolver: &TokioResolver, domain: &str) -> Result<Vec<(u16, String)>, String> {
    let lookup = timeout(DNS_TIMEOUT, resolver.mx_lookup(domain.to_string()))
        .await
        .map_err(|_| "DNS lookup timed out".to_string())?
        .map_err(|error| error.to_string())?;
    let mut records = Vec::new();
    for record in lookup.answers() {
        if let RData::MX(mx) = &record.data {
            records.push((
                mx.preference,
                mx.exchange.to_ascii().trim_end_matches('.').to_string(),
            ));
        }
    }
    records.sort_by_key(|(priority, _)| *priority);
    Ok(records)
}

async fn txt_records(resolver: &TokioResolver, name: &str) -> Result<Vec<String>, String> {
    let lookup = timeout(DNS_TIMEOUT, resolver.txt_lookup(name.to_string()))
        .await
        .map_err(|_| "DNS lookup timed out".to_string())?
        .map_err(|error| error.to_string())?;
    Ok(lookup
        .answers()
        .iter()
        .filter_map(|record| {
            if let RData::TXT(txt) = &record.data {
                Some(
                    txt.txt_data
                        .iter()
                        .map(|part| String::from_utf8_lossy(part))
                        .collect::<String>(),
                )
            } else {
                None
            }
        })
        .collect())
}

async fn ptr_records(resolver: &TokioResolver, address: IpAddr) -> Result<Vec<String>, String> {
    let lookup = timeout(DNS_TIMEOUT, resolver.reverse_lookup(address))
        .await
        .map_err(|_| "DNS lookup timed out".to_string())?
        .map_err(|error| error.to_string())?;
    Ok(lookup
        .answers()
        .iter()
        .filter_map(|record| {
            if let RData::PTR(ptr) = &record.data {
                Some(ptr.0.to_ascii().trim_end_matches('.').to_string())
            } else {
                None
            }
        })
        .collect())
}

fn normalize_txt(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase()
}
