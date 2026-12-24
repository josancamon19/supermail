use super::{Store, parse_labels};
use crate::model::*;
use anyhow::{Result, ensure};
use rusqlite::params;
use std::collections::HashSet;

impl Store {
    // Calendar data always belongs to this mailbox and only comes from
    // Google. Mail reminders and queued sends never enter the event cache.
    pub fn cache_calendar(&self, batch: &CalendarBatch) -> Result<()> {
        ensure!(
            self.account.mode != Mode::Demo,
            "Calendar requires a Google account"
        );
        ensure!(
            batch.start > 0
                && batch.end > batch.start
                && batch.end - batch.start <= 45 * 86400000
                && batch.events.len() <= 10_000,
            "Invalid Google Calendar range"
        );
        for event in &batch.events {
            for field in ["start", "end"] {
                let value = &event[field];
                ensure!(
                    value["dateTime"].is_string() || value["date"].is_string(),
                    "Invalid Google Calendar event"
                );
            }
        }
        self.set("googleCalendarCache", &serde_json::to_string(batch)?)
    }

    pub fn replace_labels(&self, items: &[Label]) -> Result<bool> {
        let old = self.labels()?;
        let incoming: HashSet<_> = items.iter().map(|l| l.id.as_str()).collect();
        ensure!(
            incoming.len() == items.len() && !incoming.contains(""),
            "Incomplete Gmail label list"
        );
        let tx = self.db.unchecked_transaction()?;
        let mut changed = false;
        for label in old.iter().filter(|l| !incoming.contains(l.id.as_str())) {
            self.forget_label(&label.id)?;
            changed = true;
        }
        for l in items.iter().filter(|l| !old.contains(l)) {
            self.add_label(l)?;
            changed = true;
        }
        tx.commit()?;
        Ok(changed)
    }

    // Called within the label list transaction. Gmail deletes a user label
    // everywhere, including archived mail. Keep messages and unrelated edits.
    fn forget_label(&self, id: &str) -> Result<()> {
        ensure!(
            !matches!(
                id,
                "INBOX" | "SENT" | "DRAFT" | "UNREAD" | "STARRED" | "IMPORTANT" | "TRASH" | "SPAM"
            ),
            "System labels cannot be removed"
        );
        let threads = self.db.prepare(
            "SELECT id,tags FROM threads WHERE EXISTS (SELECT 1 FROM json_each(threads.tags) WHERE value=?1)"
        )?.query_map([id], |r| Ok((r.get::<_,String>(0)?,parse_labels(r.get(1)?)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for (tid, mut labels) in threads {
            labels.remove(id);
            self.db.execute(
                "UPDATE threads SET tags=? WHERE id=?",
                params![serde_json::to_string(&labels)?, tid],
            )?;
            let mut messages = self.thread(&tid)?.messages;
            for m in &mut messages {
                m.labels.remove(id);
            }
            self.db.execute(
                "UPDATE bodies SET messages=? WHERE tid=?",
                params![serde_json::to_string(&messages)?, tid],
            )?;
        }
        let changes = self
            .db
            .prepare("SELECT seq,patch,inverse FROM edits")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (seq, raw, undo) in changes {
            let mut p: Patch = serde_json::from_str(&raw)?;
            let mut u: Patch = serde_json::from_str(&undo)?;
            let mut edited = false;
            for patch in [&mut p, &mut u] {
                edited |= patch.add.remove(id);
                edited |= patch.remove.remove(id);
            }
            if edited {
                if p.add.is_empty() && p.remove.is_empty() && p.snoozed.is_none() {
                    self.db.execute("DELETE FROM edits WHERE seq=?", [seq])?;
                } else {
                    self.db.execute(
                        "UPDATE edits SET patch=?,inverse=? WHERE seq=?",
                        params![serde_json::to_string(&p)?, serde_json::to_string(&u)?, seq],
                    )?;
                }
            }
        }
        self.db.execute("DELETE FROM tags WHERE label=?", [id])?;
        self.db.execute(
            "DELETE FROM settings WHERE key=?",
            [format!("next:label:{id}")],
        )?;
        self.db.execute("DELETE FROM labels WHERE id=?", [id])?;
        Ok(())
    }

    pub fn set_reminders(&self, ids: &[String], due: i64, if_no_reply: bool) -> Result<()> {
        ensure!(
            !ids.is_empty() && ids.len() <= 1000,
            "Choose conversations to remind you about"
        );
        ensure!(due == 0 || due > now(), "Choose a future time");
        let tx = self.db.unchecked_transaction()?;
        for id in ids {
            if due == 0 {
                tx.execute("DELETE FROM reminders WHERE tid=?", [id])?;
            } else {
                self.save_reminder(id, due, if_no_reply)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(super) fn save_reminder(&self, id: &str, due: i64, if_no_reply: bool) -> Result<()> {
        let baseline: i64 =
            self.db
                .query_row("SELECT stamp FROM threads WHERE id=?", [id], |r| r.get(0))?;
        self.db.execute(
            "INSERT OR REPLACE INTO reminders(tid,due,if_no_reply,baseline) VALUES(?,?,?,?)",
            params![id, due, if_no_reply, baseline],
        )?;
        Ok(())
    }
}
