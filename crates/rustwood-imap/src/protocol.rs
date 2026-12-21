use std::collections::BTreeSet;

use chrono::DateTime;
use imap_types::{
    core::{AString, IString},
    flag::Flag,
    mailbox::{ListMailbox, Mailbox},
    sequence::{SeqOrUid, Sequence, SequenceSet},
};
use rustwood_core::models::Folder;

pub(crate) fn astring_to_string(value: &AString<'_>) -> Result<String, &'static str> {
    String::from_utf8(value.as_ref().to_vec()).map_err(|_| "mailbox name must be valid UTF-8")
}

pub(crate) fn mailbox_name(value: &Mailbox<'_>) -> Result<String, &'static str> {
    match value {
        Mailbox::Inbox => Ok("INBOX".to_string()),
        Mailbox::Other(other) => astring_to_string(other.inner()),
    }
}

pub(crate) fn list_mailbox_pattern(value: &ListMailbox<'_>) -> Result<String, &'static str> {
    match value {
        ListMailbox::Token(token) => bytes_to_string(token.as_ref()),
        ListMailbox::String(string) => bytes_to_string(string.as_ref()),
    }
}

fn bytes_to_string(bytes: &[u8]) -> Result<String, &'static str> {
    String::from_utf8(bytes.to_vec()).map_err(|_| "mailbox name must be valid UTF-8")
}

pub(crate) fn flag_to_stored(flag: &Flag<'_>) -> Result<String, ()> {
    let value = flag.to_string();
    if value.starts_with('\\')
        && !matches!(
            value.to_ascii_lowercase().as_str(),
            "\\seen" | "\\answered" | "\\flagged" | "\\deleted" | "\\draft"
        )
    {
        return Err(());
    }

    Ok(value)
}

pub(crate) fn special_use_attribute(folder: &Folder) -> Option<&'static str> {
    match folder.special_use.as_deref() {
        Some("sent") => Some("\\Sent"),
        Some("drafts") => Some("\\Drafts"),
        Some("archive") => Some("\\Archive"),
        Some("junk") => Some("\\Junk"),
        Some("trash") => Some("\\Trash"),
        _ => None,
    }
}

pub(crate) fn sequence_set_values(sequence_set: &SequenceSet, max_value: u32) -> Vec<u32> {
    if max_value == 0 {
        return Vec::new();
    }

    let resolve = |value: &SeqOrUid| match value {
        SeqOrUid::Value(value) => value.get(),
        SeqOrUid::Asterisk => max_value,
    };

    let mut values = BTreeSet::new();
    for sequence in sequence_set.0.as_ref() {
        match sequence {
            Sequence::Single(value) => {
                let value = resolve(value);
                if value >= 1 && value <= max_value {
                    values.insert(value);
                }
            }
            Sequence::Range(start, end) => {
                let start = resolve(start);
                let end = resolve(end);
                let (start, end) = if start <= end {
                    (start, end)
                } else {
                    (end, start)
                };
                let start = start.max(1);
                let end = end.min(max_value);
                for value in start..=end {
                    values.insert(value);
                }
            }
        }
    }

    values.into_iter().collect()
}

pub(crate) fn format_uid_set(uids: &[i64]) -> String {
    let mut uids = uids.to_vec();
    uids.sort_unstable();
    uids.dedup();

    let mut parts = Vec::new();
    let mut index = 0;
    while index < uids.len() {
        let start = uids[index];
        let mut end = start;
        while index + 1 < uids.len() && uids[index + 1] == end + 1 {
            index += 1;
            end = uids[index];
        }
        if start == end {
            parts.push(start.to_string());
        } else {
            parts.push(format!("{start}:{end}"));
        }
        index += 1;
    }

    parts.join(",")
}

pub(crate) fn matches_mailbox_pattern(name: &str, pattern: &str) -> bool {
    let case_insensitive = name.eq_ignore_ascii_case("INBOX");
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();

    let pattern_len = pattern.len();
    let name_len = name.len();
    let mut table = vec![vec![false; name_len + 1]; pattern_len + 1];
    table[pattern_len][name_len] = true;

    for pattern_index in (0..pattern_len).rev() {
        for name_index in (0..=name_len).rev() {
            table[pattern_index][name_index] = match pattern[pattern_index] {
                '*' => {
                    table[pattern_index + 1][name_index]
                        || (name_index < name_len && table[pattern_index][name_index + 1])
                }
                '%' => {
                    table[pattern_index + 1][name_index]
                        || (name_index < name_len
                            && name[name_index] != '/'
                            && table[pattern_index][name_index + 1])
                }
                character => {
                    name_index < name_len
                        && if case_insensitive {
                            character.eq_ignore_ascii_case(&name[name_index])
                        } else {
                            character == name[name_index]
                        }
                        && table[pattern_index + 1][name_index + 1]
                }
            };
        }
    }

    table[0][0]
}

pub(crate) fn format_internal_date(value: &str) -> String {
    DateTime::parse_from_rfc3339(value)
        .map(|date| date.format("%d-%b-%Y %H:%M:%S %z").to_string())
        .unwrap_or_else(|_| "01-Jan-1970 00:00:00 +0000".to_string())
}

#[allow(dead_code)]
pub(crate) fn string_to_bytes(value: &IString<'_>) -> Vec<u8> {
    value.as_ref().to_vec()
}

pub(crate) fn push_imap_string(out: &mut Vec<u8>, value: &str) {
    if value
        .bytes()
        .all(|byte| byte.is_ascii() && byte != b'\r' && byte != b'\n')
    {
        out.push(b'"');
        for byte in value.bytes() {
            if byte == b'"' || byte == b'\\' {
                out.push(b'\\');
            }
            out.push(byte);
        }
        out.push(b'"');
    } else {
        out.extend_from_slice(format!("{{{}}}\r\n", value.len()).as_bytes());
        out.extend_from_slice(value.as_bytes());
    }
}

pub(crate) fn push_imap_nstring(out: &mut Vec<u8>, value: Option<&str>) {
    match value {
        Some(value) => push_imap_string(out, value),
        None => out.extend_from_slice(b"NIL"),
    }
}

#[allow(dead_code)]
pub(crate) fn push_imap_literal(out: &mut Vec<u8>, value: &[u8]) {
    out.extend_from_slice(format!("{{{}}}\r\n", value.len()).as_bytes());
    out.extend_from_slice(value);
}
