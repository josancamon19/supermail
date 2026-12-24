use super::{Store, parse_labels};
use crate::model::*;
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Action {
    pub kind: String,
    pub ids: Vec<String>,
    pub label: String,
    pub until: i64,
}

#[derive(Serialize)]
pub struct Receipt {
    pub batch: String,
    pub due: i64,
    pub changed: usize,
}

pub struct Edit {
    pub seq: i64,
    pub tid: String,
    pub patch: Patch,
    pub attempts: i64,
}

impl Store {
    fn tag_state(&self, id: &str) -> Result<(Labels, i64, i64)> {
        self.db
            .prepare_cached("SELECT tags,snoozed,stamp FROM threads WHERE id=?")?
            .query_row([id], |r| {
                Ok((parse_labels(r.get(0)?)?, r.get(1)?, r.get(2)?))
            })
            .optional()?
            .context("Conversation no longer available")
    }

    pub fn change(&self, action: &Action, at: i64) -> Result<Receipt> {
        ensure!(
            self.account.mode != Mode::Preview,
            "Finish Google sign-in to change your inbox"
        );
        ensure!(
            !action.ids.is_empty() && action.ids.len() <= 1000,
            "Select up to 1,000 conversations"
        );
        let (add, remove, wake): (&[&str], &[&str], Option<i64>) = match action.kind.as_str() {
            "archive" => (&[], &["INBOX"], Some(0)),
            "inbox" | "restore" => (&["INBOX"], &["TRASH", "SPAM"], Some(0)),
            "trash" => (&["TRASH"], &["INBOX", "SPAM"], Some(0)),
            "spam" => (&["SPAM"], &["INBOX", "TRASH"], Some(0)),
            "read" | "seen" => (&[], &["UNREAD"], None),
            "unread" => (&["UNREAD"], &[], None),
            "star" => (&["STARRED"], &[], None),
            "unstar" => (&[], &["STARRED"], None),
            "important" => (&["IMPORTANT"], &[], None),
            "other" => (&[], &["IMPORTANT"], None),
            "snooze" => {
                ensure!(action.until > at, "Choose a future time");
                (&[], &["INBOX"], Some(action.until))
            }
            "wake" => (&["INBOX"], &[], Some(0)),
            "label" | "unlabel" | "move" => {
                ensure!(
                    self.labels()?.iter().any(|l| l.id == action.label),
                    "Unknown Gmail label"
                );
                match action.kind.as_str() {
                    "unlabel" => (&[], &[action.label.as_str()], None),
                    "move" => (&[action.label.as_str()], &["INBOX"], Some(0)),
                    _ => (&[action.label.as_str()], &[], None),
                }
            }
            _ => bail!("Unknown mail action"),
        };
        let batch = random_id();
        let due = if matches!(action.kind.as_str(), "seen" | "wake") {
            at
        } else {
            at + UNDO_MS
        };
        let patch = Patch {
            add: add.iter().map(|s| s.to_string()).collect(),
            remove: remove.iter().map(|s| s.to_string()).collect(),
            snoozed: wake,
        };
        let tx = self.db.unchecked_transaction()?;
        let mut handled = HashSet::new();
        let mut changed = 0;
        for id in &action.ids {
            if !handled.insert(id) {
                continue;
            }
            let (mut labels, mut snoozed, stamp) = self.tag_state(id)?;
            let inverse = patch.inverse(&labels, snoozed);
            if inverse.add.is_empty()
                && inverse.remove.is_empty()
                && wake.unwrap_or(snoozed) == snoozed
            {
                continue;
            }
            patch.apply(&mut labels, &mut snoozed);
            self.write_labels(id, &labels, snoozed, stamp)?;
            changed += 1;
            tx.prepare_cached("INSERT INTO edits(batch,tid,patch,inverse,due) VALUES(?,?,?,?,?)")?
                .execute(params![
                    batch,
                    id,
                    serde_json::to_string(&patch)?,
                    serde_json::to_string(&inverse)?,
                    due
                ])?;
        }
        tx.commit()?;
        Ok(Receipt {
            batch,
            due,
            changed,
        })
    }

    pub fn undo(&self, batch: &str, at: i64) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let pending = tx
            .prepare_cached("SELECT seq,tid,inverse,due,state FROM edits WHERE batch=?")?
            .query_map([batch], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ensure!(!pending.is_empty(), "Undo has expired");
        for (seq, tid, raw, due, state) in pending {
            ensure!(state == "queued" && due > at, "Undo has expired");
            let (mut labels, mut snoozed, stamp) = self.tag_state(&tid)?;
            serde_json::from_str::<Patch>(&raw)?.apply(&mut labels, &mut snoozed);
            let mut newer =
                tx.prepare_cached("SELECT patch FROM edits WHERE tid=? AND seq>? ORDER BY seq")?;
            for edit in newer.query_map(params![tid, seq], |r| r.get::<_, String>(0))? {
                serde_json::from_str::<Patch>(&edit?)?.apply(&mut labels, &mut snoozed);
            }
            self.write_labels(&tid, &labels, snoozed, stamp)?;
        }
        tx.execute("DELETE FROM edits WHERE batch=?", [batch])?;
        tx.commit()?;
        Ok(())
    }

    pub fn wake_due(&self, at: i64) -> Result<usize> {
        let ids = self
            .db
            .prepare_cached("SELECT id FROM threads WHERE snoozed>0 AND snoozed<=? LIMIT 500")?
            .query_map([at], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let n = ids.len();
        if n > 0 {
            self.change(
                &Action {
                    kind: "wake".into(),
                    ids,
                    ..Default::default()
                },
                at,
            )?;
        }
        Ok(n)
    }

    pub fn claim_edit(&self, at: i64) -> Result<Option<Edit>> {
        let tx = self.db.unchecked_transaction()?;
        if self.account.mode == Mode::Demo {
            tx.execute("DELETE FROM edits WHERE due<=?", [at])?;
            tx.commit()?;
            return Ok(None);
        }
        ensure!(self.account.mode == Mode::Gmail, "Mailbox is read-only");
        let job = tx
            .prepare_cached(
                "SELECT seq,tid,patch,attempts FROM edits e WHERE state='queued' AND due<=?
                AND NOT EXISTS (SELECT 1 FROM edits x WHERE x.tid=e.tid AND x.seq<e.seq)
                ORDER BY seq LIMIT 1",
            )?
            .query_row([at], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get(1)?,
                    r.get::<_, String>(2)?,
                    r.get(3)?,
                ))
            })
            .optional()?;
        let Some((seq, tid, raw, attempts)) = job else {
            return Ok(None);
        };
        tx.execute("UPDATE edits SET state='working' WHERE seq=?", [seq])?;
        tx.commit()?;
        Ok(Some(Edit {
            seq,
            tid,
            patch: serde_json::from_str(&raw)?,
            attempts,
        }))
    }

    pub fn finish_edit(&self, edit: &Edit, history: u64) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "UPDATE threads SET history=MAX(history,?1) WHERE id=?2",
            params![history, edit.tid],
        )?;
        tx.execute("DELETE FROM edits WHERE seq=?", [edit.seq])?;
        tx.commit()?;
        Ok(())
    }

    pub fn fail_edit(&self, edit: &Edit, error: &str) -> Result<()> {
        let due = now() + (5_000_i64 << edit.attempts.min(6));
        self.db.execute(
            "UPDATE edits SET state='queued',error=?,attempts=attempts+1,due=? WHERE seq=?",
            params![error, due, edit.seq],
        )?;
        Ok(())
    }

    pub fn retry_edits(&self) -> Result<()> {
        self.db.execute(
            "UPDATE edits SET due=? WHERE state='queued' AND error!=''",
            [now()],
        )?;
        Ok(())
    }
}
