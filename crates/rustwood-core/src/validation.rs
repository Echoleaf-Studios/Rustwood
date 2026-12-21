use crate::error::CoreError;

const MAX_DOMAIN_LEN: usize = 253;
const MAX_LOCAL_PART_LEN: usize = 64;
const MIN_PASSWORD_CHARS: usize = 12;
const MAX_PASSWORD_CHARS: usize = 1024;
const MAX_DISPLAY_NAME_CHARS: usize = 200;

pub fn normalize_domain(input: &str) -> Result<String, CoreError> {
    let domain = input.trim().trim_end_matches('.').to_ascii_lowercase();

    if domain.is_empty() || domain.len() > MAX_DOMAIN_LEN {
        return Err(CoreError::Validation(
            "domain must be between 1 and 253 characters".to_string(),
        ));
    }

    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return Err(CoreError::Validation(
            "domain must contain at least two labels".to_string(),
        ));
    }

    for label in labels {
        if label.is_empty() || label.len() > 63 {
            return Err(CoreError::Validation(
                "each domain label must be between 1 and 63 characters".to_string(),
            ));
        }

        let bytes = label.as_bytes();
        if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
            return Err(CoreError::Validation(
                "domain labels must start and end with a letter or digit".to_string(),
            ));
        }

        if !bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
        {
            return Err(CoreError::Validation(
                "domain labels may only contain letters, digits and hyphens".to_string(),
            ));
        }
    }

    Ok(domain)
}

pub fn normalize_local_part(input: &str) -> Result<String, CoreError> {
    let local_part = input.trim().to_ascii_lowercase();

    if local_part.is_empty() || local_part.len() > MAX_LOCAL_PART_LEN {
        return Err(CoreError::Validation(
            "mailbox local part must be between 1 and 64 characters".to_string(),
        ));
    }

    if local_part.starts_with('.') || local_part.ends_with('.') || local_part.contains("..") {
        return Err(CoreError::Validation(
            "mailbox local part must not start/end with a dot or contain consecutive dots"
                .to_string(),
        ));
    }

    let first = local_part.as_bytes()[0];
    let last = local_part.as_bytes()[local_part.len() - 1];
    if !first.is_ascii_alphanumeric() || !last.is_ascii_alphanumeric() {
        return Err(CoreError::Validation(
            "mailbox local part must start and end with a letter or digit".to_string(),
        ));
    }

    if !local_part
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-'))
    {
        return Err(CoreError::Validation(
            "mailbox local part may only contain letters, digits and . _ + -".to_string(),
        ));
    }

    Ok(local_part)
}

pub fn normalize_email(input: &str) -> Result<String, CoreError> {
    let email = input.trim().to_ascii_lowercase();
    let (local_part, domain) = email
        .rsplit_once('@')
        .ok_or_else(|| CoreError::Validation("email address must contain @".to_string()))?;

    if local_part.contains('@') {
        return Err(CoreError::Validation(
            "email address must contain exactly one @".to_string(),
        ));
    }

    let local_part = normalize_local_part(local_part)?;
    let domain = normalize_domain(domain)?;
    Ok(format!("{local_part}@{domain}"))
}

pub fn validate_password(password: &str) -> Result<(), CoreError> {
    let length = password.chars().count();
    if !(MIN_PASSWORD_CHARS..=MAX_PASSWORD_CHARS).contains(&length) {
        return Err(CoreError::Validation(format!(
            "password must be between {MIN_PASSWORD_CHARS} and {MAX_PASSWORD_CHARS} characters"
        )));
    }

    Ok(())
}

pub fn normalize_display_name(input: Option<&str>) -> Result<Option<String>, CoreError> {
    let Some(input) = input else {
        return Ok(None);
    };

    let display_name = input.trim();
    if display_name.is_empty() {
        return Ok(None);
    }

    if display_name.chars().count() > MAX_DISPLAY_NAME_CHARS {
        return Err(CoreError::Validation(format!(
            "display name must not exceed {MAX_DISPLAY_NAME_CHARS} characters"
        )));
    }

    if display_name.chars().any(char::is_control) {
        return Err(CoreError::Validation(
            "display name must not contain control characters".to_string(),
        ));
    }

    Ok(Some(display_name.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_valid_domains() {
        assert_eq!(normalize_domain("Example.COM.").unwrap(), "example.com");
        assert_eq!(
            normalize_domain("mail.example.test").unwrap(),
            "mail.example.test"
        );
    }

    #[test]
    fn rejects_bad_domains() {
        for value in ["", "localhost", "-example.com", "exa_mple.com", "a..com"] {
            assert!(
                normalize_domain(value).is_err(),
                "{value} should be rejected"
            );
        }
    }

    #[test]
    fn normalizes_valid_mailbox_addresses() {
        assert_eq!(
            normalize_email("Sales.Team+orders@Example.COM").unwrap(),
            "sales.team+orders@example.com"
        );
    }

    #[test]
    fn rejects_bad_local_parts() {
        for value in ["", ".user", "user.", "us..er", "user name", "user@example"] {
            assert!(
                normalize_local_part(value).is_err(),
                "{value} should be rejected"
            );
        }
    }

    #[test]
    fn enforces_password_length() {
        assert!(validate_password("too-short").is_err());
        assert!(validate_password("correct horse battery staple").is_ok());
    }

    #[test]
    fn handles_display_names() {
        assert_eq!(normalize_display_name(None).unwrap(), None);
        assert_eq!(normalize_display_name(Some("  ")).unwrap(), None);
        assert_eq!(
            normalize_display_name(Some(" Sales Team ")).unwrap(),
            Some("Sales Team".to_string())
        );
        assert!(normalize_display_name(Some("bad\nname")).is_err());
    }
}
