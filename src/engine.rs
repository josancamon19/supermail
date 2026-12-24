//! All local actions are transactions. The two network paths (sync, delivery)
//! do their I/O outside the database lock and can run while the UI reads mail.
use crate::{
    activity::ActivityService,
    demo,
    gmail::{Gmail, ReadDelay, http_status, sync::Sync},
    model::*,
    store::{SavedDraft, Store},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{RecvTimeoutError, SyncSender, sync_channel},
    },
    thread,
    time::Duration,
};

#[derive(Default)]
struct State {
    syncing: bool,
    error: String,
    delivery: String,
    last: i64,
    sent: u64,
    failed: u64,
    drafts_error: String,
    retry_at: i64,
}

pub struct Mailbox {
    pub account: Account,
    pub key: String,
    pub(crate) db: Mutex<Store>,
    pub(crate) gmail: Option<Gmail>,
    pub(crate) tracker: Option<ActivityService>,
    state: Mutex<State>,
    revision: AtomicU64,
    stop: AtomicBool,
    work: SyncSender<()>,
    refresh: SyncSender<bool>,
    pub cloud_drafts: Mutex<()>,
}

impl Mailbox {
    pub fn start(root: Option<&Path>, account: Account) -> Result<Arc<Self>> {
        let db = if let Some(root) = root {
            Store::open(root, account.clone())?
        } else {
            ensure!(
                account.mode == Mode::Demo
                    || (account.mode == Mode::Preview && account.email.is_empty()),
                "Live mail requires a private data directory"
            );
            Store::memory(account.clone())?
        };
        if account.mode == Mode::Demo {
            demo::seed(&db)?;
        }
        let last = db
            .get(if account.mode == Mode::Preview {
                "snapshotAt"
            } else {
                "synced"
            })?
            .and_then(|s| s.parse().ok())
            .unwrap_or_default();
        let client = (account.mode == Mode::Gmail).then(|| Gmail::new(&account));
        let (work, rx) = sync_channel(1);
        let (refresh, updates) = sync_channel(1);
        let mailbox = Arc::new(Self {
            tracker: root.and_then(|root| ActivityService::load(root, &account)),
            account,
            key: random_id(),
            db: Mutex::new(db),
            gmail: client,
            state: Mutex::new(State {
                last,
                ..State::default()
            }),
            revision: AtomicU64::new(1),
            stop: AtomicBool::new(false),
            work,
            refresh,
            cloud_drafts: Mutex::new(()),
        });
        if mailbox.account.mode != Mode::Preview {
            let weak = Arc::downgrade(&mailbox);
            thread::Builder::new()
                .name("outbox".into())
                .spawn(move || {
                    loop {
                        let Some(mail) = weak.upgrade() else { break };
                        if mail.stopped() {
                            break;
                        }
                        let delay = match mail.run_jobs() {
                            Ok(delay) => delay,
                            Err(e) => {
                                mail.state.lock().unwrap().delivery = e.to_string();
                                Duration::from_secs(30)
                            }
                        };
                        drop(mail);
                        if let Err(RecvTimeoutError::Disconnected) = rx.recv_timeout(delay) {
                            break;
                        }
                    }
                })?;
        }
        if mailbox.gmail.is_some() {
            if mailbox.db().needs_search_upgrade()? {
                let weak = Arc::downgrade(&mailbox);
                thread::Builder::new().name("search-index".into()).spawn(move || {
                    thread::sleep(Duration::from_millis(500));
                    let mut first = true;
                    while let Some(mail) = weak.upgrade() {
                        if mail.stopped() {
                            break;
                        }
                        {
                            let db = mail.db();
                            let batch = if first {
                                first = false;
                                db.begin_search_upgrade().map(|_| false)
                            } else {
                                db.search_upgrade_batch()
                            };
                            match batch {
                                Ok(true) => break,
                                Ok(false) => (),
                                Err(_) => {
                                    let _ = db.cancel_search_upgrade();
                                    eprintln!("Search upgrade postponed. Continuing with the current index.");
                                    break;
                                }
                            }
                        }
                        drop(mail);
                        thread::sleep(Duration::from_millis(6));
                    }
                })?;
            }
            // Never make new mail wait behind the full contents of cloud drafts.
            let (draft_requests, draft_queue) = sync_channel::<()>(1);
            let weak = Arc::downgrade(&mailbox);
            thread::Builder::new()
                .name("gmail-drafts".into())
                .spawn(move || {
                    let mut retry = None;
                    loop {
                        match retry {
                            None => {
                                if draft_queue.recv().is_err() {
                                    break;
                                }
                            }
                            Some(delay) => {
                                if let Err(RecvTimeoutError::Disconnected) =
                                    draft_queue.recv_timeout(delay)
                                {
                                    break;
                                }
                            }
                        }
                        let Some(mail) = weak.upgrade() else { break };
                        if mail.stopped() {
                            break;
                        }
                        let _guard = mail.cloud_drafts.lock().unwrap();
                        let result = mail.sync().and_then(|s| s.drafts());
                        retry = result
                            .as_ref()
                            .err()
                            .and_then(|e| e.downcast_ref::<ReadDelay>())
                            .map(|d| d.0 + Duration::from_millis(100));
                        mail.state.lock().unwrap().drafts_error = result
                            .err()
                            .filter(|e| !e.is::<ReadDelay>())
                            .map(|e| e.to_string())
                            .unwrap_or_default();
                    }
                })?;
            let weak = Arc::downgrade(&mailbox);
            thread::Builder::new()
                .name("gmail-sync".into())
                .spawn(move || {
                    let mut manual = true;
                    let mut delay = 3_u64;
                    let mut maintenance = 0_i64;
                    loop {
                        let Some(mail) = weak.upgrade() else { break };
                        if mail.stopped() {
                            break;
                        }
                        mail.state.lock().unwrap().syncing = true;
                        let full = manual || now() >= maintenance;
                        let result = mail.sync().and_then(|s| s.run(full));
                        if full && result.is_ok() {
                            maintenance = now() + 90_000;
                            let _ = draft_requests.try_send(());
                        }
                        {
                            let mut state = mail.state.lock().unwrap();
                            state.syncing = false;
                            match result {
                                Ok(_) => {
                                    state.error.clear();
                                    state.last = now();
                                    delay = 3;
                                    state.retry_at = 0;
                                }
                                Err(e) if e.is::<ReadDelay>() => {
                                    state.error.clear();
                                    delay = e.downcast_ref::<ReadDelay>().unwrap().0.as_secs() + 1;
                                    state.retry_at = now() + (delay * 1000) as i64;
                                }
                                Err(e) => {
                                    state.error = e.to_string();
                                    delay = match http_status(&e) {
                                        Some(403 | 429) => (delay * 2).clamp(30, 180),
                                        _ => (delay * 2).min(60),
                                    };
                                    state.retry_at = now() + (delay * 1000) as i64;
                                }
                            }
                        }
                        drop(mail);
                        manual = match updates.recv_timeout(Duration::from_secs(delay)) {
                            Ok(full) => full,
                            Err(RecvTimeoutError::Timeout) => false,
                            Err(RecvTimeoutError::Disconnected) => break,
                        };
                    }
                })?;
        }
        Ok(mailbox)
    }

    pub fn db(&self) -> MutexGuard<'_, Store> {
        self.db.lock().unwrap()
    }
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.work.try_send(());
        let _ = self.refresh.try_send(false);
    }
    pub fn changed(&self) {
        self.revision.fetch_add(1, Ordering::Relaxed);
        let _ = self.work.try_send(());
    }

    pub fn status(&self) -> Value {
        let s = self.state.lock().unwrap();
        json!({"revision":self.revision.load(Ordering::Relaxed),"syncing":s.syncing,
            "last":s.last,"retryAt":s.retry_at,"draftsError":s.drafts_error,"error":s.error,"delivery":s.delivery,"sent":s.sent,"failed":s.failed})
    }

    pub fn sync(&self) -> Result<Sync<'_>> {
        Ok(Sync {
            gmail: self
                .gmail
                .as_ref()
                .context("Connect Gmail to sync your mailbox")?,
            db: &self.db,
            revision: &self.revision,
            stop: &self.stop,
        })
    }

    pub fn check_mail(&self) {
        let s = self.state.lock().unwrap();
        if self.gmail.is_some() && !s.syncing && now() >= s.retry_at && now() - s.last >= 1000 {
            let _ = self.refresh.try_send(false);
        }
    }

    pub fn refresh(&self) -> Result<()> {
        if self.account.mode == Mode::Preview {
            anyhow::bail!("Sign in to refresh the read-only cache");
        }
        if self.gmail.is_some() {
            self.db().retry_edits()?;
            let _ = self.refresh.try_send(true);
            let _ = self.work.try_send(());
        } else {
            self.state.lock().unwrap().last = now();
        }
        Ok(())
    }

    fn run_jobs(&self) -> Result<Duration> {
        let mut n = 0;
        while !self.stopped() && n < 100 {
            n += 1;
            let at = now();
            if self.db().wake_due(at)? > 0 {
                self.changed();
            }
            let send = self.db().claim_send(at)?;
            if let Some(job) = send {
                self.deliver(job)?;
                self.changed();
                continue;
            }
            let edit = self.db().claim_edit(at)?;
            if let (Some(edit), Some(gmail)) = (edit, &self.gmail) {
                match gmail.modify(&edit.tid, &edit.patch) {
                    Ok(history) => {
                        self.db().finish_edit(&edit, history)?;
                        self.state.lock().unwrap().delivery.clear();
                    }
                    Err(e) if http_status(&e) == Some(404) => self.db().remove_thread(&edit.tid)?,
                    Err(e) => {
                        self.db().fail_edit(&edit, &e.to_string())?;
                        self.state.lock().unwrap().delivery = format!("Changes pending. {}", e);
                        self.revision.fetch_add(1, Ordering::Relaxed);
                        return Ok(Duration::from_secs(5));
                    }
                }
                self.revision.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            break;
        }
        self.db().next_wake()
    }

    fn deliver(&self, mut job: SavedDraft) -> Result<()> {
        let id = job.draft.id.clone();
        let prep = (|| -> Result<Option<Value>> {
            self.db().local_draft_files(&mut job.draft)?;
            let html = if job.draft.track {
                let tracker = self
                    .tracker
                    .as_ref()
                    .context("Tracking is unavailable. Turn off Track and retry.")?;
                let plan = tracker.plan(&self.db, &job.draft)?;
                self.db().register_plan(&id, &plan)?;
                Some(plan.html)
            } else {
                None
            };
            self.gmail
                .as_ref()
                .map(|g| g.prepare_send(&mut job, &self.account, html.as_deref()))
                .transpose()
        })();
        let result = match prep {
            Err(e) => {
                self.db().delivery_error(&id, &e.to_string(), false)?;
                self.state.lock().unwrap().failed += 1;
                return Ok(());
            }
            Ok(Some(message)) => {
                ensure!(!self.stopped(), "Delivery interrupted");
                self.gmail
                    .as_ref()
                    .unwrap()
                    .deliver(message, &job.remote_id)
            }
            Ok(None) => {
                ensure!(self.account.mode == Mode::Demo, "No delivery transport");
                let thread = if job.draft.thread_id.is_empty() {
                    random_id()
                } else {
                    job.draft.thread_id.clone()
                };
                Ok((random_id(), thread))
            }
        };
        match result {
            Ok((mid, tid)) => {
                let committed = self.db().finish_send(&job.draft, &mid, &tid, now());
                if let Err(e) = committed {
                    self.db().delivery_error(
                        &id,
                        "Gmail accepted this message. Verify Sent before retrying.",
                        true,
                    )?;
                    self.state.lock().unwrap().failed += 1;
                    self.revision.fetch_add(1, Ordering::Relaxed);
                    return Err(e);
                }
                self.state.lock().unwrap().sent += 1;
                if self.gmail.is_some() {
                    let _ = self.refresh.try_send(false);
                }
            }
            Err(e) => {
                let uncertain = matches!(http_status(&e), Some(0 | 500..=599));
                let detail = e.to_string();
                self.db().delivery_error(
                    &id,
                    if uncertain {
                        "Delivery was not confirmed. Check Sent before trying again."
                    } else {
                        &detail
                    },
                    uncertain,
                )?;
                self.state.lock().unwrap().failed += 1;
            }
        }
        Ok(())
    }

    pub fn download(&self, tid: &str, mid: &str, id: &str) -> Result<(Attachment, Vec<u8>)> {
        let t = self.db().thread(tid)?;
        let a = t
            .messages
            .into_iter()
            .find(|m| m.id == mid)
            .and_then(|m| m.attachments.into_iter().find(|f| f.id == id))
            .context("Attachment not found")?;
        let bytes = if a.message_id.is_empty() {
            self.db().file(id)?
        } else {
            self.gmail
                .as_ref()
                .context("Sign in to download this file from Gmail")?
                .attachment(&a)?
        };
        Ok((a, bytes))
    }
}

impl Store {
    fn next_wake(&self) -> Result<Duration> {
        let next: Option<i64> = self
            .db
            .prepare_cached(
                "SELECT MIN(t) FROM (
            SELECT MIN(due) t FROM drafts WHERE state='queued'
            UNION ALL SELECT MIN(due) FROM edits e WHERE e.state='queued'
              AND NOT EXISTS (SELECT 1 FROM edits x WHERE x.tid=e.tid AND x.seq<e.seq)
            UNION ALL SELECT MIN(snoozed) FROM threads WHERE snoozed>0
        )",
            )?
            .query_row([], |r| r.get(0))?;
        Ok(Duration::from_millis(
            next.map(|t| (t - now()).clamp(10, 60_000))
                .unwrap_or(60_000) as u64,
        ))
    }
}

#[cfg(test)]
impl Mailbox {
    // A deterministic worker controlled by the loopback REST fixtures. No
    // threads, timers, Keychain access or real data directories are involved.
    pub(crate) fn test_worker(gmail: Gmail, account: Account) -> Self {
        Self {
            db: Mutex::new(Store::memory(account.clone()).unwrap()),
            account,
            key: random_id(),
            gmail: Some(gmail),
            tracker: None,
            state: Mutex::new(State::default()),
            revision: AtomicU64::new(0),
            stop: AtomicBool::default(),
            work: sync_channel(1).0,
            refresh: sync_channel(1).0,
            cloud_drafts: Mutex::new(()),
        }
    }

    pub(crate) fn step(&self) {
        self.run_jobs().unwrap();
    }
}
