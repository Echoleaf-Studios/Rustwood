use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::{SecondsFormat, Utc};
use mail_auth::{
    common::{
        crypto::{RsaKey, Sha256},
        headers::HeaderWriter,
    },
    dkim::{DkimSigner, generate::DkimKeyPair},
};
use rustls_pki_types::{PrivateKeyDer, PrivatePkcs1KeyDer};
use serde::Serialize;
use sqlx::{AnyPool, FromRow};
use uuid::Uuid;

use crate::{error::CoreError, validation::normalize_domain};

const DKIM_HEADERS: [&str; 11] = [
    "From",
    "To",
    "Subject",
    "Date",
    "Message-ID",
    "MIME-Version",
    "Content-Type",
    "Content-Transfer-Encoding",
    "Reply-To",
    "In-Reply-To",
    "References",
];

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct DkimKey {
    pub domain_id: String,
    pub domain: String,
    pub selector: String,
    #[serde(skip_serializing)]
    pub private_key: String,
    pub public_key: String,
    pub created_at: String,
}

impl DkimKey {
    pub fn dns_name(&self) -> String {
        format!("{}._domainkey.{}", self.selector, self.domain)
    }

    pub fn dns_record(&self) -> String {
        format!("v=DKIM1; k=rsa; p={}", self.public_key)
    }
}

fn now_timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub async fn generate_dkim_key(pool: &AnyPool, domain: &str) -> Result<DkimKey, CoreError> {
    let domain = normalize_domain(domain)?;
    let domain_id: String = sqlx::query_scalar("SELECT id FROM domains WHERE name = $1")
        .bind(&domain)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::NotFound("domain".to_string()))?;

    let pair = tokio::task::spawn_blocking(|| DkimKeyPair::generate_rsa(2048))
        .await
        .map_err(|error| CoreError::Crypto(format!("DKIM key generation task failed: {error}")))?
        .map_err(|error| CoreError::Crypto(format!("DKIM key generation failed: {error}")))?;

    let selector = format!("mc{}", &Uuid::new_v4().simple().to_string()[..12]);
    let private_key = BASE64.encode(pair.private_key());
    let public_key = pair.encoded_public_key();
    let created_at = now_timestamp();

    sqlx::query(
        "INSERT INTO dkim_keys (domain_id, selector, private_key, public_key, created_at)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (domain_id) DO UPDATE SET
             selector = excluded.selector,
             private_key = excluded.private_key,
             public_key = excluded.public_key,
             created_at = excluded.created_at",
    )
    .bind(&domain_id)
    .bind(&selector)
    .bind(&private_key)
    .bind(&public_key)
    .bind(&created_at)
    .execute(pool)
    .await?;

    Ok(DkimKey {
        domain_id,
        domain,
        selector,
        private_key,
        public_key,
        created_at,
    })
}

pub async fn get_dkim_key(pool: &AnyPool, domain: &str) -> Result<Option<DkimKey>, CoreError> {
    let domain = normalize_domain(domain)?;
    Ok(sqlx::query_as::<_, DkimKey>(
        "SELECT k.domain_id, d.name AS domain, k.selector, k.private_key,
                k.public_key, k.created_at
         FROM dkim_keys k
         JOIN domains d ON d.id = k.domain_id
         WHERE d.name = $1",
    )
    .bind(domain)
    .fetch_optional(pool)
    .await?)
}

pub fn sign_message(key: &DkimKey, raw_message: &[u8]) -> Result<Vec<u8>, CoreError> {
    let private_der = BASE64
        .decode(key.private_key.as_bytes())
        .map_err(|error| CoreError::Crypto(format!("invalid stored DKIM private key: {error}")))?;
    let rsa =
        RsaKey::<Sha256>::from_key_der(PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(private_der)))
            .map_err(|error| CoreError::Crypto(format!("cannot load DKIM private key: {error}")))?;

    let signature = DkimSigner::from_key(rsa)
        .domain(key.domain.clone())
        .selector(key.selector.clone())
        .headers(DKIM_HEADERS)
        .sign(raw_message)
        .map_err(|error| CoreError::Crypto(format!("DKIM signing failed: {error}")))?;
    let header = signature.to_header();

    let mut signed = Vec::with_capacity(header.len() + raw_message.len());
    signed.extend_from_slice(header.as_bytes());
    signed.extend_from_slice(raw_message);
    Ok(signed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{accounts, config::Config, db};

    #[tokio::test]
    async fn dkim_key_generation_persists_and_signs() {
        let directory = tempfile::tempdir().unwrap();
        let config = Config {
            data_dir: directory.path().to_path_buf(),
            ..Config::default()
        };
        let pool = db::connect(&config).await.unwrap();
        accounts::create_domain(&pool, "example.test")
            .await
            .unwrap();

        let generated = generate_dkim_key(&pool, "Example.TEST.").await.unwrap();
        assert_eq!(generated.domain, "example.test");
        assert!(generated.selector.starts_with("mc"));
        assert!(generated.public_key.len() > 200);
        assert!(!generated.private_key.is_empty());
        assert_eq!(
            generated.dns_name(),
            format!("{}._domainkey.example.test", generated.selector)
        );
        assert!(generated.dns_record().starts_with("v=DKIM1; k=rsa; p="));

        let stored = get_dkim_key(&pool, "example.test").await.unwrap().unwrap();
        assert_eq!(stored.selector, generated.selector);
        assert_eq!(stored.public_key, generated.public_key);

        let message = concat!(
            "From: Sales <sales@example.test>\r\n",
            "To: User <user@remote.example>\r\n",
            "Subject: DKIM test\r\n",
            "Date: Tue, 16 Dec 2025 10:00:00 +0000\r\n",
            "Message-ID: <dkim@example.test>\r\n",
            "\r\n",
            "Signed body\r\n"
        );
        let signed = sign_message(&stored, message.as_bytes()).unwrap();
        let signed_text = String::from_utf8(signed).unwrap();
        assert!(signed_text.starts_with("DKIM-Signature: "));
        assert!(signed_text.contains("d=example.test"));
        assert!(signed_text.contains(&format!("s={}", generated.selector)));
        assert!(signed_text.ends_with(message));

        let rotated = generate_dkim_key(&pool, "example.test").await.unwrap();
        assert_ne!(rotated.selector, generated.selector);
        let stored = get_dkim_key(&pool, "example.test").await.unwrap().unwrap();
        assert_eq!(stored.selector, rotated.selector);
    }
}
