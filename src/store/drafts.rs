use super::Store;
use crate::{
    gmail::mime::{check_recipients, safe_mime},
    model::*,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use std::collections::HashSet;

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SavedDraft {
    pub draft: Draft,
    pub state: String,
    pub due: i64,
    pub error: String,
    pub remote_id: String,
    pub remote_message: String,
    pub dirty: bool,
}

impl Store {
    pub(super) fn draft_page(&self, q: &Query, limit: usize, offset: usize) -> Result<Page> {
        let sql = if q.folder == "drafts" {
            "SELECT content,stamp,state,error,due,CASE WHEN remote_id!='' THEN remote_message END FROM drafts WHERE state IN ('draft','conflict') ORDER BY stamp DESC,id LIMIT ? OFFSET ?"
        } else {
            "SELECT content,stamp,state,error,due,NULL FROM drafts WHERE state NOT IN ('draft','conflict') ORDER BY due,id LIMIT ? OFFSET ?"
        };
        let mut stmt = self.db.prepare_cached(sql)?;
        let mut rs = stmt.query(params![limit + 1, offset])?;
        let mut rows = vec![];
        while let Some(r) = rs.next()? {
            let d: Draft = serde_json::from_str(&r.get::<_, String>(0)?)?;
            rows.push(Row {
                id: d.id,
                sender: if d.to.is_empty() {
                    "No recipient".into()
                } else {
                    format!("To: {}", d.to)
                },
                email: d.to,
                subject: d.subject,
                snippet: d
                    .text
                    .split_whitespace()
                    .take(40)
                    .collect::<Vec<_>>()
                    .join(" "),
                attached: !d.attachments.is_empty(),
                count: 1,
                date: r.get(1)?,
                status: r.get(2)?,
                draft_version: r.get(5)?,
                error: r.get(3)?,
                due: r.get(4)?,
                ..Default::default()
            });
        }
        let more = rows.len() > limit;
        rows.truncate(limit);
        Ok(Page { rows, more })
    }

    pub fn draft(&self, id: &str) -> Result<SavedDraft> {
        let mut s = self.db.prepare_cached(
            "SELECT content,state,due,error,remote_id,remote_message,dirty FROM drafts WHERE id=?",
        )?;
        let mut rs = s.query([id])?;
        let row = rs.next()?.context("Draft not found")?;
        Ok(SavedDraft {
            draft: serde_json::from_str(&row.get::<_, String>(0)?)?,
            state: row.get(1)?,
            due: row.get(2)?,
            error: row.get(3)?,
            remote_id: row.get(4)?,
            remote_message: row.get(5)?,
            dirty: row.get(6)?,
        })
    }

    /// Keep a concurrent refresh from replacing the version on screen. The
    /// Gmail preflight checks that same version before publish, send or delete.
    pub fn edit_draft(&self, id: &str) -> Result<SavedDraft> {
        let draft = self.draft(id)?;
        if draft.state == "draft" {
            self.db
                .execute("INSERT OR IGNORE INTO editing VALUES(?)", [id])?;
        }
        Ok(draft)
    }
    pub fn release_draft(&self, id: &str) -> Result<()> {
        self.db.execute("DELETE FROM editing WHERE id=?", [id])?;
        Ok(())
    }
    fn is_editing(&self, id: &str) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM editing WHERE id=?)",
            [id],
            |r| r.get(0),
        )?)
    }

    pub fn local_draft_files(&self, d: &mut Draft) -> Result<()> {
        for a in &mut d.attachments {
            if a.message_id.is_empty() {
                let owner = format!("draft:{}", d.id);
                a.data = Some(
                    self.db
                        .prepare_cached("SELECT content FROM files WHERE owner=? AND id IN (?,?)")?
                        .query_row(params![owner, a.id, format!("{owner}:{}", a.id)], |r| {
                            r.get(0)
                        })
                        .optional()?
                        .context("A saved attachment is missing. Please attach it again.")?,
                );
            }
        }
        Ok(())
    }

    pub fn upload(
        &self,
        draft_id: &str,
        name: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<Attachment> {
        ensure!(bytes.len() <= MAX_BYTES, "The file is larger than 24 MB");
        let a = Attachment {
            id: random_id(),
            name: name.to_owned(),
            mime: safe_mime(mime),
            size: bytes.len(),
            ..Default::default()
        };
        let d = Draft {
            id: draft_id.to_string(),
            attachments: vec![a.clone()],
            ..Default::default()
        };
        d.validate()?;
        self.db.execute(
            "INSERT INTO uploads VALUES(?,?,?,?)",
            params![a.id, format!("draft:{draft_id}"), a.size, bytes],
        )?;
        Ok(a)
    }

    pub fn save_draft(&self, d: &Draft) -> Result<()> {
        d.validate()?;
        let tx = self.db.unchecked_transaction()?;
        let owner = format!("draft:{}", d.id);
        let mut keep = HashSet::new();
        for file in &d.attachments {
            if !file.message_id.is_empty() {
                continue;
            }
            if let Some(bytes) = &file.data {
                self.put_file(&owner, file, bytes)?;
            }
            tx.prepare_cached(
                "INSERT OR IGNORE INTO files SELECT * FROM uploads WHERE id=? AND owner=?",
            )?
            .execute(params![file.id, owner])?;
            tx.prepare_cached("DELETE FROM uploads WHERE id=? AND owner=?")?
                .execute(params![file.id, owner])?;
            // Forwarding a local attachment needs an independent copy. Otherwise
            // a later refresh or deletion of the original could break this draft.
            let copy = format!("{owner}:{}", file.id);
            let find = || {
                tx.query_row(
                    "SELECT id FROM files WHERE owner=? AND id IN (?,?) AND size=?",
                    params![owner, file.id, copy, file.size],
                    |r| r.get::<_, String>(0),
                )
                .optional()
            };
            let key = if let Some(key) = find()? {
                key
            } else {
                let n=tx.execute("INSERT INTO files SELECT ?,?,size,content FROM files WHERE id=? AND size=? AND owner LIKE 'thread:%'",
                  params![copy,owner,file.id,file.size])?;
                ensure!(n == 1, "An attachment is missing. Please attach it again.");
                copy
            };
            keep.insert(key);
        }
        let n = tx.execute(
            "INSERT INTO drafts(id,content,stamp,dirty) VALUES(?,?,?,1)
            ON CONFLICT(id) DO UPDATE SET content=excluded.content,stamp=excluded.stamp,
            dirty=CASE WHEN content=excluded.content THEN dirty ELSE 1 END
            WHERE state='draft'",
            params![d.id, serde_json::to_string(&d)?, now()],
        )?;
        ensure!(
            n == 1,
            "Cancel delivery or resolve the draft conflict first"
        );
        self.prune_files(&owner, &keep)?;
        tx.commit()?;
        Ok(())
    }

    pub fn queue_draft(&self, d: &Draft, when: i64, at: i64) -> Result<i64> {
        ensure!(
            self.account.mode != Mode::Preview,
            "Finish Google sign-in before sending"
        );
        check_recipients(d)?;
        ensure!(when == 0 || when > at, "Choose a future delivery time");
        let due = when.max(at + UNDO_MS);
        ensure!(
            d.remind_at == 0 || d.remind_at > due,
            "Choose a reminder after delivery"
        );
        self.save_draft(d)?;
        let changed = self.db.execute(
            "UPDATE drafts SET state='queued',due=?,error='' WHERE id=? AND state='draft'",
            params![due, d.id],
        )?;
        ensure!(changed == 1, "This draft is already queued");
        self.release_draft(&d.id)?;
        Ok(due)
    }

    pub fn cancel_delivery(&self, id: &str) -> Result<SavedDraft> {
        let n=self.db.execute("UPDATE drafts SET state='draft',due=0,error='' WHERE id=? AND state IN ('queued','failed','uncertain')",[id])?;
        ensure!(n == 1, "The message was already handed off for delivery");
        self.edit_draft(id)
    }

    pub fn claim_send(&self, at: i64) -> Result<Option<SavedDraft>> {
        ensure!(self.account.mode != Mode::Preview, "Mailbox is read-only");
        let tx = self.db.unchecked_transaction()?;
        let id: Option<String> = tx
            .query_row(
                "SELECT id FROM drafts WHERE state='queued' AND due<=? ORDER BY due LIMIT 1",
                [at],
                |r| r.get(0),
            )
            .optional()?;
        let Some(id) = id else { return Ok(None) };
        tx.execute("UPDATE drafts SET state='sending' WHERE id=?", [&id])?;
        let job = self.draft(&id)?;
        tx.commit()?;
        Ok(Some(job))
    }

    pub fn delivery_error(&self, id: &str, reason: &str, uncertain: bool) -> Result<()> {
        self.db.execute(
            "UPDATE drafts SET state=?,error=? WHERE id=? AND state='sending'",
            params![if uncertain { "uncertain" } else { "failed" }, reason, id],
        )?;
        Ok(())
    }

    pub fn finish_send(&self, d: &Draft, mid: &str, tid: &str, stamp: i64) -> Result<()> {
        ensure!(
            !mid.is_empty() && !tid.is_empty(),
            "Missing delivery confirmation"
        );
        let tx = self.db.unchecked_transaction()?;
        let mut t = if self.history(tid)?.is_some() {
            self.thread(tid)?
        } else {
            Conversation {
                id: tid.into(),
                ..Default::default()
            }
        };
        let files = d
            .attachments
            .iter()
            .map(|a| Attachment {
                id: random_id(),
                message_id: String::new(),
                ..a.clone()
            })
            .collect();
        let message = Message {
            id: mid.to_string(),
            date: stamp,
            name: self.account.name.clone(),
            from: self.account.email.clone(),
            to: d.to.clone(),
            cc: d.cc.clone(),
            bcc: d.bcc.clone(),
            subject: d.subject.clone(),
            text: d.plain_body()?.into_owned(),
            html: d.direct_html()?,
            formatted: !d.links.is_empty(),
            rfc_id: format!("{}@supermail.local", d.id),
            snippet: d
                .text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(250)
                .collect(),
            labels: Labels::from(["SENT".into()]),
            attachments: files,
            ..Default::default()
        };
        if !t.messages.iter().any(|m| m.id == mid) {
            t.messages.push(message);
            t.labels.insert("SENT".into());
            self.upsert(&t)?;
        }
        if d.track {
            self.db.execute(
                "INSERT OR REPLACE INTO tracked_messages(mid,draft) VALUES(?,?)",
                params![mid, d.id],
            )?;
        }
        if d.remind_at > 0 {
            self.save_reminder(tid, d.remind_at, d.if_no_reply)?;
        }
        self.delete_draft_rows(&d.id)?;
        tx.commit()?;
        Ok(())
    }

    fn delete_draft_rows(&self, id: &str) -> Result<()> {
        self.release_draft(id)?;
        self.db.execute("DELETE FROM drafts WHERE id=?", [id])?;
        self.db
            .execute("DELETE FROM files WHERE owner=?", [format!("draft:{id}")])?;
        self.db
            .execute("DELETE FROM uploads WHERE owner=?", [format!("draft:{id}")])?;
        Ok(())
    }

    pub fn discard_draft(&self, id: &str) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let state: Option<String> = tx
            .query_row("SELECT state FROM drafts WHERE id=?", [id], |r| r.get(0))
            .optional()?;
        ensure!(
            state
                .as_deref()
                .is_none_or(|s| s == "draft" || s == "conflict"),
            "Cancel delivery first"
        );
        self.delete_draft_rows(id)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn discard_local(&mut self, mut saved: SavedDraft) -> Result<String> {
        ensure!(
            saved.state == "draft" && saved.remote_id.is_empty(),
            "Not a local draft"
        );
        self.local_draft_files(&mut saved.draft)?;
        self.discard_draft(&saved.draft.id)?;
        let token = random_id();
        self.discarded = Some((token.clone(), saved.draft));
        Ok(token)
    }

    pub(crate) fn finish_discard(&mut self, token: &str, restore: bool) -> Result<()> {
        if let Some((_, d)) = self.discarded.as_ref().filter(|(key, _)| key == token) {
            if restore {
                let exists: bool = self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM drafts WHERE id=?)",
                    [&d.id],
                    |r| r.get(0),
                )?;
                ensure!(!exists, "A newer draft already exists");
                self.save_draft(d)?;
            }
            self.discarded = None;
        } else {
            ensure!(!restore, "This draft can no longer be restored");
        }
        Ok(())
    }

    pub fn remote_drafts(&self) -> Result<Vec<(String, String, String)>> {
        let mut s = self
            .db
            .prepare_cached("SELECT id,remote_id,remote_message FROM drafts WHERE remote_id!=''")?;
        Ok(s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn publish_result(&self, id: &str, remote: &str, msg: &str) -> Result<()> {
        ensure!(
            !remote.is_empty() && !msg.is_empty(),
            "Missing Gmail draft confirmation"
        );
        self.db
            .execute("INSERT OR IGNORE INTO editing VALUES(?)", [id])?;
        self.db.execute(
            "UPDATE drafts SET remote_id=?,remote_message=?,dirty=0,error='' WHERE id=?",
            params![remote, msg, id],
        )?;
        Ok(())
    }

    pub fn import_draft(&self, d: &Draft, remote: &str, msg: &str, stamp: i64) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let existing: Option<(String, bool, String, String)> = tx
            .query_row(
                "SELECT id,dirty,state,remote_message FROM drafts WHERE remote_id=?",
                [remote],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let mut id = d.id.clone();
        if let Some((local, dirty, state, old)) = existing {
            if old == msg || state != "draft" || self.is_editing(&local)? {
                return Ok(());
            }
            if dirty {
                tx.execute("UPDATE drafts SET state='conflict',error='Gmail has a newer version. Keep both to continue.' WHERE id=?",[local])?;
                tx.commit()?;
                return Ok(());
            }
            id = local;
        }
        let mut draft = d.clone();
        draft.id = id;
        let owner = format!("draft:{}", draft.id);
        self.prune_files(&owner, &HashSet::new())?;
        for a in &draft.attachments {
            if let Some(data) = &a.data {
                self.put_file(&owner, a, data)?;
            }
        }
        tx.execute("INSERT INTO drafts(id,content,stamp,remote_id,remote_message) VALUES(?,?,?,?,?)
            ON CONFLICT(id) DO UPDATE SET content=excluded.content,stamp=excluded.stamp,remote_message=excluded.remote_message,remote_id=excluded.remote_id
            WHERE state='draft' AND dirty=0",params![draft.id,serde_json::to_string(&draft)?,stamp,remote,msg])?;
        tx.commit()?;
        Ok(())
    }

    pub fn missing_remote_draft(&self, id: &str) -> Result<()> {
        let d = self.draft(id)?;
        if d.state != "draft" || self.is_editing(id)? {
            return Ok(());
        }
        if d.dirty {
            self.keep_local(id)
        } else {
            self.discard_draft(id)
        }
    }

    pub fn keep_local(&self, id: &str) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let new_id = random_id();
        let mut d = self.draft(id)?.draft;
        d.id = new_id.clone();
        let n=tx.execute("UPDATE drafts SET id=?,content=?,remote_id='',remote_message='',state='draft',dirty=1,error='' WHERE id=? AND state IN ('draft','conflict')",
            params![new_id,serde_json::to_string(&d)?,id])?;
        ensure!(n == 1, "Draft is being delivered");
        tx.execute("UPDATE files SET owner=?1,id=CASE WHEN substr(id,1,length(?2)+1)=?2||':' THEN ?1||substr(id,length(?2)+1) ELSE id END WHERE owner=?2",
            params![format!("draft:{new_id}"),format!("draft:{id}")])?;
        tx.commit()?;
        Ok(())
    }
}
