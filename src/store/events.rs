//! Classify calendar mail once during ingestion. The inbox split does not
//! deserialize message bodies or rely on the user's Gmail label names.
use super::Store;
use crate::model::Message;
use anyhow::Result;
use rusqlite::params;

fn calendar_message(m: &Message) -> bool {
    if m.calendar_part
        || m.attachments.iter().any(|file| {
            file.name.to_ascii_lowercase().ends_with(".ics")
                || matches!(
                    file.mime
                        .split(';')
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .to_ascii_lowercase()
                        .as_str(),
                    "text/calendar"
                        | "application/ics"
                        | "application/icalendar"
                        | "application/calendar+json"
                )
        })
        || matches!(
            m.from.to_ascii_lowercase().as_str(),
            "calendar-notification@google.com"
                | "calendar-notifications@google.com"
                | "calendar@google.com"
        )
        || m.rfc_id.trim_start_matches('<').starts_with("calendar-")
            && m.rfc_id.trim_end_matches('>').ends_with("@google.com")
    {
        return true;
    }
    // An invitation may be forwarded or the cached copy may not contain
    // the original calendar part. Avoid broad subjects like "meeting".
    let subject = m.subject.trim().to_lowercase();
    let prefix = subject.split_once(':').map(|p| p.0).unwrap_or("");
    matches!(
        prefix,
        "updated invitation" | "canceled event" | "cancelled event" | "new time proposed"
    ) || (matches!(
        prefix,
        "invitation"
            | "accepted"
            | "declined"
            | "tentative"
            | "maybe"
            | "canceled"
            | "cancelled"
            | "updated"
            | "invitación"
            | "invitación actualizada"
            | "aceptado"
            | "rechazado"
            | "evento cancelado"
    ) && (subject.contains(" @ ")
        || m.text.contains("Google Calendar")
        || m.html.contains("calendar.google.com/calendar/event")
        || m.text.contains("BEGIN:VCALENDAR")))
}

impl Store {
    pub(super) fn prepare_event_index(&self) -> Result<()> {
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS event_mail (
            tid TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE, stamp INTEGER NOT NULL
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS by_event_time ON event_mail(stamp DESC,tid);",
        )?;
        Ok(())
    }

    pub(super) fn index_events(
        &self,
        tid: &str,
        stamp: i64,
        messages: &[Message],
        existing: bool,
    ) -> Result<()> {
        if messages.iter().any(calendar_message) {
            self.db
                .prepare_cached("INSERT OR REPLACE INTO event_mail(tid,stamp) VALUES(?,?)")?
                .execute(params![tid, stamp])?;
        } else if existing {
            self.db
                .prepare_cached("DELETE FROM event_mail WHERE tid=?")?
                .execute([tid])?;
        }
        Ok(())
    }

    // Existing databases are upgraded lazily the first time event mail is requested.
    pub(super) fn ensure_event_index(&self) -> Result<()> {
        if self.get("eventIndex")?.as_deref() == Some("1") {
            return Ok(());
        }
        let tx = self.db.unchecked_transaction()?;
        {
            let mut scan = tx.prepare(
                "SELECT b.tid,t.stamp,b.messages FROM bodies b JOIN threads t ON t.id=b.tid",
            )?;
            let mut rows = scan.query([])?;
            while let Some(row) = rows.next()? {
                let messages: Vec<Message> = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
                self.index_events(row.get_ref(0)?.as_str()?, row.get(1)?, &messages, false)?;
            }
        }
        self.set("eventIndex", "1")?;
        tx.commit()?;
        Ok(())
    }
}
