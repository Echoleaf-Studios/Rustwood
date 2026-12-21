use chrono::Utc;
use uuid::Uuid;

const MAX_DIAGNOSTIC_CHARS: usize = 512;
const MAX_ORIGINAL_HEADER_BYTES: usize = 64 * 1024;

pub fn build_failure_dsn(
    hostname: &str,
    sender: &str,
    recipient: &str,
    error: &str,
    original_message: &[u8],
) -> Vec<u8> {
    let boundary = format!("rustwood-dsn-{}", Uuid::new_v4().simple());
    let message_id = format!("<{}@{}>", Uuid::new_v4().simple(), hostname);
    let date = Utc::now().to_rfc2822();
    let diagnostic = sanitize_diagnostic(error);
    let original_headers = original_headers(original_message);

    let mut out = Vec::new();
    push_line(&mut out, &format!("From: MAILER-DAEMON@{hostname}"));
    push_line(&mut out, &format!("To: {sender}"));
    push_line(&mut out, "Subject: Delivery Status Notification (Failure)");
    push_line(&mut out, &format!("Date: {date}"));
    push_line(&mut out, &format!("Message-ID: {message_id}"));
    push_line(&mut out, "Auto-Submitted: auto-replied");
    push_line(&mut out, "MIME-Version: 1.0");
    push_line(
        &mut out,
        &format!(
            "Content-Type: multipart/report; report-type=delivery-status; boundary=\"{boundary}\""
        ),
    );
    push_line(&mut out, "");

    push_line(&mut out, &format!("--{boundary}"));
    push_line(&mut out, "Content-Type: text/plain; charset=utf-8");
    push_line(&mut out, "Content-Transfer-Encoding: 8bit");
    push_line(&mut out, "");
    push_line(
        &mut out,
        &format!("Rustwood could not deliver your message to {recipient}."),
    );
    push_line(&mut out, "");
    push_line(&mut out, &format!("Error: {diagnostic}"));
    push_line(&mut out, "");
    push_line(
        &mut out,
        "This is an automatically generated delivery status notification. Do not reply to it.",
    );
    push_line(&mut out, "");

    push_line(&mut out, &format!("--{boundary}"));
    push_line(&mut out, "Content-Type: message/delivery-status");
    push_line(&mut out, "");
    push_line(&mut out, &format!("Reporting-MTA: dns; {hostname}"));
    push_line(&mut out, &format!("Arrival-Date: {date}"));
    push_line(&mut out, "");
    push_line(&mut out, &format!("Final-Recipient: rfc822; {recipient}"));
    push_line(&mut out, "Action: failed");
    push_line(&mut out, "Status: 5.0.0");
    push_line(&mut out, &format!("Diagnostic-Code: smtp; {diagnostic}"));
    push_line(&mut out, "");

    push_line(&mut out, &format!("--{boundary}"));
    push_line(&mut out, "Content-Type: message/rfc822");
    push_line(&mut out, "");
    out.extend_from_slice(original_headers);
    if !original_headers.ends_with(b"\r\n") && !original_headers.ends_with(b"\n") {
        push_line(&mut out, "");
    }
    push_line(&mut out, "");
    push_line(&mut out, &format!("--{boundary}--"));
    push_line(&mut out, "");

    out
}

fn push_line(out: &mut Vec<u8>, line: &str) {
    out.extend_from_slice(line.as_bytes());
    out.extend_from_slice(b"\r\n");
}

fn sanitize_diagnostic(error: &str) -> String {
    let mut sanitized = String::new();
    for character in error.chars().take(MAX_DIAGNOSTIC_CHARS) {
        if character.is_whitespace() {
            if !sanitized.is_empty() && !sanitized.ends_with(' ') {
                sanitized.push(' ');
            }
        } else {
            sanitized.push(character);
        }
    }
    sanitized.trim().to_string()
}

fn original_headers(message: &[u8]) -> &[u8] {
    let end = message
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| index + 4)
        .or_else(|| {
            message
                .windows(2)
                .position(|window| window == b"\n\n")
                .map(|index| index + 2)
        })
        .unwrap_or(message.len());
    &message[..end.min(message.len()).min(MAX_ORIGINAL_HEADER_BYTES)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dsn_contains_report_and_original_headers() {
        let original = concat!(
            "From: sales@example.test\r\n",
            "To: missing@remote.test\r\n",
            "Subject: Original subject\r\n",
            "\r\n",
            "Original body that should not be echoed\r\n"
        );
        let dsn = build_failure_dsn(
            "mail.example.test",
            "sales@example.test",
            "missing@remote.test",
            "remote.test: 550 5.1.1 No such user\r\nsecond line",
            original.as_bytes(),
        );
        let text = String::from_utf8(dsn).unwrap();

        assert!(text.starts_with("From: MAILER-DAEMON@mail.example.test\r\n"));
        assert!(text.contains("To: sales@example.test\r\n"));
        assert!(text.contains("Subject: Delivery Status Notification (Failure)\r\n"));
        assert!(text.contains("Content-Type: multipart/report;"));
        assert!(text.contains("Final-Recipient: rfc822; missing@remote.test\r\n"));
        assert!(text.contains("Action: failed\r\n"));
        assert!(text.contains("Status: 5.0.0\r\n"));
        assert!(text.contains("remote.test: 550 5.1.1 No such user second line"));
        assert!(text.contains("Subject: Original subject\r\n"));
        assert!(!text.contains("Original body that should not be echoed"));
    }
}
