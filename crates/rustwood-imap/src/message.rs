use imap_types::{core::AString, fetch::Section};
use mail_parser::{
    Address, Attribute, HeaderName, Message as ParsedMessage, MessageParser, MessagePart,
    MimeHeaders, PartType,
};

use crate::protocol::{astring_to_string, push_imap_nstring, push_imap_string};

pub(crate) fn split_message(raw: &[u8]) -> (&[u8], &[u8]) {
    if let Some(index) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
        return (&raw[..index + 4], &raw[index + 4..]);
    }
    if let Some(index) = raw.windows(2).position(|window| window == b"\n\n") {
        return (&raw[..index + 2], &raw[index + 2..]);
    }
    (raw, &[])
}

pub(crate) fn raw_headers(raw: &[u8]) -> &[u8] {
    split_message(raw).0
}

pub(crate) fn raw_body(raw: &[u8]) -> &[u8] {
    split_message(raw).1
}

pub(crate) fn append_envelope(out: &mut Vec<u8>, raw: &[u8]) {
    match MessageParser::default().parse(raw) {
        Some(message) => append_envelope_message(out, &message),
        None => out.extend_from_slice(b"(NIL NIL NIL NIL NIL NIL NIL NIL NIL NIL)"),
    }
}

fn append_envelope_message(out: &mut Vec<u8>, message: &ParsedMessage<'_>) {
    let from = message.from();
    out.push(b'(');
    push_imap_nstring(out, message.header_raw(HeaderName::Date).map(str::trim));
    out.push(b' ');
    push_imap_nstring(out, message.subject());
    out.push(b' ');
    append_address_list(out, from);
    out.push(b' ');
    append_address_list(out, message.sender().or(from));
    out.push(b' ');
    append_address_list(out, message.reply_to().or(from));
    out.push(b' ');
    append_address_list(out, message.to());
    out.push(b' ');
    append_address_list(out, message.cc());
    out.push(b' ');
    append_address_list(out, message.bcc());
    out.push(b' ');
    push_imap_nstring(
        out,
        message.header_raw(HeaderName::InReplyTo).map(str::trim),
    );
    out.push(b' ');
    push_imap_nstring(
        out,
        message.header_raw(HeaderName::MessageId).map(str::trim),
    );
    out.push(b')');
}

fn append_address_list(out: &mut Vec<u8>, address: Option<&Address<'_>>) {
    let Some(address) = address else {
        out.extend_from_slice(b"NIL");
        return;
    };

    out.push(b'(');
    match address {
        Address::List(addresses) => {
            for address in addresses {
                append_address(out, address);
            }
        }
        Address::Group(groups) => {
            for group in groups {
                out.extend_from_slice(b"(NIL NIL ");
                push_imap_nstring(out, group.name.as_deref());
                out.extend_from_slice(b" NIL)");
                for address in &group.addresses {
                    append_address(out, address);
                }
                out.extend_from_slice(b"(NIL NIL NIL NIL)");
            }
        }
    }
    out.push(b')');
}

fn append_address(out: &mut Vec<u8>, address: &mail_parser::Addr<'_>) {
    out.push(b'(');
    push_imap_nstring(out, address.name.as_deref());
    out.extend_from_slice(b" NIL ");
    match address.address.as_deref() {
        Some(address) => match address.rsplit_once('@') {
            Some((mailbox, host)) => {
                push_imap_string(out, mailbox);
                out.push(b' ');
                push_imap_string(out, host);
            }
            None => {
                push_imap_string(out, address);
                out.extend_from_slice(b" NIL");
            }
        },
        None => out.extend_from_slice(b"NIL NIL"),
    }
    out.push(b')');
}

pub(crate) fn append_body_structure(out: &mut Vec<u8>, raw: &[u8], extended: bool) {
    match MessageParser::default().parse(raw) {
        Some(message) => {
            append_part_structure(out, raw, &message, message.root_part(), extended);
        }
        None => {
            out.extend_from_slice(b"(\"TEXT\" \"PLAIN\" (\"CHARSET\" \"UTF-8\") NIL NIL \"7BIT\" ");
            out.extend_from_slice(format!("{} 0)", raw.len()).as_bytes());
        }
    }
}

fn append_part_structure(
    out: &mut Vec<u8>,
    raw: &[u8],
    message: &ParsedMessage<'_>,
    part: &MessagePart<'_>,
    extended: bool,
) {
    match &part.body {
        PartType::Multipart(children) => {
            out.push(b'(');
            for child in children {
                append_part_structure(out, raw, message, &message.parts[*child as usize], extended);
            }
            let subtype = part
                .content_type()
                .and_then(|content_type| content_type.c_subtype.as_deref())
                .unwrap_or("MIXED")
                .to_ascii_uppercase();
            out.push(b' ');
            push_imap_string(out, &subtype);

            if extended {
                out.push(b' ');
                append_parameters(
                    out,
                    part.content_type()
                        .and_then(|value| value.attributes.as_deref()),
                    false,
                );
                out.push(b' ');
                append_disposition(out, part);
                out.extend_from_slice(b" NIL NIL");
            }

            out.push(b')');
        }
        PartType::Message(inner) => {
            let (media_type, subtype) = content_type_names(part, "MESSAGE", "RFC822");
            out.push(b'(');
            push_imap_string(out, &media_type);
            out.push(b' ');
            push_imap_string(out, &subtype);
            out.push(b' ');
            append_parameters(
                out,
                part.content_type()
                    .and_then(|value| value.attributes.as_deref()),
                false,
            );
            out.push(b' ');
            push_imap_nstring(out, part.content_id());
            out.push(b' ');
            push_imap_nstring(out, part.content_description());
            out.push(b' ');
            push_imap_string(out, &encoding(part));
            out.push(b' ');
            out.extend_from_slice(body_size(part).to_string().as_bytes());
            out.push(b' ');
            append_envelope_message(out, inner);
            out.push(b' ');
            append_part_structure(out, raw, inner, inner.root_part(), extended);
            out.push(b' ');
            out.extend_from_slice(body_lines(raw, part).to_string().as_bytes());
            append_extension(out, part, extended);
            out.push(b')');
        }
        _ => {
            let (default_type, default_subtype) = match &part.body {
                PartType::Text(_) => ("TEXT", "PLAIN"),
                PartType::Html(_) => ("TEXT", "HTML"),
                _ => ("APPLICATION", "OCTET-STREAM"),
            };
            let (media_type, subtype) = content_type_names(part, default_type, default_subtype);
            let is_text = matches!(part.body, PartType::Text(_) | PartType::Html(_));

            out.push(b'(');
            push_imap_string(out, &media_type);
            out.push(b' ');
            push_imap_string(out, &subtype);
            out.push(b' ');
            append_parameters(
                out,
                part.content_type()
                    .and_then(|value| value.attributes.as_deref()),
                is_text,
            );
            out.push(b' ');
            push_imap_nstring(out, part.content_id());
            out.push(b' ');
            push_imap_nstring(out, part.content_description());
            out.push(b' ');
            push_imap_string(out, &encoding(part));
            out.push(b' ');
            out.extend_from_slice(body_size(part).to_string().as_bytes());
            if is_text {
                out.push(b' ');
                out.extend_from_slice(body_lines(raw, part).to_string().as_bytes());
            }
            append_extension(out, part, extended);
            out.push(b')');
        }
    }
}

fn append_extension(out: &mut Vec<u8>, part: &MessagePart<'_>, extended: bool) {
    if !extended {
        return;
    }

    out.extend_from_slice(b" NIL ");
    append_disposition(out, part);
    out.extend_from_slice(b" NIL NIL");
}

fn content_type_names(
    part: &MessagePart<'_>,
    default_type: &str,
    default_subtype: &str,
) -> (String, String) {
    let Some(content_type) = part.content_type() else {
        return (default_type.to_string(), default_subtype.to_string());
    };

    (
        content_type.c_type.as_ref().to_ascii_uppercase(),
        content_type
            .c_subtype
            .as_deref()
            .unwrap_or(default_subtype)
            .to_ascii_uppercase(),
    )
}

fn encoding(part: &MessagePart<'_>) -> String {
    part.content_transfer_encoding()
        .map(|value| value.to_ascii_uppercase())
        .unwrap_or_else(|| "7BIT".to_string())
}

fn append_parameters(
    out: &mut Vec<u8>,
    attributes: Option<&[Attribute<'_>]>,
    ensure_charset: bool,
) {
    let mut parameters: Vec<(String, String)> = attributes
        .map(|attributes| {
            attributes
                .iter()
                .map(|attribute| {
                    (
                        attribute.name.as_ref().to_ascii_uppercase(),
                        attribute.value.to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();

    if ensure_charset && !parameters.iter().any(|(name, _)| name == "CHARSET") {
        parameters.push(("CHARSET".to_string(), "UTF-8".to_string()));
    }

    if parameters.is_empty() {
        out.extend_from_slice(b"NIL");
        return;
    }

    out.push(b'(');
    for (index, (name, value)) in parameters.iter().enumerate() {
        if index > 0 {
            out.push(b' ');
        }
        push_imap_string(out, name);
        out.push(b' ');
        push_imap_string(out, value);
    }
    out.push(b')');
}

fn append_disposition(out: &mut Vec<u8>, part: &MessagePart<'_>) {
    match part.content_disposition() {
        Some(disposition) => {
            out.push(b'(');
            push_imap_string(out, &disposition.c_type.to_ascii_lowercase());
            out.push(b' ');
            append_parameters(out, disposition.attributes.as_deref(), false);
            out.push(b')');
        }
        None => out.extend_from_slice(b"NIL"),
    }
}

fn body_size(part: &MessagePart<'_>) -> u32 {
    part.offset_end.saturating_sub(part.offset_body)
}

fn body_lines(raw: &[u8], part: &MessagePart<'_>) -> u32 {
    let body = &raw[part.offset_body as usize..part.offset_end as usize];
    let newlines = body.iter().filter(|byte| **byte == b'\n').count();
    let trailing = usize::from(!body.is_empty() && !body.ends_with(b"\n"));
    (newlines + trailing).min(u32::MAX as usize) as u32
}

pub(crate) fn section_data(
    raw: &[u8],
    parsed: Option<&ParsedMessage<'_>>,
    section: &Section<'_>,
) -> Option<Vec<u8>> {
    match section {
        Section::Part(part) => {
            let part = find_part(parsed?, part)?;
            Some(part_body(raw, part).to_vec())
        }
        Section::Header(part) => match part {
            None => Some(raw_headers(raw).to_vec()),
            Some(part) => {
                let part = find_part(parsed?, part)?;
                Some(raw_headers(part_body(raw, part)).to_vec())
            }
        },
        Section::HeaderFields(part, fields) => {
            header_fields(raw, parsed, part.as_ref(), fields, true)
        }
        Section::HeaderFieldsNot(part, fields) => {
            header_fields(raw, parsed, part.as_ref(), fields, false)
        }
        Section::Text(part) => {
            let bytes = match part {
                None => raw,
                Some(part) => {
                    let part = find_part(parsed?, part)?;
                    part_body(raw, part)
                }
            };
            Some(raw_body(bytes).to_vec())
        }
        Section::Mime(part) => {
            let part = find_part(parsed?, part)?;
            Some(part_header(raw, part).to_vec())
        }
    }
}

fn header_fields(
    raw: &[u8],
    parsed: Option<&ParsedMessage<'_>>,
    part: Option<&imap_types::fetch::Part>,
    fields: &imap_types::core::Vec1<AString<'_>>,
    include: bool,
) -> Option<Vec<u8>> {
    let field_names: Option<Vec<String>> = fields
        .as_ref()
        .iter()
        .map(|field| {
            astring_to_string(field)
                .ok()
                .map(|field| field.to_ascii_lowercase())
        })
        .collect();
    let field_names = field_names?;

    let bytes = match part {
        None => raw,
        Some(part) => {
            let part = find_part(parsed?, part)?;
            part_body(raw, part)
        }
    };

    Some(filter_header_bytes(
        raw_headers(bytes),
        &field_names,
        include,
    ))
}

fn filter_header_bytes(header_bytes: &[u8], field_names: &[String], include: bool) -> Vec<u8> {
    let mut entries: Vec<Vec<u8>> = Vec::new();
    let mut current: Vec<u8> = Vec::new();

    for line in header_bytes.split_inclusive(|byte| *byte == b'\n') {
        let is_blank = line == b"\r\n" || line == b"\n";
        if is_blank {
            break;
        }

        let continuation = line.starts_with(b" ") || line.starts_with(b"\t");
        if continuation {
            if !current.is_empty() {
                current.extend_from_slice(line);
            }
        } else {
            if !current.is_empty() {
                entries.push(std::mem::take(&mut current));
            }
            current.extend_from_slice(line);
        }
    }
    if !current.is_empty() {
        entries.push(current);
    }

    let mut filtered = Vec::new();
    for entry in entries {
        let name = entry
            .split(|byte| *byte == b':')
            .next()
            .map(|name| String::from_utf8_lossy(name).trim().to_ascii_lowercase())
            .unwrap_or_default();
        let matches = field_names.iter().any(|field| field == &name);
        if matches == include {
            filtered.extend_from_slice(&entry);
        }
    }
    filtered.extend_from_slice(b"\r\n");
    filtered
}

fn find_part<'a>(
    message: &'a ParsedMessage<'a>,
    part: &imap_types::fetch::Part,
) -> Option<&'a MessagePart<'a>> {
    let path: Vec<u32> = part.0.as_ref().iter().map(|value| value.get()).collect();
    find_part_in(message, &path)
}

fn find_part_in<'a>(message: &'a ParsedMessage<'a>, path: &[u32]) -> Option<&'a MessagePart<'a>> {
    let first = *path.first()?;
    let root = message.root_part();

    match &root.body {
        PartType::Multipart(_) => {
            let child = resolve_child(message, root, first)?;
            if path.len() == 1 {
                Some(child)
            } else {
                find_below(message, child, &path[1..])
            }
        }
        PartType::Message(inner) => find_part_in(inner, path),
        _ if path == [1] => Some(root),
        _ => None,
    }
}

fn find_below<'a>(
    message: &'a ParsedMessage<'a>,
    node: &'a MessagePart<'a>,
    path: &[u32],
) -> Option<&'a MessagePart<'a>> {
    if path.is_empty() {
        return Some(node);
    }

    match &node.body {
        PartType::Multipart(_) => {
            let child = resolve_child(message, node, path[0])?;
            if path.len() == 1 {
                Some(child)
            } else {
                find_below(message, child, &path[1..])
            }
        }
        PartType::Message(inner) => find_part_in(inner, path),
        _ => None,
    }
}

fn resolve_child<'a>(
    message: &'a ParsedMessage<'a>,
    parent: &'a MessagePart<'a>,
    number: u32,
) -> Option<&'a MessagePart<'a>> {
    let PartType::Multipart(children) = &parent.body else {
        return None;
    };
    let index = (number as usize).checked_sub(1)?;
    let child_id = *children.get(index)?;
    message.parts.get(child_id as usize)
}

fn part_body<'a>(raw: &'a [u8], part: &'a MessagePart<'_>) -> &'a [u8] {
    &raw[part.offset_body as usize..part.offset_end as usize]
}

fn part_header<'a>(raw: &'a [u8], part: &'a MessagePart<'_>) -> &'a [u8] {
    &raw[part.offset_header as usize..part.offset_body as usize]
}

pub(crate) fn searchable_text(raw: &[u8], parsed: Option<&ParsedMessage<'_>>) -> String {
    let mut text = String::from_utf8_lossy(raw).into_owned();
    if let Some(message) = parsed {
        if let Some(subject) = message.subject() {
            text.push('\n');
            text.push_str(subject);
        }
        for position in 0..message.text_body.len() {
            if let Some(body) = message.body_text(position) {
                text.push('\n');
                text.push_str(&body);
            }
        }
        for position in 0..message.html_body.len() {
            if let Some(body) = message.body_html(position) {
                text.push('\n');
                text.push_str(&body);
            }
        }
    }
    text
}

pub(crate) fn searchable_body(raw: &[u8], parsed: Option<&ParsedMessage<'_>>) -> String {
    let mut text = String::from_utf8_lossy(raw_body(raw)).into_owned();
    if let Some(message) = parsed {
        for position in 0..message.text_body.len() {
            if let Some(body) = message.body_text(position) {
                text.push('\n');
                text.push_str(&body);
            }
        }
        for position in 0..message.html_body.len() {
            if let Some(body) = message.body_html(position) {
                text.push('\n');
                text.push_str(&body);
            }
        }
    }
    text
}
