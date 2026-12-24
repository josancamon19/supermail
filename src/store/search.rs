use super::{DOC_STRIDE, Store, parse_labels};
use crate::model::*;
use anyhow::{Result, ensure};
use chrono::{Local, NaiveDate};
use rusqlite::{params_from_iter, types::Value};

fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    for c in s.chars() {
        if c == '"' {
            quoted = !quoted;
        } else if c.is_whitespace() && !quoted {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
        } else {
            word.push(c);
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

pub fn folder_tag(folder: &str) -> &str {
    match folder {
        "" | "inbox" | "event-mail" => "INBOX",
        "sent" => "SENT",
        "starred" => "STARRED",
        "trash" => "TRASH",
        "spam" => "SPAM",
        "archive" => "$archive",
        "snoozed" => "$snoozed",
        "all" | "search" => "$all",
        other => other.strip_prefix("label:").unwrap_or(other),
    }
}

fn date_token(s: &str) -> Option<i64> {
    if let Ok(ts) = s.parse::<i64>() {
        return ts.checked_mul(1000);
    }
    NaiveDate::parse_from_str(&s.replace('/', "-"), "%Y-%m-%d")
        .ok()?
        .and_hms_opt(0, 0, 0)?
        .and_local_timezone(Local)
        .earliest()
        .map(|d| d.timestamp_millis())
}

fn tag_condition(conditions: &mut Vec<String>, args: &mut Vec<Value>, tag: &str, neg: bool) {
    conditions.push(format!(
        "{}EXISTS (SELECT 1 FROM tags s WHERE s.tid=t.id AND s.label=?)",
        if neg { "NOT " } else { "" }
    ));
    args.push(tag.to_string().into());
}

impl Store {
    // A capped count keeps planning cheap even for labels on every message.
    // Return the first candidate (normally the folder) when all are large.
    fn smallest_tag(&self, labels: &[String]) -> Result<(usize, usize)> {
        let mut sample = self
            .db
            .prepare_cached("SELECT count(*) FROM (SELECT 1 FROM tags WHERE label=? LIMIT 513)")?;
        let mut best = (0, usize::MAX);
        for (i, label) in labels.iter().enumerate() {
            let n: usize = sample.query_row([label], |r| r.get(0))?;
            if n < best.1 {
                best = (i, n);
                if n == 0 {
                    break;
                }
            }
        }
        Ok(best)
    }

    pub fn page(&self, q: &Query) -> Result<Page> {
        ensure!(q.text.len() <= 2000, "Search is too long");
        let limit = if q.limit == 0 { 80 } else { q.limit.min(1000) };
        let offset = q.offset.min(10_000_000);
        if matches!(q.folder.as_str(), "drafts" | "outbox") {
            return self.draft_page(q, limit, offset);
        }
        let mut args: Vec<Value> = vec![];
        let mut cond: Vec<String> = vec![];
        let mut required = vec![];
        let mut skip = vec![];
        let mut labels = Vec::new();
        let mut dates = Vec::new();
        let mut tag = folder_tag(&q.folder).to_string();
        if !q.text.is_empty() {
            tag = "$all".into();
        }
        if let Some(key) = &q.remote {
            cond.push("t.id IN (SELECT tid FROM results WHERE query=?)".into());
            args.push(key.clone().into());
            tag.clear();
        } else {
            let tokens = words(&q.text);
            ensure!(tokens.len() <= 60, "Use fewer search terms");
            for token in &tokens {
                let negate = token.starts_with('-');
                let token = token.trim_start_matches('-');
                let (field, value) = token.split_once(':').unwrap_or(("", token));
                if value.is_empty() {
                    continue;
                }
                let key = field.to_ascii_lowercase();
                let value_lower = value.to_lowercase();
                match key.as_str() {
                    "in" if !negate => {
                        tag = if value_lower == "anywhere" {
                            String::new()
                        } else {
                            folder_tag(&value_lower).into()
                        };
                    }
                    "in" => tag_condition(&mut cond, &mut args, folder_tag(&value_lower), true),
                    "is" if value_lower == "read" => {
                        tag_condition(&mut cond, &mut args, "UNREAD", !negate)
                    }
                    "is" | "label" => {
                        let label = self
                            .labels()?
                            .into_iter()
                            .find(|l| l.name.eq_ignore_ascii_case(value))
                            .map(|l| l.id)
                            .unwrap_or_else(|| match value_lower.as_str() {
                                "snoozed" => "$snoozed".into(),
                                "archived" => "$archive".into(),
                                _ => value.to_ascii_uppercase(),
                            });
                        if negate {
                            tag_condition(&mut cond, &mut args, &label, true);
                        } else {
                            labels.push(label);
                        }
                    }
                    "has" if value_lower == "attachment" => {
                        cond.push(format!("t.attached={}", i32::from(!negate)))
                    }
                    "before" | "after" | "older" | "newer" => {
                        let stamp = date_token(value)
                            .ok_or_else(|| anyhow::anyhow!("Use dates like 2026/12/01"))?;
                        let before = matches!(key.as_str(), "before" | "older") != negate;
                        dates.push((before, stamp));
                    }
                    _ => {
                        let column = match key.as_str() {
                            "from" => "sender:",
                            "to" | "cc" | "bcc" => "recipients:",
                            "subject" => "subject:",
                            _ => "",
                        };
                        let mut term = if column.is_empty() { token } else { value };
                        if term == "me" && !column.is_empty() {
                            term = &self.account.email;
                        }
                        if !term.chars().any(|c| c.is_alphanumeric()) {
                            continue;
                        }
                        // Treat punctuation and FTS operators as user text.
                        let fts = format!("{column}\"{}\"*", term.replace('"', "\"\""));
                        if negate {
                            skip.push(fts);
                        } else {
                            required.push(fts);
                        }
                    }
                }
            }
        }
        let has_fts = !required.is_empty();
        if has_fts {
            cond.push("mailbox MATCH ?".into());
            let mut fts = required.join(" AND ");
            if !skip.is_empty() {
                fts = format!("({fts}) NOT ({})", skip.join(" OR "));
            }
            args.push(fts.into());
        } else if !skip.is_empty() {
            cond.push("t.doc NOT IN (SELECT rowid FROM mailbox WHERE mailbox MATCH ?)".into());
            args.push(skip.join(" OR ").into());
        }
        if q.split == "important" {
            labels.push("IMPORTANT".into());
        }
        let events = q.folder == "event-mail" || q.filter == "events";
        if events {
            self.ensure_event_index()?;
            if has_fts {
                cond.push("t.id IN (SELECT tid FROM event_mail)".into());
            }
        }
        match q.filter.as_str() {
            "unread" => labels.push("UNREAD".into()),
            "starred" => labels.push("STARRED".into()),
            "attached" => cond.push("t.attached=1".into()),
            _ => {}
        }
        let snoozed_order = tag == "$snoozed";
        let attached = cond.iter().any(|c| c == "t.attached=1") && !snoozed_order;
        let scan_tags = !has_fts && !events && !attached && q.folder != "reminders";
        // Keep $all as a membership check so spam and trash stay excluded.
        // Drive label-only queries directly from the smallest ordered tag.
        if has_fts || (scan_tags && !labels.is_empty()) {
            if !tag.is_empty() && tag != "$all" {
                labels.insert(0, std::mem::take(&mut tag));
            }
            if !labels.is_empty() {
                let (best, count) = if has_fts || labels.len() > 1 {
                    self.smallest_tag(&labels)?
                } else {
                    (0, 1)
                };
                if count == 0 {
                    return Ok(Page::default());
                }
                if !has_fts {
                    if !tag.is_empty() {
                        tag_condition(&mut cond, &mut args, &tag, false);
                    }
                    tag = labels.swap_remove(best);
                } else if count <= 512 {
                    // For a handful of IDs let FTS5 seek each one. For larger
                    // sets the unary + keeps a single ordered MATCH scan and
                    // tests membership before fetching the thread header.
                    let prefix = if count <= 12 { "" } else { "+" };
                    cond.push(format!(
                        "{prefix}mailbox.rowid IN (SELECT h.doc FROM tags f
                         JOIN threads h ON h.id=f.tid WHERE f.label=?)"
                    ));
                    args.push(labels.swap_remove(best).into());
                }
            }
        }
        for (before, stamp) in dates {
            // Use the ordering index to skip an entire date range. The
            // boundary includes every collision slot at the requested time.
            let (column, bound) = if has_fts {
                stamp
                    .checked_mul(DOC_STRIDE)
                    .map(|doc| ("mailbox.rowid", doc))
                    .unwrap_or(("t.stamp", stamp))
            } else if events {
                ("e.stamp", stamp)
            } else if scan_tags && !tag.is_empty() {
                ("f.stamp", stamp)
            } else {
                ("t.stamp", stamp)
            };
            let op = if before { "<" } else { ">=" };
            cond.push(format!("{column}{op}?"));
            args.push(bound.into());
        }
        for label in labels {
            tag_condition(&mut cond, &mut args, &label, false);
        }
        let (from, order) = if has_fts {
            if !tag.is_empty() {
                tag_condition(&mut cond, &mut args, &tag, false);
            }
            (
                "mailbox CROSS JOIN threads t ON t.doc=mailbox.rowid",
                "mailbox.rowid DESC",
            )
        } else if events {
            if !tag.is_empty() {
                tag_condition(&mut cond, &mut args, &tag, false);
            }
            (
                "event_mail e JOIN threads t ON t.id=e.tid",
                "e.stamp DESC,e.tid",
            )
        } else if q.folder == "reminders" {
            ("threads t", "m.due, t.id")
        } else if attached {
            if !tag.is_empty() {
                tag_condition(&mut cond, &mut args, &tag, false);
            }
            ("threads t INDEXED BY has_files", "t.stamp DESC,t.id")
        } else if !tag.is_empty() {
            cond.push("f.label=?".into());
            args.push(tag.clone().into());
            (
                "tags f JOIN threads t ON t.id=f.tid",
                if snoozed_order {
                    "t.snoozed,t.id"
                } else {
                    "f.stamp DESC,f.tid"
                },
            )
        } else {
            ("threads t", "t.stamp DESC,t.id")
        };
        if q.folder == "reminders" {
            cond.push("m.due IS NOT NULL".into());
        }
        if cond.is_empty() {
            cond.push("1".into());
        }
        let sql=format!("SELECT t.id,t.sender,t.email,t.subject,t.snippet,t.stamp,t.amount,t.attached,t.tags,t.snoozed,COALESCE(m.due,0),COALESCE(m.if_no_reply,0)
            FROM {from} LEFT JOIN reminders m ON m.tid=t.id WHERE {} ORDER BY {order} LIMIT ? OFFSET ?",cond.join(" AND "));
        args.push(((limit + 1) as i64).into());
        args.push((offset as i64).into());
        let mut s = self.db.prepare_cached(&sql)?;
        let mut rows = s
            .query_map(params_from_iter(args), |r| {
                Ok(Row {
                    id: r.get(0)?,
                    sender: r.get(1)?,
                    email: r.get(2)?,
                    subject: r.get(3)?,
                    snippet: r.get(4)?,
                    date: r.get(5)?,
                    count: r.get(6)?,
                    attached: r.get(7)?,
                    labels: parse_labels(r.get(8)?)?,
                    snoozed: r.get(9)?,
                    remind_at: r.get(10)?,
                    if_no_reply: r.get(11)?,
                    ..Row::default()
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let more = rows.len() > limit;
        rows.truncate(limit);
        Ok(Page { rows, more })
    }
}
