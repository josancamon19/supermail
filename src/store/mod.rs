mod drafts;
mod edits;
mod events;
mod fulltext;
mod organize;
mod search;
use crate::{model::*, paths};
use anyhow::{Context, Result, anyhow, ensure};
pub use drafts::*;
pub use edits::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{collections::HashSet, path::Path};

// Reserve the low bits of the search document ID for timestamp collisions.
const DOC_STRIDE: i64 = 1 << 16;

pub struct Store {
    pub(crate) db: Connection,
    pub account: Account,
    // One local undo slot, including attachment data. Never stored on disk.
    discarded: Option<(String, Draft)>,
}

pub fn parse_labels(v: String) -> rusqlite::Result<Labels> {
    serde_json::from_str(&v).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

impl Store {
    pub fn open(root: &Path, account: Account) -> Result<Self> {
        let path = paths::db_path(root, &account);
        if !path.exists() {
            paths::new_file(&path)?;
        }
        let connection = Connection::open(path)?;
        Self::init(connection, account)
    }

    pub fn memory(account: Account) -> Result<Self> {
        Self::init(Connection::open_in_memory()?, account)
    }

    fn init(db: Connection, account: Account) -> Result<Self> {
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(
            version <= 3,
            "This cache needs a newer version of Supermail"
        );
        db.set_prepared_statement_cache_capacity(64);
        let s = Self {
            db,
            account,
            discarded: None,
        };
        s.prepare_event_index()?;
        s.db.execute_batch(include_str!("activity.sql"))?;
        if version == 1 {
            // The initial preview used arbitrary rowids. Reindex transactionally
            // so a quit during migration leaves the original cache usable.
            let tx = s.db.unchecked_transaction()?;
            tx.execute_batch(
                "ALTER TABLE threads ADD COLUMN doc INTEGER;
                CREATE UNIQUE INDEX by_doc ON threads(doc);
                DROP TRIGGER remove_fts;
                INSERT INTO mailbox(mailbox) VALUES('delete-all');",
            )?;
            let rows = tx
                .prepare("SELECT id FROM threads ORDER BY stamp")?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for id in rows {
                s.upsert(&s.thread(&id)?)?;
            }
            tx.pragma_update(None, "user_version", 2)?;
            tx.commit()?;
        }
        s.db.execute_batch(include_str!("schema.sql"))?;
        s.prepare_search_index()?;
        if version == 0 {
            s.set("eventIndex", "1")?;
        }
        if s.get("eventInboxOnly")?.is_none() {
            s.db.execute("DELETE FROM settings WHERE key='next:event-mail'", [])?;
            s.set("eventInboxOnly", "1")?;
        }
        Ok(s)
    }

    pub fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .prepare_cached("SELECT value FROM settings WHERE key=?")?
            .query_row([key], |r| r.get(0))
            .optional()?)
    }

    pub fn set(&self, key: &str, value: &str) -> Result<()> {
        self.db.prepare_cached("INSERT INTO settings VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value")?.execute([key,value])?;
        Ok(())
    }

    pub fn total(&self) -> Result<i64> {
        Ok(self
            .db
            .query_row("SELECT count(*) FROM threads", [], |r| r.get(0))?)
    }

    pub fn labels(&self) -> Result<Vec<Label>> {
        let mut stmt=self.db.prepare_cached("SELECT id,name,color FROM labels ORDER BY CASE id WHEN 'project' THEN 0 ELSE 1 END, name COLLATE NOCASE")?;
        let labels = stmt.query_map([], |r| {
            Ok(Label {
                id: r.get(0)?,
                name: r.get(1)?,
                color: r.get(2)?,
            })
        })?;
        Ok(labels.collect::<rusqlite::Result<_>>()?)
    }

    // Hide these only at the presentation boundary. Sync and membership
    // reconciliation must always see Gmail's complete label list.
    pub fn visible_labels(&self) -> Result<Vec<Label>> {
        let mut labels = self.labels()?;
        labels.retain(|l| !Label::hidden_name(&l.name));
        Ok(labels)
    }

    pub fn add_label(&self, l: &Label) -> Result<()> {
        self.db.prepare_cached("INSERT INTO labels VALUES(?,?,?) ON CONFLICT(id) DO UPDATE SET name=excluded.name,color=excluded.color")?
            .execute(params![l.id,l.name,l.color])?;
        Ok(())
    }

    pub fn counts(&self) -> Result<Value> {
        let count = |sql| -> rusqlite::Result<i64> {
            self.db.prepare_cached(sql)?.query_row([], |r| r.get(0))
        };
        Ok(json!({
            "inbox":count("SELECT count(*) FROM tags WHERE label='$unread'")?,
            "drafts":count("SELECT count(*) FROM drafts WHERE state IN ('draft','conflict')")?,
            "outbox":count("SELECT count(*) FROM drafts WHERE state NOT IN ('draft','conflict')")?,
            "reminders":count("SELECT count(*) FROM reminders WHERE due <= CAST(unixepoch('subsec')*1000 AS INTEGER)")?,
            "nextReminder":count("SELECT COALESCE(MIN(due),0) FROM reminders WHERE due > CAST(unixepoch('subsec')*1000 AS INTEGER)")?,
            "pending":count("SELECT count(*) FROM edits WHERE error!=''")?,
            "deliveryErrors":count("SELECT count(*) FROM drafts WHERE state IN ('failed','uncertain','conflict')")?,
        }))
    }

    pub fn thread(&self, id: &str) -> Result<Conversation> {
        let (tags,snoozed,history,messages):(String,i64,u64,String)=self.db.prepare_cached(
            "SELECT tags,snoozed,history,messages FROM threads JOIN bodies ON tid=id WHERE id=?")?
            .query_row([id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?.context("Conversation not found")?;
        Ok(Conversation {
            id: id.into(),
            labels: serde_json::from_str(&tags)?,
            snoozed,
            history,
            messages: serde_json::from_str(&messages)?,
        })
    }

    // A read-only formatting upgrade must not change membership, history,
    // queued edits, draft state or the order of an already open thread.
    pub fn upgrade_rendering(&self, fresh: &Conversation) -> Result<Conversation> {
        let mut cached = self.thread(&fresh.id)?;
        let mut changed = false;
        for m in &mut cached.messages {
            if m.formatted || m.html.is_empty() {
                continue;
            }
            let Some(new) = fresh
                .messages
                .iter()
                .find(|n| n.id == m.id && n.formatted && !n.html.is_empty())
            else {
                continue;
            };
            m.html.clone_from(&new.html);
            m.formatted = true;
            for (i, file) in m.attachments.iter_mut().enumerate() {
                if let Some(other) = new
                    .attachments
                    .get(i)
                    .filter(|f| f.name == file.name && f.size == file.size && f.mime == file.mime)
                {
                    file.content_id.clone_from(&other.content_id);
                }
            }
            changed = true;
        }
        if changed {
            self.db.execute(
                "UPDATE bodies SET messages=? WHERE tid=?",
                params![serde_json::to_string(&cached.messages)?, cached.id],
            )?;
        }
        Ok(cached)
    }

    pub fn history(&self, id: &str) -> Result<Option<u64>> {
        Ok(self
            .db
            .prepare_cached("SELECT history FROM threads WHERE id=?")?
            .query_row([id], |r| r.get(0))
            .optional()?)
    }

    pub(crate) fn write_labels(
        &self,
        tid: &str,
        labels: &Labels,
        snoozed: i64,
        stamp: i64,
    ) -> Result<()> {
        self.db
            .prepare_cached("UPDATE threads SET tags=?,snoozed=? WHERE id=?")?
            .execute(params![serde_json::to_string(labels)?, snoozed, tid])?;
        self.db
            .prepare_cached("DELETE FROM tags WHERE tid=?")?
            .execute([tid])?;
        let mut insert = self
            .db
            .prepare_cached("INSERT OR IGNORE INTO tags(tid,label,stamp) VALUES(?,?,?)")?;
        let mut add = |label: &str| -> Result<()> {
            insert.execute(params![tid, label, stamp])?;
            Ok(())
        };
        let in_trash = labels.contains("TRASH");
        let spam = labels.contains("SPAM");
        if in_trash {
            add("TRASH")?;
        } else if spam {
            add("SPAM")?;
        } else {
            add("$all")?;
            if snoozed > 0 {
                add("$snoozed")?;
            } else if !labels.contains("INBOX") {
                add("$archive")?;
            } else if labels.contains("UNREAD") {
                add("$unread")?;
            }
            for label in labels {
                if label != "INBOX" || snoozed == 0 {
                    add(label)?;
                }
            }
        }
        Ok(())
    }

    pub fn put_file(&self, owner: &str, f: &Attachment, data: &[u8]) -> Result<()> {
        ensure!(
            data.len() <= MAX_BYTES && data.len() == f.size,
            "Invalid file size"
        );
        self.db.prepare_cached("INSERT INTO files(id,owner,size,content) VALUES(?,?,?,?) ON CONFLICT(id) DO UPDATE SET content=excluded.content,size=excluded.size WHERE owner=excluded.owner")?
            .execute(params![f.id,owner,data.len(),data])?;
        Ok(())
    }

    pub fn file(&self, id: &str) -> Result<Vec<u8>> {
        self.db
            .prepare_cached("SELECT content FROM files WHERE id=?")?
            .query_row([id], |row| row.get(0))
            .optional()?
            .context("File unavailable in the local cache")
    }

    pub fn remove_thread(&self, id: &str) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute("DELETE FROM threads WHERE id=?", [id])?;
        tx.execute("DELETE FROM files WHERE owner=?", [format!("thread:{id}")])?;
        tx.commit()?;
        Ok(())
    }

    pub fn store_threads(&self, threads: &[Conversation]) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        for thread in threads {
            if !thread.messages.is_empty() {
                self.upsert(thread)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Must be called inside a transaction. Never wait for Gmail while holding it.
    pub(crate) fn upsert(&self, t: &Conversation) -> Result<()> {
        let first = t.messages.first().context("Thread has no messages")?;
        let last = t.messages.last().unwrap();
        let old: Option<(i64, u64, i64, Option<i64>)> = self
            .db
            .prepare_cached("SELECT snoozed,history,stamp,doc FROM threads WHERE id=?")?
            .query_row([&t.id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?;
        let mut labels = t.labels.clone();
        let mut snoozed = t.snoozed;
        if let Some((wake, history, stamp, _)) = old {
            if history > t.history && t.history != 0 {
                return Ok(());
            }
            if wake > 0 && !(labels.contains("INBOX") && last.date > stamp) {
                snoozed = wake;
            }
            if labels.contains("TRASH") || labels.contains("SPAM") {
                snoozed = 0;
            }
            let mut s = self
                .db
                .prepare_cached("SELECT patch FROM edits WHERE tid=? ORDER BY seq")?;
            for p in s.query_map([&t.id], |r| r.get::<_, String>(0))? {
                serde_json::from_str::<Patch>(&p?)?.apply(&mut labels, &mut snoozed);
            }
        }
        if let Some(incoming) = t.messages.iter().rev().find(|m| {
            !m.labels.contains("DRAFT")
                && !m.labels.contains("SENT")
                && !m.from.eq_ignore_ascii_case(&self.account.email)
        }) {
            self.db
                .prepare_cached(
                    "DELETE FROM reminders WHERE tid=? AND if_no_reply=1 AND baseline<?",
                )?
                .execute(params![t.id, incoming.date])?;
        }
        let sender = t
            .messages
            .iter()
            .rev()
            .find(|m| !m.from.eq_ignore_ascii_case(&self.account.email))
            .unwrap_or(last);
        let (name, email) = if sender.from.eq_ignore_ascii_case(&self.account.email) {
            let peer = last.to.split(',').next().unwrap_or_default().trim();
            (format!("To: {peer}"), peer.to_string())
        } else {
            (sender.name.clone(), sender.from.clone())
        };
        let attached = t.messages.iter().any(|m| !m.attachments.is_empty());
        // FTS5 can stream matching rowids in order. This avoids loading and
        // sorting every hit on a common term just to show the first 80 rows.
        let rowid = match old {
            Some((_, _, stamp, Some(doc))) if stamp == last.date => doc,
            _ => {
                let base = last
                    .date
                    .checked_mul(DOC_STRIDE)
                    .context("Message date out of range")?;
                let end = base + (DOC_STRIDE - 1);
                let doc: i64 = self
                    .db
                    .prepare_cached(
                        "SELECT COALESCE(MAX(doc)+1,?1) FROM threads WHERE doc BETWEEN ?1 AND ?2",
                    )?
                    .query_row(params![base, end], |r| r.get(0))?;
                ensure!(doc <= end, "Too many messages with the same timestamp");
                doc
            }
        };
        self.db.prepare_cached(
            "INSERT INTO threads(id,sender,email,subject,snippet,stamp,amount,attached,tags,snoozed,history,doc)
             VALUES(?,?,?,?,?,?,?,?,'[]',0,?,?)
             ON CONFLICT(id) DO UPDATE SET sender=excluded.sender,email=excluded.email,subject=excluded.subject,
                snippet=excluded.snippet,stamp=excluded.stamp,amount=excluded.amount,attached=excluded.attached,
                history=excluded.history,doc=excluded.doc")?.execute(
            params![t.id,name,email,first.subject,last.snippet,last.date,t.messages.len(),attached,t.history,rowid])?;
        self.index_reports(t, old.is_some())?;
        self.index_events(&t.id, last.date, &t.messages, old.is_some())?;
        self.write_labels(&t.id, &labels, snoozed, last.date)?;
        self.db.prepare_cached("INSERT INTO bodies VALUES(?,?) ON CONFLICT(tid) DO UPDATE SET messages=excluded.messages")?
            .execute(params![t.id,serde_json::to_string(&t.messages)?])?;
        let owner = format!("thread:{}", t.id);
        let mut local_ids = HashSet::new();
        for m in &t.messages {
            for file in &m.attachments {
                if file.message_id.is_empty() {
                    local_ids.insert(file.id.clone());
                }
                if let Some(data) = &file.data {
                    self.put_file(&owner, file, data)?;
                }
            }
            self.remember_contact(&m.from, &m.name, m.date)?;
            for peer in m.to.split(',').chain(m.cc.split(',')) {
                self.remember_contact(peer.trim(), "", m.date)?;
            }
        }
        if old.is_some() {
            self.prune_files(&owner, &local_ids)?;
            if let Some((_, _, _, Some(previous))) = old {
                self.db
                    .prepare_cached("DELETE FROM mailbox WHERE rowid=?")?
                    .execute([previous])?;
            }
        }
        let mut index = self.db.prepare_cached(
            "INSERT INTO mailbox(rowid,sender,recipients,subject,body) VALUES(?,?,?,?,?)",
        )?;
        fulltext::index_messages(&mut index, rowid, &t.messages)?;
        Ok(())
    }

    pub(crate) fn prune_files(&self, owner: &str, keep: &HashSet<String>) -> Result<()> {
        let mut s = self
            .db
            .prepare_cached("SELECT id FROM files WHERE owner=?")?;
        let ids = s
            .query_map([owner], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids {
            if !keep.contains(&id) {
                self.db
                    .prepare_cached("DELETE FROM files WHERE id=? AND owner=?")?
                    .execute(params![id, owner])?;
            }
        }
        Ok(())
    }

    fn remember_contact(&self, email: &str, name: &str, stamp: i64) -> Result<()> {
        if email.len() > 254
            || !email.contains('@')
            || email.contains(['\n', '\r', ' ', ',', ';'])
            || email.eq_ignore_ascii_case(&self.account.email)
        {
            return Ok(());
        }
        self.db.prepare_cached(
            "INSERT INTO contacts VALUES(?,?,?) ON CONFLICT(email) DO UPDATE SET
              name=CASE WHEN excluded.name!='' AND (name='' OR excluded.stamp>=stamp) THEN excluded.name ELSE name END,
              stamp=MAX(excluded.stamp,stamp)")?.execute(params![email,name,stamp])?;
        Ok(())
    }

    pub fn contacts(&self, prefix: &str) -> Result<Vec<Value>> {
        let mut s=self.db.prepare_cached("SELECT email,name FROM contacts WHERE instr(lower(email),lower(?1)) OR instr(lower(name),lower(?1)) ORDER BY stamp DESC LIMIT 7")?;
        Ok(s.query_map([prefix], |r| {
            Ok(json!({"email":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?}))
        })?
        .collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_results(&self, key: &str, ids: &[String], reset: bool) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        if reset {
            tx.execute("DELETE FROM results WHERE query=?", [key])?;
        }
        for id in ids {
            tx.prepare_cached("INSERT OR IGNORE INTO results VALUES(?,?)")?
                .execute(params![key, id])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn check(&self) -> Result<()> {
        let check: String = self.db.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if check != "ok" {
            return Err(anyhow!("Mailbox cache failed integrity check"));
        }
        self.db
            .execute("INSERT INTO mailbox(mailbox) VALUES('integrity-check')", [])?;
        Ok(())
    }
}
