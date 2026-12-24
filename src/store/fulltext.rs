use super::Store;
use crate::model::Message;
use anyhow::{Context, Result, ensure};
use rusqlite::{Statement, params};
use std::time::{Duration, Instant};

// Prefixes avoid expanding a short query into a scan of every matching word.
const INDEX: &str = "USING fts5(
    sender, recipients, subject, body, content='', contentless_delete=1,
    tokenize='unicode61 remove_diacritics 2', prefix='1 2 3 4 5 6'
)";
const REMOVE: &str = "CREATE TRIGGER IF NOT EXISTS remove_fts AFTER DELETE ON threads BEGIN
    DELETE FROM mailbox WHERE rowid=OLD.doc;
END;";

pub(super) fn index_messages(
    stmt: &mut Statement<'_>,
    doc: i64,
    messages: &[Message],
) -> Result<()> {
    let first = messages.first().context("Thread has no messages")?;
    let mut senders = String::new();
    let mut recipients = String::new();
    let mut body = String::new();
    for m in messages {
        for field in [&m.name, &m.from] {
            senders.push_str(field);
            senders.push(' ');
        }
        for field in [&m.to, &m.cc, &m.bcc] {
            recipients.push_str(field);
            recipients.push(' ');
        }
        body.push_str(&m.text);
        body.push('\n');
        for file in &m.attachments {
            body.push_str(&file.name);
            body.push(' ');
        }
    }
    stmt.execute(params![doc, senders, recipients, first.subject, body])?;
    Ok(())
}

const CLEANUP: &str = "
    DROP TRIGGER IF EXISTS temp.search_insert;
    DROP TRIGGER IF EXISTS temp.search_update;
    DROP TRIGGER IF EXISTS temp.search_delete;
    DROP TABLE IF EXISTS temp.search_pending;";

impl Store {
    pub(super) fn prepare_search_index(&self) -> Result<()> {
        self.db.execute_batch(&format!(
            "CREATE VIRTUAL TABLE IF NOT EXISTS mailbox {INDEX}; {REMOVE}"
        ))?;
        Ok(())
    }

    pub(crate) fn needs_search_upgrade(&self) -> Result<bool> {
        let sql: String = self.db.query_row(
            "SELECT sql FROM sqlite_schema WHERE name='mailbox'",
            [],
            |r| r.get(0),
        )?;
        Ok(!sql.ends_with(INDEX))
    }

    // Keep the current index searchable until an atomic swap. The queue and
    // triggers live on the Store connection only. A quit leaves the original
    // index intact and the next run discards any partial build.
    pub(crate) fn begin_search_upgrade(&self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute_batch(&format!(
            "
            DROP TABLE IF EXISTS mailbox_build;
            CREATE VIRTUAL TABLE mailbox_build {INDEX};
            CREATE TEMP TABLE search_pending(doc INTEGER PRIMARY KEY);
            INSERT INTO search_pending SELECT doc FROM threads ORDER BY doc;
            CREATE TEMP TRIGGER search_insert AFTER INSERT ON main.threads BEGIN
                INSERT INTO search_pending VALUES(NEW.doc);
            END;
            CREATE TEMP TRIGGER search_update AFTER UPDATE OF doc ON main.threads BEGIN
                DELETE FROM mailbox_build WHERE rowid=OLD.doc;
                DELETE FROM search_pending WHERE doc=OLD.doc;
                INSERT INTO search_pending VALUES(NEW.doc);
            END;
            CREATE TEMP TRIGGER search_delete AFTER DELETE ON main.threads BEGIN
                DELETE FROM mailbox_build WHERE rowid=OLD.doc;
                DELETE FROM search_pending WHERE doc=OLD.doc;
            END;
        "
        ))?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn cancel_search_upgrade(&self) -> Result<()> {
        self.db.execute_batch(CLEANUP)?;
        self.db
            .execute_batch("DROP TABLE IF EXISTS mailbox_build;")?;
        Ok(())
    }

    // Release the shared Store lock between short batches, even for long threads.
    pub(crate) fn search_upgrade_batch(&self) -> Result<bool> {
        let start = Instant::now();
        let tx = self.db.unchecked_transaction()?;
        let mut done = Vec::with_capacity(32);
        {
            let mut read = tx.prepare_cached(
                "SELECT p.doc,b.messages FROM search_pending p
                 CROSS JOIN threads t ON t.doc=p.doc CROSS JOIN bodies b ON b.tid=t.id
                 ORDER BY p.doc LIMIT 32",
            )?;
            let mut write = tx.prepare_cached(
                "INSERT INTO mailbox_build(rowid,sender,recipients,subject,body) VALUES(?,?,?,?,?)",
            )?;
            let mut rows = read.query([])?;
            while let Some(row) = rows.next()? {
                let doc = row.get(0)?;
                let messages: Vec<Message> = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
                index_messages(&mut write, doc, &messages)?;
                done.push(doc);
                if start.elapsed() >= Duration::from_millis(4) {
                    break;
                }
            }
        }
        if !done.is_empty() {
            let mut remove = tx.prepare_cached("DELETE FROM search_pending WHERE doc=?")?;
            for doc in done {
                remove.execute([doc])?;
            }
            drop(remove);
            tx.commit()?;
            return Ok(false);
        }

        self.db.flush_prepared_statement_cache();
        let complete: bool = tx.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM search_pending)
             AND (SELECT count(*) FROM mailbox_build)=(SELECT count(*) FROM threads)",
            [],
            |r| r.get(0),
        )?;
        ensure!(complete, "Incomplete search index");
        tx.execute_batch(&format!(
            "
            {CLEANUP}
            DROP TRIGGER remove_fts;
            DROP TABLE mailbox;
            ALTER TABLE mailbox_build RENAME TO mailbox;
            {REMOVE}
        "
        ))?;
        tx.commit()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        demo,
        model::{Account, Attachment, Query},
    };

    fn legacy() -> Result<Store> {
        let s = Store::memory(Account::demo())?;
        assert!(!s.needs_search_upgrade()?);
        let old = INDEX.replace("prefix='1 2 3 4 5 6'", "prefix='2 3'");
        s.db.execute_batch(&format!(
            "DROP TABLE mailbox; CREATE VIRTUAL TABLE mailbox {old};"
        ))?;
        demo::seed_extra(&s, 100)?;
        assert!(s.needs_search_upgrade()?);
        Ok(s)
    }

    fn hits(s: &Store, text: &str) -> Vec<String> {
        s.page(&Query {
            text: text.into(),
            limit: 200,
            ..Default::default()
        })
        .unwrap()
        .rows
        .into_iter()
        .map(|r| r.id)
        .collect()
    }

    #[test]
    fn upgrade_tracks_changes_and_keeps_search_available() -> Result<()> {
        let s = legacy()?;
        let before = hits(&s, "from:wr subject:revi");
        assert_eq!(before.len(), 100);
        s.begin_search_upgrade()?;
        assert!(!s.search_upgrade_batch()?);
        assert_eq!(hits(&s, "from:wr subject:revi"), before);
        // Cover changes to both already indexed and still pending documents,
        // with and without a change of timestamp.
        for i in [99, 0] {
            let mut t = s.thread(&format!("test-{i}"))?;
            t.messages[0].text = "Café".into();
            t.messages[0].date += i;
            t.messages[0].attachments.push(Attachment {
                name: "résumé.pdf".into(),
                ..Default::default()
            });
            s.store_threads(&[t])?;
        }
        s.remove_thread("test-98")?;
        s.remove_thread("test-1")?;
        let mut new = s.thread("test-5")?;
        new.id = "arrived".into();
        new.messages[0].subject = "Incoming".into();
        s.store_threads(&[new])?;
        let changed = hits(&s, "from:wr subject:revi");
        assert_eq!(changed.len(), 98);
        assert_eq!(hits(&s, "cafe resume"), ["test-0", "test-99"]);
        while !s.search_upgrade_batch()? {}
        assert!(!s.needs_search_upgrade()?);
        assert_eq!(hits(&s, "from:wr subject:revi"), changed);
        assert_eq!(hits(&s, "cafe resume"), ["test-0", "test-99"]);
        assert_eq!(hits(&s, "subject:incom"), ["arrived"]);
        s.remove_thread("arrived")?;
        assert!(hits(&s, "subject:incom").is_empty());
        s.check()
    }

    #[test]
    fn upgrade_can_restart_after_discarding_a_partial_build() -> Result<()> {
        let s = legacy()?;
        s.begin_search_upgrade()?;
        assert!(!s.search_upgrade_batch()?);
        s.cancel_search_upgrade()?;
        assert!(s.needs_search_upgrade()?);
        assert_eq!(hits(&s, "review").len(), 100);
        s.begin_search_upgrade()?;
        while !s.search_upgrade_batch()? {}
        assert_eq!(hits(&s, "review").len(), 100);
        assert!(!s.needs_search_upgrade()?);
        s.check()
    }
}
