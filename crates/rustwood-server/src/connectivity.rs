use std::{
    collections::BTreeSet,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::{Duration, Instant},
};

use chrono::{SecondsFormat, Utc};
use rustwood_core::config::Config;
use serde::Serialize;
use tokio::{
    io::AsyncReadExt,
    net::{TcpStream, lookup_host},
    time::timeout,
};

use crate::dns_check;

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Serialize)]
pub struct ConnectivityReport {
    pub checked_at: String,
    pub hostname: String,
    pub tls_configured: bool,
    pub results: Vec<ProbeResult>,
}

#[derive(Debug, Serialize)]
pub struct ProbeResult {
    pub key: String,
    pub label: String,
    pub status: String,
    pub message: String,
    pub target: Option<String>,
    pub latency_ms: Option<u64>,
}

fn result(
    key: &str,
    label: &str,
    status: &str,
    message: impl Into<String>,
    target: Option<String>,
    latency_ms: Option<u64>,
) -> ProbeResult {
    ProbeResult {
        key: key.to_string(),
        label: label.to_string(),
        status: status.to_string(),
        message: message.into(),
        target,
        latency_ms,
    }
}

fn loopback_target(bind: SocketAddr) -> SocketAddr {
    if bind.ip().is_unspecified() {
        let ip = if bind.is_ipv4() {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            IpAddr::V6(Ipv6Addr::LOCALHOST)
        };
        SocketAddr::new(ip, bind.port())
    } else {
        bind
    }
}

async fn probe_greeting(
    key: &str,
    label: &str,
    target: SocketAddr,
    expected_prefix: &str,
) -> ProbeResult {
    let started = Instant::now();
    let outcome = timeout(PROBE_TIMEOUT, async {
        let mut stream = TcpStream::connect(target).await?;
        let mut buffer = Vec::new();
        let mut chunk = [0_u8; 256];
        loop {
            let read = stream.read(&mut chunk).await?;
            if read == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..read]);
            if buffer.contains(&b'\n') || buffer.len() >= 1024 {
                break;
            }
        }
        let first_line = String::from_utf8_lossy(&buffer)
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        Ok::<_, std::io::Error>(first_line)
    })
    .await;
    let latency = Some(started.elapsed().as_millis().min(u64::MAX as u128) as u64);

    match outcome {
        Ok(Ok(greeting)) if greeting.is_empty() => result(
            key,
            label,
            "warning",
            "TCP connection succeeded, but no greeting was received.",
            Some(target.to_string()),
            latency,
        ),
        Ok(Ok(greeting)) => {
            if expected_prefix.is_empty() || greeting.starts_with(expected_prefix) {
                result(
                    key,
                    label,
                    "ok",
                    format!("Listener responded: {greeting}"),
                    Some(target.to_string()),
                    latency,
                )
            } else {
                result(
                    key,
                    label,
                    "warning",
                    format!(
                        "Listener responded, but the greeting did not start with {expected_prefix}: {greeting}"
                    ),
                    Some(target.to_string()),
                    latency,
                )
            }
        }
        Ok(Err(error)) => result(
            key,
            label,
            "error",
            format!("Connection failed: {error}"),
            Some(target.to_string()),
            latency,
        ),
        Err(_) => result(
            key,
            label,
            "error",
            "Connection timed out.",
            Some(target.to_string()),
            latency,
        ),
    }
}

async fn probe_tcp(key: &str, label: &str, target: SocketAddr) -> ProbeResult {
    let started = Instant::now();
    let outcome = timeout(PROBE_TIMEOUT, TcpStream::connect(target)).await;
    let latency = Some(started.elapsed().as_millis().min(u64::MAX as u128) as u64);
    match outcome {
        Ok(Ok(_)) => result(
            key,
            label,
            "ok",
            "TCP connection succeeded.",
            Some(target.to_string()),
            latency,
        ),
        Ok(Err(error)) => result(
            key,
            label,
            "error",
            format!("Connection failed: {error}"),
            Some(target.to_string()),
            latency,
        ),
        Err(_) => result(
            key,
            label,
            "error",
            "Connection timed out.",
            Some(target.to_string()),
            latency,
        ),
    }
}

async fn probe_outbound_smtp(key: &str, label: &str, host: &str, port: u16) -> ProbeResult {
    let started = Instant::now();
    let outcome = timeout(PROBE_TIMEOUT, async {
        let mut stream = TcpStream::connect((host, port)).await?;
        let mut buffer = Vec::new();
        let mut chunk = [0_u8; 256];
        loop {
            let read = stream.read(&mut chunk).await?;
            if read == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..read]);
            if buffer.contains(&b'\n') || buffer.len() >= 1024 {
                break;
            }
        }
        let greeting = String::from_utf8_lossy(&buffer)
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        Ok::<_, std::io::Error>(greeting)
    })
    .await;
    let latency = Some(started.elapsed().as_millis().min(u64::MAX as u128) as u64);
    let target = format!("{host}:{port}");

    match outcome {
        Ok(Ok(greeting)) if greeting.starts_with("220") => result(
            key,
            label,
            "ok",
            format!("Remote SMTP server responded: {greeting}"),
            Some(target),
            latency,
        ),
        Ok(Ok(greeting)) if greeting.is_empty() => result(
            key,
            label,
            "warning",
            "TCP connection succeeded, but no SMTP greeting was received.",
            Some(target),
            latency,
        ),
        Ok(Ok(greeting)) => result(
            key,
            label,
            "warning",
            format!("Remote server responded, but the SMTP greeting was unexpected: {greeting}"),
            Some(target),
            latency,
        ),
        Ok(Err(error)) => result(
            key,
            label,
            "error",
            format!("Connection failed: {error}"),
            Some(target),
            latency,
        ),
        Err(_) => result(
            key,
            label,
            "error",
            "Connection timed out.",
            Some(target),
            latency,
        ),
    }
}

async fn probe_hostname(hostname: &str) -> ProbeResult {
    let started = Instant::now();
    let outcome = timeout(PROBE_TIMEOUT, lookup_host((hostname, 0))).await;
    let latency = Some(started.elapsed().as_millis().min(u64::MAX as u128) as u64);
    match outcome {
        Ok(Ok(addresses)) => {
            let addresses = addresses
                .map(|address| address.ip())
                .collect::<BTreeSet<_>>();
            if addresses.is_empty() {
                result(
                    "dns_hostname",
                    "Mail hostname DNS",
                    "error",
                    "The hostname resolved to no addresses.",
                    Some(hostname.to_string()),
                    latency,
                )
            } else {
                let list = addresses
                    .into_iter()
                    .map(|address| address.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                result(
                    "dns_hostname",
                    "Mail hostname DNS",
                    "ok",
                    format!("Resolved to {list}."),
                    Some(hostname.to_string()),
                    latency,
                )
            }
        }
        Ok(Err(error)) => result(
            "dns_hostname",
            "Mail hostname DNS",
            "error",
            format!("Resolution failed: {error}"),
            Some(hostname.to_string()),
            latency,
        ),
        Err(_) => result(
            "dns_hostname",
            "Mail hostname DNS",
            "error",
            "DNS resolution timed out.",
            Some(hostname.to_string()),
            latency,
        ),
    }
}

pub async fn run(config: &Config, domain: Option<&str>) -> ConnectivityReport {
    let mut results = vec![probe_hostname(&config.hostname).await];

    results.push(
        probe_greeting(
            "smtp_inbound",
            "SMTP inbound listener",
            loopback_target(config.smtp.bind),
            "220",
        )
        .await,
    );

    if let Some(bind) = config.smtp.submission_bind {
        results.push(
            probe_greeting(
                "smtp_submission",
                "SMTP submission listener",
                loopback_target(bind),
                "220",
            )
            .await,
        );
    } else {
        results.push(result(
            "smtp_submission",
            "SMTP submission listener",
            "skipped",
            "No submission listener is configured.",
            None,
            None,
        ));
    }

    if let Some(bind) = config.smtp.smtps_bind {
        if config.tls.is_enabled() {
            results.push(probe_tcp("smtps", "SMTPS listener", loopback_target(bind)).await);
        } else {
            results.push(result(
                "smtps",
                "SMTPS listener",
                "skipped",
                "TLS is not configured; the SMTPS listener is disabled.",
                None,
                None,
            ));
        }
    } else {
        results.push(result(
            "smtps",
            "SMTPS listener",
            "skipped",
            "No SMTPS listener is configured.",
            None,
            None,
        ));
    }

    results.push(
        probe_greeting(
            "imap",
            "IMAP listener",
            loopback_target(config.imap.bind),
            "* OK",
        )
        .await,
    );

    if let Some(bind) = config.imap.imaps_bind {
        if config.tls.is_enabled() {
            results.push(probe_tcp("imaps", "IMAPS listener", loopback_target(bind)).await);
        } else {
            results.push(result(
                "imaps",
                "IMAPS listener",
                "skipped",
                "TLS is not configured; the IMAPS listener is disabled.",
                None,
                None,
            ));
        }
    } else {
        results.push(result(
            "imaps",
            "IMAPS listener",
            "skipped",
            "No IMAPS listener is configured.",
            None,
            None,
        ));
    }

    results.push(
        probe_tcp(
            "admin_http",
            "Admin HTTP listener",
            loopback_target(config.http.bind),
        )
        .await,
    );

    if let Some(bind) = config.http.https_bind {
        if config.tls.is_enabled() {
            results.push(
                probe_tcp("admin_https", "Admin HTTPS listener", loopback_target(bind)).await,
            );
        } else {
            results.push(result(
                "admin_https",
                "Admin HTTPS listener",
                "skipped",
                "TLS is not configured; the HTTPS listener is disabled.",
                None,
                None,
            ));
        }
    } else {
        results.push(result(
            "admin_https",
            "Admin HTTPS listener",
            "skipped",
            "No HTTPS listener is configured.",
            None,
            None,
        ));
    }

    let domain = domain.map(str::trim).filter(|value| !value.is_empty());
    if let Some(domain) = domain {
        let mx = dns_check::lookup_mx(domain).await;
        let records = match mx {
            Ok(records) => records,
            Err(error) => {
                results.push(result(
                    "domain_mx",
                    "Domain MX",
                    "error",
                    format!("MX lookup failed: {error}"),
                    Some(domain.to_string()),
                    None,
                ));
                Vec::new()
            }
        };
        if !records.is_empty() {
            let list = records
                .iter()
                .map(|(priority, host)| format!("{priority} {host}"))
                .collect::<Vec<_>>()
                .join(", ");
            results.push(result(
                "domain_mx",
                "Domain MX",
                "ok",
                format!("MX records: {list}."),
                Some(domain.to_string()),
                None,
            ));
            if let Some((_, host)) = records.first() {
                results.push(
                    probe_outbound_smtp("outbound_smtp", "Outbound SMTP port 25", host, 25).await,
                );
            }
        } else if !results.iter().any(|probe| probe.key == "domain_mx") {
            results.push(result(
                "domain_mx",
                "Domain MX",
                "warning",
                "No MX records were found for this domain.",
                Some(domain.to_string()),
                None,
            ));
        }
    } else {
        results.push(result(
            "domain_mx",
            "Domain MX",
            "skipped",
            "Provide a domain to check MX records and outbound SMTP.",
            None,
            None,
        ));
        results.push(result(
            "outbound_smtp",
            "Outbound SMTP port 25",
            "skipped",
            "Provide a domain to check MX records and outbound SMTP.",
            None,
            None,
        ));
    }

    ConnectivityReport {
        checked_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        hostname: config.hostname.clone(),
        tls_configured: config.tls.is_enabled(),
        results,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn probes_local_smtp_and_imap_listeners() {
        let smtp_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let imap_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let smtp_addr = smtp_listener.local_addr().unwrap();
        let imap_addr = imap_listener.local_addr().unwrap();
        let http_addr = http_listener.local_addr().unwrap();

        let smtp_task = tokio::spawn(async move {
            let (mut stream, _) = smtp_listener.accept().await.unwrap();
            stream.write_all(b"220 test smtp ready\r\n").await.unwrap();
            stream.flush().await.unwrap();
        });
        let imap_task = tokio::spawn(async move {
            let (mut stream, _) = imap_listener.accept().await.unwrap();
            stream.write_all(b"* OK test imap ready\r\n").await.unwrap();
            stream.flush().await.unwrap();
        });
        let http_task = tokio::spawn(async move {
            let (_stream, _) = http_listener.accept().await.unwrap();
        });

        let config = Config {
            hostname: "localhost".to_string(),
            smtp: rustwood_core::config::SmtpConfig {
                bind: smtp_addr,
                submission_bind: None,
                smtps_bind: None,
                ..Default::default()
            },
            imap: rustwood_core::config::ImapConfig {
                bind: imap_addr,
                imaps_bind: None,
                ..Default::default()
            },
            http: rustwood_core::config::HttpConfig {
                bind: http_addr,
                https_bind: None,
                ..Default::default()
            },
            ..Default::default()
        };

        let report = run(&config, None).await;
        let smtp = report
            .results
            .iter()
            .find(|probe| probe.key == "smtp_inbound")
            .unwrap();
        let imap = report
            .results
            .iter()
            .find(|probe| probe.key == "imap")
            .unwrap();
        assert_eq!(smtp.status, "ok");
        assert_eq!(imap.status, "ok");
        assert!(smtp.message.contains("220"));

        smtp_task.await.unwrap();
        imap_task.await.unwrap();
        http_task.await.unwrap();
    }
}
