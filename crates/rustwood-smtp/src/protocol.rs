use rustwood_core::validation::normalize_email;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MailFrom {
    pub address: String,
    pub declared_size: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RcptTo {
    pub address: String,
}

pub(crate) fn parse_mail_from(arguments: &str) -> Result<MailFrom, &'static str> {
    let (path, parameters) = extract_path(arguments, "FROM:")?;
    let address = if path.is_empty() {
        String::new()
    } else {
        normalize_email(path).map_err(|_| "invalid sender address")?
    };

    Ok(MailFrom {
        address,
        declared_size: parse_size_parameter(parameters)?,
    })
}

pub(crate) fn parse_rcpt_to(arguments: &str) -> Result<RcptTo, &'static str> {
    let (path, _parameters) = extract_path(arguments, "TO:")?;
    if path.is_empty() {
        return Err("recipient address must not be empty");
    }

    Ok(RcptTo {
        address: normalize_email(path).map_err(|_| "invalid recipient address")?,
    })
}

fn extract_path<'a>(
    arguments: &'a str,
    keyword: &'static str,
) -> Result<(&'a str, &'a str), &'static str> {
    let arguments = arguments.trim();
    let prefix = arguments
        .get(..keyword.len())
        .ok_or("incomplete address command")?;

    if !prefix.eq_ignore_ascii_case(keyword) {
        return Err("unexpected address keyword");
    }

    let rest = arguments[keyword.len()..].trim_start();
    let rest = rest
        .strip_prefix('<')
        .ok_or("address must be enclosed in < and >")?;
    let end = rest
        .find('>')
        .ok_or("address must be enclosed in < and >")?;

    Ok((&rest[..end], rest[end + 1..].trim()))
}

fn parse_size_parameter(parameters: &str) -> Result<Option<usize>, &'static str> {
    let mut size = None;

    for token in parameters.split_ascii_whitespace() {
        let Some((name, value)) = token.split_once('=') else {
            if token.eq_ignore_ascii_case("SIZE") {
                return Err("SIZE parameter requires a value");
            }
            continue;
        };

        if !name.eq_ignore_ascii_case("SIZE") {
            continue;
        }

        if size.is_some() {
            return Err("duplicate SIZE parameter");
        }

        size = Some(
            value
                .parse::<usize>()
                .map_err(|_| "SIZE parameter must be a non-negative integer")?,
        );
    }

    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sender_with_size_and_empty_sender() {
        let parsed = parse_mail_from("FROM:<Sender@Example.Test> SIZE=1234 BODY=8BITMIME").unwrap();
        assert_eq!(parsed.address, "sender@example.test");
        assert_eq!(parsed.declared_size, Some(1234));

        let bounced = parse_mail_from("FROM:<>").unwrap();
        assert_eq!(bounced.address, "");
    }

    #[test]
    fn parses_recipient() {
        let parsed = parse_rcpt_to("TO:<Sales@Example.Test>").unwrap();
        assert_eq!(parsed.address, "sales@example.test");
    }

    #[test]
    fn rejects_malformed_addresses() {
        for value in [
            "FROM:sender@example.test",
            "FROM:<sender@example.test",
            "FROM:<not an address>",
            "TO:<>",
            "FROM:<sender@example.test> SIZE=abc",
        ] {
            let parsed = if value.starts_with("FROM") {
                parse_mail_from(value).map(|_| ())
            } else {
                parse_rcpt_to(value).map(|_| ())
            };
            assert!(parsed.is_err(), "{value} should be rejected");
        }
    }
}
