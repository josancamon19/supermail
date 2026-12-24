//! Bounded fan-out for initial fill, history deltas thereafter. The high-water
//! mark advances only after every page of an update has reached SQLite.
use super::{
    Gmail, ReadDelay, Reads, http_status,
    mime::{self, array, number, str_field},
};
use crate::{model::*, store::Store};
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
};

pub struct Sync<'a> {
    pub gmail: &'a Gmail,
    pub db: &'a Mutex<Store>,
    pub revision: &'a AtomicU64,
    pub stop: &'a AtomicBool,
}

// A label operation may touch the entire archive. Only arrivals and
// messages returning to the inbox must be fetched even when uncached.
fn changed(
    h: &Value,
    arrivals: &mut HashSet<String>,
    invalidated: &mut HashSet<String>,
) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    for field in [
        "messagesAdded",
        "messagesDeleted",
        "labelsAdded",
        "labelsRemoved",
    ] {
        for item in array(&h[field]) {
            if let Some(id) = item["message"]["threadId"].as_str() {
                ids.insert(id.into());
                if field == "messagesAdded" {
                    arrivals.insert(id.to_owned());
                }
                if field == "labelsAdded" {
                    let labels = array(&item["labelIds"]);
                    if labels.is_empty() || labels.iter().any(|l| l == "INBOX") {
                        arrivals.insert(id.to_owned());
                    }
                    for label in labels.iter().filter_map(Value::as_str) {
                        let folder = match label {
                            "STARRED" => "starred".to_owned(),
                            "TRASH" => "trash".to_owned(),
                            "SPAM" => "spam".to_owned(),
                            "SENT" => "sent".to_owned(),
                            l if l.starts_with("Label_") => format!("label:{l}"),
                            _ => continue,
                        };
                        invalidated.insert(format!("next:{folder}"));
                    }
                }
            }
        }
    }
    ids
}

impl Sync<'_> {
    fn check(&self) -> Result<()> {
        ensure!(!self.stop.load(Ordering::Acquire), "Sync stopped");
        Ok(())
    }

    fn bump(&self) {
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    fn fetch(&self, ids: &[(String, u64)], force: bool, class: Reads) -> Result<()> {
        self.fetch_tracked(ids, force, class, |_| {})
    }

    fn fetch_tracked(
        &self,
        ids: &[(String, u64)],
        force: bool,
        class: Reads,
        stored: impl Fn(&str) + std::marker::Sync,
    ) -> Result<()> {
        self.check()?;
        let mut pending = Vec::new();
        {
            let db = self.db.lock().unwrap();
            for (id, history) in ids {
                if force || *history == 0 || db.history(id)?.is_none_or(|local| local < *history) {
                    pending.push(id);
                }
            }
        }
        if pending.is_empty() {
            return Ok(());
        }
        let index = AtomicUsize::new(0);
        let fail = AtomicBool::new(false);
        thread::scope(|scope| -> Result<()> {
            let mut workers = vec![];
            for _ in 0..pending.len().min(4) {
                workers.push(scope.spawn(|| -> Result<()> {
                    while !fail.load(Ordering::Acquire) {
                        self.check()?;
                        let Some(id) = pending.get(index.fetch_add(1, Ordering::Relaxed)) else {
                            break;
                        };
                        let result = self.gmail.thread(id, class);
                        self.check()?;
                        match result {
                            Ok(t) if !t.messages.is_empty() => {
                                self.db.lock().unwrap().store_threads(&[t])?;
                            }
                            Ok(_) => self.db.lock().unwrap().remove_thread(id)?,
                            Err(e) if http_status(&e) == Some(404) => {
                                self.db.lock().unwrap().remove_thread(id)?
                            }
                            Err(e) => {
                                fail.store(true, Ordering::Release);
                                return Err(e);
                            }
                        }
                        stored(id);
                        self.bump();
                    }
                    Ok(())
                }));
            }
            for h in workers {
                h.join()
                    .map_err(|_| anyhow!("A Gmail fetch worker stopped"))??;
            }
            Ok(())
        })
    }

    pub fn page(
        &self,
        folder: &str,
        search: &str,
        key: &str,
        cursor: &str,
        force: bool,
    ) -> Result<String> {
        self.check()?;
        let page = self.gmail.list(folder, search, cursor, 20)?;
        self.fetch(&page.ids, force, Reads::Page)?;
        let db = self.db.lock().unwrap();
        if !search.is_empty() {
            let ids = page.ids.into_iter().map(|p| p.0).collect::<Vec<_>>();
            db.add_results(key, &ids, cursor.is_empty())?;
        } else {
            db.set(&format!("next:{folder}"), &page.next)?;
        }
        self.bump();
        Ok(page.next)
    }

    fn initial(&self, expired: bool) -> Result<u64> {
        // Capture *before* listing so that simultaneous new mail is in the next delta.
        let (email, history) = self.gmail.profile()?;
        ensure!(
            self.db
                .lock()
                .unwrap()
                .account
                .email
                .eq_ignore_ascii_case(&email),
            "Google returned a different mailbox"
        );
        let page = self.gmail.list("inbox", "", "", 20)?;
        // Matching history IDs already have full bodies. Reusing a successful
        // fetch makes a partially completed fill cheap to retry after throttling.
        self.fetch(&page.ids, expired, Reads::Inbox)?;
        let first: HashSet<_> = page.ids.into_iter().map(|(id, _)| id).collect();
        let db = self.db.lock().unwrap();
        let tx = db.db.unchecked_transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO recheck(tid) SELECT id FROM threads WHERE history<?",
            [history],
        )?;
        for id in first {
            tx.execute("DELETE FROM recheck WHERE tid=?", [&id])?;
        }
        db.set("next:inbox", &page.next)?;
        tx.commit()?;
        self.bump();
        Ok(history)
    }

    // Repair one stale row per check. Prioritize the inbox and never let a
    // failed repair block the next history cursor or other queued rows.
    fn repair_one(&self) -> Result<()> {
        use rusqlite::OptionalExtension;
        let id: Option<String> = self.db.lock().unwrap().db.query_row(
            "SELECT r.tid FROM recheck r JOIN threads t ON t.id=r.tid
             WHERE after_ms<=? ORDER BY EXISTS(SELECT 1 FROM tags WHERE tid=r.tid AND label='INBOX') DESC, t.stamp DESC LIMIT 1",
            [now()], |r|r.get(0)).optional()?;
        if let Some(id) = id {
            match self.fetch(&[(id.clone(), 0)], true, Reads::Maintenance) {
                Ok(()) => {
                    self.db
                        .lock()
                        .unwrap()
                        .db
                        .execute("DELETE FROM recheck WHERE tid=?", [&id])?;
                }
                Err(e) if e.is::<ReadDelay>() => return Ok(()),
                Err(e) => {
                    self.db.lock().unwrap().db.execute(
                        "UPDATE recheck SET after_ms=? WHERE tid=?",
                        rusqlite::params![now() + 300_000, id],
                    )?;
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    fn delta(&self, since: u64) -> Result<u64> {
        let mut page = String::new();
        let mut ids = HashMap::<String, u64>::new();
        let mut arrivals = HashSet::new();
        let mut invalidated = HashSet::new();
        let latest = loop {
            self.check()?;
            let v = match self.gmail.history(since, &page) {
                Ok(v) => v,
                Err(e) if http_status(&e) == Some(404) => return self.initial(true),
                Err(e) => return Err(e),
            };
            for h in array(&v["history"]) {
                let history = number(&h["id"]);
                for id in changed(h, &mut arrivals, &mut invalidated) {
                    let entry = ids.entry(id).or_default();
                    *entry = (*entry).max(history);
                }
            }
            let next = str_field(&v, "nextPageToken");
            if next.is_empty() {
                break number(&v["historyId"]);
            }
            ensure!(next != page, "Gmail repeated a history page");
            page = next.to_owned();
        };
        ensure!(latest >= since, "Gmail returned an invalid history cursor");
        // A label write can advance local history while a new message is in
        // flight. Always re-read changed threads at least once for this cursor.
        if !ids.is_empty() {
            let mut completed = self
                .db
                .lock()
                .unwrap()
                .get("deltaProgress")?
                .and_then(|v| serde_json::from_str::<(u64, HashMap<String, u64>)>(&v).ok())
                .filter(|(cursor, _)| *cursor == since)
                .map(|(_, v)| v)
                .unwrap_or_default();
            let mut pending: Vec<_> = ids
                .into_iter()
                .filter(|(id, h)| *h == 0 || completed.get(id) != Some(h))
                .collect();
            pending.sort_unstable_by_key(|(id, h)| (!arrivals.contains(id), std::cmp::Reverse(*h)));
            {
                let db = self.db.lock().unwrap();
                let tx = db.db.unchecked_transaction()?;
                for key in invalidated {
                    tx.execute("DELETE FROM settings WHERE key=?", [key])?;
                }
                let mut fetch_count = 0;
                for i in 0..pending.len() {
                    let id = &pending[i].0;
                    if !arrivals.contains(id) {
                        if db.history(id)?.is_none() {
                            continue;
                        }
                        // Keep large metadata-only batches off the critical path.
                        // This durable queue is populated before cursor advancement.
                        if fetch_count >= 8 {
                            tx.execute("INSERT OR IGNORE INTO recheck(tid) VALUES(?)", [id])?;
                            continue;
                        }
                    }
                    pending.swap(i, fetch_count);
                    fetch_count += 1;
                }
                pending.truncate(fetch_count);
                tx.commit()?;
            }
            let n = pending.partition_point(|(id, _)| arrivals.contains(id));
            for chunk in pending[..n].chunks(8) {
                // Workers can finish even if another worker runs out of budget.
                // Record individual successes so a partial batch never restarts
                // from its first thread when slots free up one at a time.
                let stored = Mutex::new(HashSet::new());
                let result = self.fetch_tracked(chunk, true, Reads::Inbox, |id| {
                    stored.lock().unwrap().insert(id.to_owned());
                });
                if pending.len() > 8 || result.is_err() {
                    let done = stored.into_inner().unwrap();
                    completed.extend(chunk.iter().filter(|(id, _)| done.contains(id)).cloned());
                    self.db.lock().unwrap().set(
                        "deltaProgress",
                        &serde_json::to_string(&(since, &completed))?,
                    )?;
                }
                result?;
            }
            // Defer metadata work to keep the history cursor moving.
            if let Err(e) = self.fetch(&pending[n..], true, Reads::Maintenance) {
                if !e.is::<ReadDelay>() {
                    return Err(e);
                }
                let db = self.db.lock().unwrap();
                let tx = db.db.unchecked_transaction()?;
                for (id, _) in &pending[n..] {
                    tx.execute(
                        "INSERT OR IGNORE INTO recheck(tid) SELECT id FROM threads WHERE id=?",
                        [id],
                    )?;
                }
                tx.commit()?;
            }
        }
        Ok(latest)
    }

    pub fn drafts(&self) -> Result<()> {
        let existing = self.db.lock().unwrap().remote_drafts()?;
        let by_remote: HashMap<_, _> = existing
            .iter()
            .map(|(_, id, msg)| (id.as_str(), msg.as_str()))
            .collect();
        let mut seen = HashSet::new();
        let mut cursor = String::new();
        loop {
            self.check()?;
            let v = self.gmail.list_drafts(&cursor)?;
            for item in array(&v["drafts"]) {
                self.check()?;
                let id = str_field(item, "id");
                seen.insert(id.to_string());
                let mid = str_field(&item["message"], "id");
                if by_remote.get(id).is_some_and(|s| *s == mid) {
                    continue;
                }
                let raw = match self.gmail.draft(id) {
                    Ok(raw) => raw,
                    Err(e) if http_status(&e) == Some(404) => continue,
                    Err(e) => return Err(e),
                };
                let draft = mime::parse_draft(&raw)?;
                let msg = &raw["message"];
                let stamp = number(&msg["internalDate"]) as i64;
                self.check()?;
                self.db
                    .lock()
                    .unwrap()
                    .import_draft(&draft, id, str_field(msg, "id"), stamp)?;
                self.bump();
            }
            let next = str_field(&v, "nextPageToken");
            if next.is_empty() {
                break;
            }
            if next == cursor {
                bail!("Gmail repeated a drafts page");
            }
            cursor = next.to_string();
        }
        for (local, remote, _) in existing {
            if !seen.contains(&remote) {
                self.db.lock().unwrap().missing_remote_draft(&local)?;
                self.bump();
            }
        }
        Ok(())
    }

    pub fn run(&self, manual: bool) -> Result<()> {
        self.check()?;
        let since = self
            .db
            .lock()
            .unwrap()
            .get("history")?
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let latest = if since == 0 {
            self.initial(false)?
        } else {
            self.delta(since)?
        };
        self.check()?;
        if manual || since == 0 || latest != since {
            let _labels = self.gmail.label_guard.lock().unwrap();
            let labels = self.gmail.labels()?;
            self.check()?;
            let db = self.db.lock().unwrap();
            if db.replace_labels(&labels)? {
                self.bump();
            }
        }
        if latest != since {
            let db = self.db.lock().unwrap();
            let tx = db.db.unchecked_transaction()?;
            db.set("history", &latest.to_string())?;
            tx.execute("DELETE FROM settings WHERE key='deltaProgress'", [])?;
            tx.commit()?;
        }
        let at = now();
        if self
            .db
            .lock()
            .unwrap()
            .get("synced")?
            .and_then(|s| s.parse::<i64>().ok())
            .is_none_or(|prev| at - prev >= 30_000 || latest != since || manual)
        {
            self.db.lock().unwrap().set("synced", &at.to_string())?;
        }
        if latest == since || since == 0 {
            let retry = self
                .db
                .lock()
                .unwrap()
                .get("repairAfter")?
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            if at >= retry && self.repair_one().is_err() {
                self.db
                    .lock()
                    .unwrap()
                    .set("repairAfter", &(at + 60_000).to_string())?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coalesces_all_history_kinds() {
        let v = serde_json::json!({"history":[{"messagesDeleted":[{"message":{"threadId":"d"}}],
            "messagesAdded":[{"message":{"threadId":"n"}}],"labelsAdded":[{"message":{"threadId":"n"}}]},
            {"labelsRemoved":[{"message":{"threadId":"r"}}]}]});
        assert_eq!(
            array(&v["history"])
                .iter()
                .flat_map(|h| changed(h, &mut HashSet::new(), &mut HashSet::new()))
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["d".into(), "n".into(), "r".into()])
        );
    }
}
