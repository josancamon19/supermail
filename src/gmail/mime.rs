//! The UI only receives an allowlisted fragment or literal text. It never loads
//! email HTML as a page, even for the offline preview.
pub use super::html::clean_html;
use crate::model::*;
use anyhow::{Context, Result, ensure};
use base64::{
    Engine,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use email_address::EmailAddress;
use mail_builder::{MessageBuilder, headers::address::Address as OutAddress};
use mail_parser::{Address, MessageParser, decoders::html::html_to_text};
use serde_json::Value;
pub fn unbase64(s: &str) -> Result<Vec<u8>> {
    Ok(if s.ends_with('=') {
        URL_SAFE.decode(s)?
    } else {
        URL_SAFE_NO_PAD.decode(s)?
    })
}

pub fn str_field<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

pub fn number(v: &Value) -> u64 {
    v.as_u64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0)
}

pub fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn header<'a>(part: &'a Value, name: &str) -> &'a str {
    array(&part["headers"])
        .iter()
        .find(|h| str_field(h, "name").eq_ignore_ascii_case(name))
        .map(|h| str_field(h, "value"))
        .unwrap_or_default()
}

fn addresses(list: Option<&Address<'_>>) -> String {
    list.into_iter()
        .flat_map(|a| a.iter())
        .filter_map(|a| a.address())
        .filter(|s| !s.contains(['\r', '\n', ',', ';']))
        .collect::<Vec<_>>()
        .join(", ")
}

fn unfolded(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_envelope(part: &Value, m: &mut Message) {
    let mut raw = String::new();
    for key in [
        "From",
        "To",
        "Cc",
        "Bcc",
        "Reply-To",
        "Subject",
        "Message-ID",
        "References",
        "In-Reply-To",
        "Date",
    ] {
        let value = header(part, key);
        if !value.is_empty() {
            raw.push_str(&format!("{key}: {}\r\n", unfolded(value)));
        }
    }
    raw.push_str("\r\n");
    let Some(h) = MessageParser::default().parse_headers(raw.as_bytes()) else {
        return;
    };
    if let Some(sender) = h.from().and_then(|a| a.first()) {
        m.from = sender.address().unwrap_or_default().to_string();
        m.name = sender.name().map(unfolded).unwrap_or_default();
    }
    if m.from.is_empty() {
        m.from = unfolded(header(part, "From"));
    }
    if m.name.is_empty() {
        m.name = m.from.clone();
    }
    m.to = addresses(h.to());
    m.cc = addresses(h.cc());
    m.bcc = addresses(h.bcc());
    m.reply_to = addresses(h.reply_to());
    m.subject = h.subject().map(unfolded).unwrap_or_default();
    m.rfc_id = h.message_id().unwrap_or_default().to_string();
    m.references = h
        .references()
        .as_text_list()
        .unwrap_or_default()
        .iter()
        .map(|s| s.to_string())
        .collect();
    if let Some(id) = h.in_reply_to().as_text() {
        if m.references.last().is_none_or(|last| last != id) {
            m.references.push(id.to_owned());
        }
    }
    if m.date == 0 {
        m.date = h.date().map(|d| d.to_timestamp() * 1000).unwrap_or(0);
    }
}

fn report_header<'a>(block: &'a str, key: &str) -> Option<&'a str> {
    block.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case(key).then_some(value.trim())
    })
}

fn report_body(part: &Value) -> String {
    let body = &part["body"];
    if let Some(text) = body["content"].as_str() {
        return text.to_owned();
    }
    let Some(bytes) = body["data"].as_str().and_then(|s| unbase64(s).ok()) else {
        return String::new();
    };
    String::from_utf8_lossy(&bytes[..bytes.len().min(128 * 1024)]).into_owned()
}

// Index explicit delivery and disposition reports, even if Gmail put them
// in a different thread. Never guess an association from a subject line.
fn reports(part: &Value, m: &mut Message) {
    let auto = header(part, "Auto-Submitted")
        .split(';')
        .next()
        .unwrap_or("")
        .trim();
    m.automatic = (!auto.is_empty() && !auto.eq_ignore_ascii_case("no"))
        || m.from.to_ascii_lowercase().starts_with("mailer-daemon@");
    let kind = |p: &Value| {
        str_field(p, "mimeType")
            .split(';')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    let failed = header(part, "X-Failed-Recipients");
    let children = array(&part["parts"]);
    if failed.is_empty()
        && !kind(part).contains("report")
        && !children.iter().any(|c| {
            matches!(
                kind(c).as_str(),
                "message/delivery-status" | "message/disposition-notification"
            )
        })
    {
        return;
    }
    let trim_id = |v: &str| v.trim().trim_matches(['<', '>']).to_string();
    let mut fallback = trim_id(header(part, "Original-Message-ID"));
    if let Some(original) = children
        .iter()
        .find(|p| matches!(kind(p).as_str(), "message/rfc822" | "text/rfc822-headers"))
    {
        let bytes = report_body(original).replace("\r\n", "\n");
        let head = bytes.split("\n\n").next().unwrap_or_default();
        let msg_id = report_header(head, "Message-ID")
            .unwrap_or_else(|| header(&original["parts"][0], "Message-ID"));
        if valid_ref(&trim_id(msg_id)) {
            fallback = trim_id(msg_id);
        }
    }
    if fallback.is_empty() {
        fallback = m.references.last().cloned().unwrap_or_default();
    }
    for child in children {
        let mime = kind(child);
        if !matches!(
            mime.as_str(),
            "message/delivery-status" | "message/disposition-notification"
        ) {
            continue;
        }
        m.automatic = true;
        let text = report_body(child).replace("\r\n", "\n");
        let origin = report_header(&text, "Original-Message-ID")
            .map(trim_id)
            .unwrap_or_else(|| fallback.clone());
        if !valid_ref(&origin) {
            continue;
        }
        for block in text.split("\n\n").take(256) {
            let disposition = report_header(block, "Disposition")
                .unwrap_or_default()
                .to_ascii_lowercase();
            let action = report_header(block, "Action")
                .unwrap_or_default()
                .to_ascii_lowercase();
            let status = match action.as_str() {
                "failed" => "bounce",
                "delayed" => "delayed",
                "delivered" => "delivered",
                "relayed" => "relayed",
                "expanded" => "expanded",
                _ => match disposition
                    .split_once(';')
                    .and_then(|(_, d)| d.trim().split('/').next())
                {
                    Some("displayed") => "receipt",
                    Some("deleted") => "deleted",
                    _ => continue,
                },
            };
            let recipient = report_header(block, "Final-Recipient")
                .and_then(|s| s.split_once(';'))
                .map(|(_, s)| s.trim())
                .unwrap_or(&m.from);
            let code = report_header(block, "Status")
                .filter(|s| s.len() <= 12 && s.bytes().all(|c| c == b'.' || c.is_ascii_digit()))
                .unwrap_or_default();
            m.reports.push(DeliveryReport {
                origin: origin.clone(),
                kind: status.into(),
                recipient: recipient.chars().take(320).collect(),
                code: code.into(),
            });
        }
    }
    if m.reports.is_empty() && !failed.is_empty() && valid_ref(&fallback) {
        m.automatic = true;
        for addr in failed.split(',').take(256) {
            m.reports.push(DeliveryReport {
                origin: fallback.clone(),
                kind: "bounce".into(),
                recipient: addr.trim().chars().take(320).collect(),
                ..Default::default()
            });
        }
    }
}

fn decoded_text(part: &Value, bytes: &[u8]) -> String {
    let charset = header(part, "Content-Type")
        .split(';')
        .filter_map(|s| s.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("charset"))
        .and_then(|(_, v)| {
            encoding_rs::Encoding::for_label(v.trim().trim_matches(['"', '\'']).as_bytes())
        })
        .unwrap_or(encoding_rs::UTF_8);
    charset.decode(bytes).0.into_owned()
}

pub fn safe_mime(s: &str) -> String {
    if s.split('/').count() == 2
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/.+_-".contains(&c))
    {
        s.to_lowercase()
    } else {
        "application/octet-stream".into()
    }
}

fn parts(part: &Value, m: &mut Message, depth: usize) {
    if depth > 32 {
        m.partial = true;
        return;
    }
    let mime = str_field(part, "mimeType")
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let name = str_field(part, "filename");
    if matches!(
        mime.as_str(),
        "text/calendar" | "application/ics" | "application/icalendar" | "application/calendar+json"
    ) || name.to_ascii_lowercase().ends_with(".ics")
    {
        m.calendar_part = true;
    }
    let body = &part["body"];
    let attachment_id = str_field(body, "attachmentId");
    let children = array(&part["parts"]);
    if !children.is_empty() && name.is_empty() {
        for part in children {
            parts(part, m, depth + 1);
        }
        return;
    }
    let decoded = body["data"].as_str().and_then(|s| unbase64(s).ok());
    let attachment = !name.is_empty()
        || !attachment_id.is_empty()
        || header(part, "Content-Disposition")
            .to_ascii_lowercase()
            .starts_with("attachment")
        || !(matches!(mime.as_str(), "text/plain" | "text/html" | ""));
    if attachment {
        let data = decoded.or_else(|| body["content"].as_str().map(|s| s.as_bytes().to_vec()));
        if !attachment_id.is_empty() || data.is_some() {
            let is_remote = data.is_none();
            m.attachments.push(Attachment {
                id: if is_remote {
                    attachment_id.to_string()
                } else {
                    random_id()
                },
                name: if name.is_empty() {
                    "attachment".into()
                } else {
                    name.replace(['\r', '\n', '\0'], "_")
                },
                mime: safe_mime(&mime),
                content_id: header(part, "Content-ID")
                    .trim()
                    .trim_matches(['<', '>'])
                    .to_owned(),
                size: data
                    .as_ref()
                    .map(Vec::len)
                    .unwrap_or(number(&body["size"]) as usize),
                message_id: if is_remote {
                    m.id.clone()
                } else {
                    String::new()
                },
                data,
            });
        }
    } else {
        let data = match (body["content"].as_str(), decoded) {
            (Some(s), _) => s.to_owned(),
            (_, Some(bytes)) => decoded_text(part, &bytes),
            _ => {
                if number(&body["size"]) > 0 {
                    m.partial = true;
                }
                return;
            }
        };
        if mime == "text/html" {
            if !m.html.is_empty() {
                m.html.push_str("<br>");
            }
            m.html.push_str(&clean_html(&data));
            m.formatted = true;
        } else {
            if !m.text.is_empty() {
                m.text.push('\n');
            }
            m.text.push_str(&data.replace("\r\n", "\n"));
        }
    }
}

pub fn parse_message(raw: &Value) -> Result<Message> {
    let mut m = Message {
        id: str_field(raw, "id").to_owned(),
        date: number(&raw["internalDate"]) as i64,
        labels: array(&raw["labelIds"])
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect(),
        snippet: unfolded(&html_escape::decode_html_entities(str_field(
            raw, "snippet",
        ))),
        ..Message::default()
    };
    ensure!(!m.id.is_empty(), "Gmail message is missing an ID");
    parse_envelope(&raw["payload"], &mut m);
    parts(&raw["payload"], &mut m, 0);
    reports(&raw["payload"], &mut m);
    // Viewing a copy in our own Sent folder must not trigger tracked links.
    if m.labels.contains("SENT")
        && header(&raw["payload"], "X-Supermail-Activity") == "1"
        && !m.text.is_empty()
    {
        let (text, links) = super::draft_links::extract(&m.text, &m.html, true);
        m.html = Draft {
            text,
            links,
            ..Default::default()
        }
        .direct_html()?;
        m.formatted = true;
    }
    if m.text.trim().is_empty() && !m.html.is_empty() {
        m.text = html_to_text(&m.html);
    }
    if m.text.trim().is_empty()
        && m.html.is_empty()
        && m.attachments.is_empty()
        && !m.snippet.is_empty()
    {
        m.partial = true;
        m.text = m.snippet.clone();
    }
    if m.snippet.is_empty() {
        m.snippet = unfolded(&m.text).chars().take(250).collect();
    }
    Ok(m)
}

pub fn parse_thread(raw: &Value) -> Result<Conversation> {
    let mut t = Conversation {
        id: str_field(raw, "id").to_owned(),
        history: number(&raw["historyId"]),
        ..Conversation::default()
    };
    ensure!(!t.id.is_empty(), "Gmail thread is missing an ID");
    for message in array(&raw["messages"]) {
        // Ordinary drafts live in the draft store. Gmail can also return a
        // draft explicitly in INBOX, even when every prior reply is archived.
        // Keep that message in the reader with its unsent marker.
        let labels = array(&message["labelIds"]);
        if labels.iter().any(|s| s == "DRAFT") && !labels.iter().any(|s| s == "INBOX") {
            continue;
        }
        t.messages.push(parse_message(message)?);
    }
    t.normalize();
    Ok(t)
}

pub fn parse_draft(raw: &Value) -> Result<Draft> {
    let m = parse_message(&raw["message"])?;
    let (text, links) = if m.html.contains("<a ") {
        super::draft_links::extract(&m.text, &m.html, false)
    } else {
        (m.text, Vec::new())
    };
    let reply = m.references.last().cloned().unwrap_or_default();
    let tid = if reply.is_empty() {
        String::new()
    } else {
        str_field(&raw["message"], "threadId").to_string()
    };
    Ok(Draft {
        id: format!("gmail-{}", str_field(raw, "id")),
        thread_id: tid,
        in_reply_to: reply,
        references: m.references,
        to: m.to,
        cc: m.cc,
        bcc: m.bcc,
        subject: m.subject,
        text,
        links,
        attachments: m.attachments,
        ..Default::default()
    })
}

fn recipients(raw: &str) -> Result<Vec<OutAddress<'static>>> {
    if raw.trim().is_empty() {
        return Ok(vec![]);
    }
    // Accept comma or semicolon separated mailboxes, preserving quoted display names.
    let mut quoted = false;
    let mut escaped = false;
    let mut parts = vec![];
    let mut start = 0;
    for (i, c) in raw.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ',' | ';' if !quoted => {
                parts.push(raw[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    ensure!(!quoted, "Finish the quoted recipient name");
    parts.push(raw[start..].trim());
    let mut result = Vec::new();
    for item in parts.into_iter().filter(|s| !s.is_empty()) {
        let (name, address) = if let Some((name, rest)) = item.rsplit_once('<') {
            let name = name.trim().trim_matches('"').trim();
            ensure!(!name.contains(['<', '>']), "Check the recipient list");
            (
                (!name.is_empty()).then(|| name.to_string()),
                rest.strip_suffix('>')
                    .context("Check the recipient address")?
                    .trim(),
            )
        } else {
            (None, item)
        };
        ensure!(
            EmailAddress::is_valid(address) && !address.contains(['<', '>', ' ']),
            "Check the recipient address"
        );
        result.push(OutAddress::new_address(name, address.to_string()));
    }
    ensure!(!result.is_empty(), "Check the recipient list");
    Ok(result)
}

pub fn check_recipients(d: &Draft) -> Result<()> {
    d.validate()?;
    let total = recipients(&d.to)?.len() + recipients(&d.cc)?.len() + recipients(&d.bcc)?.len();
    ensure!((1..=500).contains(&total), "Add a recipient before sending");
    Ok(())
}

fn valid_ref(s: &str) -> bool {
    s.len() <= 998
        && s.contains('@')
        && s.bytes()
            .all(|c| c.is_ascii_graphic() && !b"<>".contains(&c))
}

pub fn build_mime(d: &Draft, account: &Account, html: Option<&str>) -> Result<String> {
    d.validate()?;
    ensure!(
        EmailAddress::is_valid(&account.email),
        "Invalid sending address"
    );
    let mut builder = MessageBuilder::new()
        .from(account.email.clone())
        .message_id(format!("{}@supermail.local", d.id))
        .subject(d.subject.as_str())
        .text_body(d.plain_body()?.into_owned());
    if let Some(html) = html {
        if d.track && d.request_receipt {
            builder = builder.header(
                "Disposition-Notification-To",
                OutAddress::new_address(None::<String>, account.email.clone()),
            );
        }
        builder = builder
            .header(
                "X-Supermail-Activity",
                mail_builder::headers::raw::Raw::new("1"),
            )
            .html_body(html.to_owned());
    } else if !d.links.is_empty() {
        builder = builder.html_body(d.direct_html()?);
    }
    if !d.to.trim().is_empty() {
        builder = builder.to(recipients(&d.to)?);
    }
    if !d.cc.trim().is_empty() {
        builder = builder.cc(recipients(&d.cc)?);
    }
    if !d.bcc.trim().is_empty() {
        builder = builder.bcc(recipients(&d.bcc)?);
    }
    if valid_ref(&d.in_reply_to) {
        let mut refs: Vec<&str> = d
            .references
            .iter()
            .map(String::as_str)
            .filter(|s| valid_ref(s))
            .collect();
        if refs.last().copied() != Some(d.in_reply_to.as_str()) {
            refs.push(&d.in_reply_to);
        }
        builder = builder.in_reply_to(d.in_reply_to.as_str()).references(refs);
    }
    for a in &d.attachments {
        let data = a
            .data
            .as_deref()
            .context("An attachment is unavailable. Remove or reattach it.")?;
        ensure!(data.len() == a.size, "Attachment size changed");
        builder = builder.attachment(a.mime.as_str(), a.name.as_str(), data);
    }
    let bytes = builder.write_to_vec()?;
    ensure!(
        bytes.len() <= 35 * 1024 * 1024,
        "The encoded message is too large for Gmail"
    );
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn decodes_headers_multipart_and_tracking_free_html() {
        let t=parse_thread(&json!({"id":"1","historyId":"42","messages":[{
            "id":"2","internalDate":"1000","labelIds":["INBOX","UNREAD"],"payload":{
                "headers":[{"name":"From","value":"\"Doe, Ana\" <ana@example.com>"},
                  {"name":"Subject","value":"=?UTF-8?B?Y2Fmw6k=?="},
                  {"name":"Message-ID","value":"<id@ex.com>"}],
                "parts":[{"mimeType":"multipart/alternative","parts":[
                  {"mimeType":"text/plain","body":{"data":"SGVsbG8="}},
                  {"mimeType":"text/html","body":{"content":"<style>p {}</style><p onclick='x'>Hey <a href='https://example.org'>link</a></p><script>leak()</script><img src='https://track'><a href='javascript:leak()'>no</a>"}}
                ]},{"mimeType":"application/pdf","filename":"test.pdf","body":{"attachmentId":"abc","size":42}}]
            }}]})).unwrap();
        let m = &t.messages[0];
        assert_eq!(
            (&*m.name, &*m.from, &*m.subject, &*m.text, &*m.rfc_id),
            ("Doe, Ana", "ana@example.com", "café", "Hello", "id@ex.com")
        );
        assert!(m.html.contains("https://example.org"));
        for bad in [
            "img",
            "track",
            "onclick",
            "javascript",
            "script",
            "style",
            "leak",
        ] {
            assert!(!m.html.contains(bad));
        }
        assert_eq!(m.attachments[0].id, "abc");
        assert!(t.labels.contains("UNREAD"));
    }
    #[test]
    fn outgoing_multipart_round_trip() {
        let d = Draft {
            id: random_id(),
            to: "\"B, Ana\" <ana@example.com>, bob@example.org".into(),
            cc: "cc@example.com".into(),
            bcc: "blind@example.com".into(),
            subject: "Re: Résumé 🚀".into(),
            text: "Testing\n✓".into(),
            in_reply_to: "abcd@example.org".into(),
            attachments: vec![Attachment {
                name: "report.txt".into(),
                mime: "text/plain".into(),
                size: 3,
                data: Some(b"abc".to_vec()),
                ..Default::default()
            }],
            ..Default::default()
        };
        check_recipients(&d).unwrap();
        let bytes = unbase64(&build_mime(&d, &Account::demo(), None).unwrap()).unwrap();
        let m = MessageParser::default().parse(&bytes).unwrap();
        assert_eq!(m.subject(), Some(d.subject.as_str()));
        assert_eq!(m.to().unwrap().iter().count(), 2);
        assert_eq!(
            m.bcc().unwrap().first().unwrap().address(),
            Some("blind@example.com")
        );
        assert_eq!(m.in_reply_to().as_text(), Some("abcd@example.org"));
        assert_eq!(m.attachment(0).unwrap().contents(), b"abc");
    }
    #[test]
    fn labelled_link_round_trips_through_gmail_and_both_mime_parts() -> Result<()> {
        let d = Draft {
            id: random_id(),
            to: "reader@example.org".into(),
            text: "📎 Read A & B\n<details>".into(),
            links: vec![DraftLink {
                start: 10,
                end: 15,
                url: "https://example.org/a?b=1&x=2#note".into(),
            }],
            ..Default::default()
        };
        let bytes = unbase64(&build_mime(&d, &Account::demo(), None)?)?;
        let msg = MessageParser::default().parse(&bytes).unwrap();
        let html = msg.body_html(0).unwrap();
        let plain = msg.body_text(0).unwrap();
        assert!(
            html.contains(r#"<a href="https://example.org/a?b=1&amp;x=2#note">A &amp; B</a>"#),
            "{html}"
        );
        assert!(html.contains("<br>&lt;details&gt;"));
        assert!(plain.contains("A & B <https://example.org/a?b=1&x=2#note>"));
        assert!(!String::from_utf8_lossy(&bytes).contains("X-Supermail-Activity"));
        let downloaded = parse_draft(
            &json!({"id":"draft","message":{"id":"m1","payload":{"parts":[
                {"mimeType":"text/plain","body":{"content":plain.trim_end()}},
                {"mimeType":"text/html","body":{"content":html.trim_end()}}
            ]}}}),
        )?;
        assert_eq!(downloaded.text, d.text);
        assert_eq!(downloaded.links, d.links);
        Ok(())
    }

    #[test]
    fn refuse_unsafe_destinations_and_invalid_utf8_ranges() {
        let link = DraftLink {
            start: 0,
            end: 4,
            url: "https://example.org/".into(),
        };
        let mut d = Draft {
            id: random_id(),
            text: "🗓 now".into(),
            links: vec![link.clone()],
            ..Default::default()
        };
        assert!(d.validate().is_ok());
        for bad in [
            "javascript:alert(1)",
            "https://me:pw@example.org",
            "file:///tmp/a",
            "https://example.org/\na",
        ] {
            d.links[0].url = bad.into();
            assert!(build_mime(&d, &Account::demo(), None).is_err());
        }
        d.links = vec![DraftLink {
            start: 1,
            ..link.clone()
        }];
        assert!(d.validate().is_err());
        d.links = vec![link.clone(), link];
        assert!(d.validate().is_err());
    }

    #[test]
    fn reject_header_injection_and_bad_recipients() {
        for to in [
            "",
            "x",
            "abc@example.org\r\nBcc: stolen@example.org",
            "ok@example.org,bad",
            "A <wrong>",
        ] {
            assert!(
                check_recipients(&Draft {
                    id: random_id(),
                    to: to.into(),
                    ..Default::default()
                })
                .is_err()
            );
        }
    }
}
