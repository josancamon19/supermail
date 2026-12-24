use crate::{
    engine::Mailbox,
    gmail::{ReadDelay, auth, mime::safe_mime},
    model::*,
    paths,
    store::Action,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};
use url::Url;

pub struct App {
    root: Option<PathBuf>,
    active: RwLock<Arc<Mailbox>>,
    fallback: Arc<Mailbox>,
    gmail: Mutex<Option<Arc<Mailbox>>>,
    signing_in: Mutex<()>,
    cancel: AtomicBool,
}

#[derive(Deserialize)]
pub struct Request {
    pub id: u64,
    pub op: String,
    #[serde(default)]
    pub args: Value,
    #[serde(default)]
    pub key: String,
}
impl Request {
    pub fn may_wait(&self) -> bool {
        matches!(
            self.op.as_str(),
            "connect"
                | "remote"
                | "download"
                | "refreshActivity"
                | "refreshHtml"
                | "inlineImage"
                | "newLabel"
                | "renameLabel"
                | "deleteLabel"
                | "calendar"
                | "publish"
                | "discard"
                | "openLink"
                | "removeAccount"
                | "syncDrafts"
        )
    }
}
fn arg<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key].as_str().context("Missing request field")
}
fn string(args: &Value, key: &str) -> String {
    args[key].as_str().unwrap_or_default().to_owned()
}
fn value<T: serde::Serialize>(obj: T) -> Result<Value> {
    Ok(serde_json::to_value(obj)?)
}

impl App {
    pub(crate) fn load_fixture(&self, n: usize) -> Result<()> {
        ensure!(
            self.root.is_none() && self.gmail.lock().unwrap().is_none(),
            "Demo only"
        );
        crate::demo::seed_extra(&self.fallback.db(), n)
    }
    /// Renderer diagnostics never construct a live transport, even with a grant.
    pub fn cache_check(path: &Path) -> Result<Arc<Self>> {
        let mut a = paths::read_account(path)?.context("No cached account")?;
        a.mode = Mode::Preview;
        let mailbox = Mailbox::start(Some(path), a)?;
        Ok(Arc::new(Self {
            root: None,
            active: RwLock::new(mailbox.clone()),
            fallback: Self::signed_out()?,
            gmail: Mutex::new(Some(mailbox)),
            signing_in: Mutex::new(()),
            cancel: AtomicBool::new(false),
        }))
    }
    fn signed_out() -> Result<Arc<Mailbox>> {
        Mailbox::start(
            None,
            Account {
                email: String::new(),
                name: "Supermail".into(),
                mode: Mode::Preview,
            },
        )
    }
    pub fn start(root: Option<PathBuf>, only_demo: bool) -> Result<Arc<Self>> {
        ensure!(
            only_demo == root.is_none(),
            "Sample mail is limited to test mode"
        );
        let fallback = if only_demo {
            Mailbox::start(None, Account::demo())?
        } else {
            Self::signed_out()?
        };
        let mut gmail = None;
        if let Some(path) = root.as_ref().filter(|_| !only_demo) {
            if let Some(profile) = paths::read_account(path)? {
                gmail = Some(Mailbox::start(Some(path), profile)?);
            }
        }
        Ok(Arc::new(Self {
            root,
            active: RwLock::new(gmail.as_ref().unwrap_or(&fallback).clone()),
            fallback,
            gmail: Mutex::new(gmail),
            signing_in: Mutex::new(()),
            cancel: AtomicBool::new(false),
        }))
    }
    fn current(&self) -> Arc<Mailbox> {
        self.active.read().unwrap().clone()
    }

    fn list(mail: &Mailbox, q: &Query) -> Result<Value> {
        let db = mail.db();
        let next = db.get(&format!("next:{}", q.folder))?;
        Ok(json!({"page":db.page(q)?,"counts":db.counts()?,"next":next,"total":db.total()?}))
    }

    // Combine the edit receipt and the next visible rows in one IPC trip.
    // A malformed or stale view must never turn a committed edit into a
    // reported failure. The caller can refresh independently if necessary.
    fn updated_view(mail: &Mailbox, view: Option<Query>) -> Value {
        view.and_then(|q| Self::list(mail, &q).ok())
            .unwrap_or(Value::Null)
    }

    fn boot(&self, mail: &Mailbox) -> Result<Value> {
        let saved = self
            .gmail
            .lock()
            .unwrap()
            .as_ref()
            .map(|m| m.account.clone());
        let configured = self.root.as_deref().is_some_and(auth::configured);
        let status = mail.status();
        let db = mail.db();
        let preferences = db
            .get("preferences")?
            .and_then(|p| serde_json::from_str::<Value>(&p).ok())
            .unwrap_or(json!({}));
        Ok(
            json!({"account":mail.account,"key":mail.key,"saved":saved,"configured":configured,
            "trackingReady":mail.tracker.is_some(),
            "hostedActivity":self.root.is_some() && crate::activity::hosted_origin().is_some(),
            "desktop":self.root.is_some(),"calendarConnected":db.get("calendar")?.as_deref()==Some("1"),"preferences":preferences,"counts":db.counts()?,
            "labels":db.visible_labels()?,"page":db.page(&Query::default())?,"next":db.get("next:inbox")?,
            "status":status,"total":db.total()?}),
        )
    }

    pub fn respond(&self, r: Request) -> String {
        let id = r.id;
        let result = match self.handle(r) {
            Ok(v) => json!({"id":id,"data":v}),
            Err(e) if e.is::<ReadDelay>() => {
                let delay = e.downcast_ref::<ReadDelay>().unwrap().0;
                json!({"id":id,"data":{"retryMs":delay.as_millis() as u64 + 100}})
            }
            Err(e) => json!({"id":id,"error":e.to_string()}),
        };
        result.to_string()
    }

    pub fn handle(&self, r: Request) -> Result<Value> {
        let mail = self.current();
        let a = r.args;
        if r.op == "boot" {
            return self.boot(&mail);
        }
        ensure!(
            r.key == mail.key && !mail.stopped(),
            "Mailbox changed. Please try again."
        );
        if mail.account.email.is_empty() {
            ensure!(
                matches!(r.op.as_str(), "connect" | "cancelConnect" | "status"),
                "Connect Gmail to get started"
            );
        }
        match r.op.as_str() {
            "status" => Ok(mail.status()),
            // Typing changes only the visible local results. The status poll
            // and normal list refresh own folder counts and Gmail cursors.
            "searchPage" => {
                let q = Query {
                    folder: "search".into(),
                    text: arg(&a, "text")?.to_owned(),
                    limit: 80,
                    ..Default::default()
                };
                value(mail.db().page(&q)?)
            }
            "list" => Self::list(&mail, &serde_json::from_value(a)?),
            "labels" => value(mail.db().visible_labels()?),
            "thread" => value(mail.db().thread(arg(&a, "id")?)?),
            "activity" | "refreshActivity" => {
                let tid = arg(&a, "id")?;
                if r.op == "refreshActivity" {
                    mail.tracker
                        .as_ref()
                        .context("Activity service unavailable")?
                        .refresh(&mail)
                        .map_err(|_| {
                            anyhow::anyhow!("Activity service unavailable. Showing saved activity.")
                        })?;
                }
                mail.db().activity(tid)
            }
            "refreshHtml" => {
                let id = arg(&a, "id")?;
                let local = mail.db().thread(id)?;
                if !local
                    .messages
                    .iter()
                    .any(|m| !m.formatted && !m.html.is_empty())
                {
                    return value(local);
                }
                let fresh = mail
                    .gmail
                    .as_ref()
                    .context("Connect Gmail to update formatting")?
                    .formatted_thread(id)?;
                ensure!(!mail.stopped(), "Mailbox changed");
                let t = mail.db().upgrade_rendering(&fresh)?;
                value(t)
            }
            "inlineImage" => {
                let tid = arg(&a, "thread")?;
                let mid = arg(&a, "message")?;
                let cid = arg(&a, "cid")?;
                ensure!(!cid.is_empty(), "Missing image reference");
                let file = mail
                    .db()
                    .thread(tid)?
                    .messages
                    .into_iter()
                    .find(|m| m.id == mid)
                    .and_then(|m| m.attachments.into_iter().find(|f| f.content_id == cid))
                    .context("No matching image")?;
                ensure!(
                    file.size <= 2 * 1024 * 1024
                        && matches!(
                            file.mime.as_str(),
                            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
                        ),
                    "Download this attachment to view it"
                );
                let (_, bytes) = mail.download(tid, mid, &file.id)?;
                ensure!(bytes.len() <= 2 * 1024 * 1024, "Image too large");
                Ok(json!(format!(
                    "data:{};base64,{}",
                    file.mime,
                    STANDARD.encode(bytes)
                )))
            }
            "contacts" => value(mail.db().contacts(arg(&a, "query")?)?),
            "change" => {
                let view = a
                    .get("view")
                    .and_then(|v| serde_json::from_value(v.clone()).ok());
                let action: Action = serde_json::from_value(a)?;
                let receipt = mail.db().change(&action, now())?;
                mail.changed();
                let mut response = value(receipt)?;
                response["view"] = Self::updated_view(&mail, view);
                Ok(response)
            }
            "undo" => {
                let view = a
                    .get("view")
                    .and_then(|v| serde_json::from_value(v.clone()).ok());
                mail.db().undo(arg(&a, "batch")?, now())?;
                mail.changed();
                Ok(Self::updated_view(&mail, view))
            }
            "checkMail" => {
                mail.check_mail();
                Ok(Value::Null)
            }
            "sync" => {
                mail.refresh()?;
                Ok(mail.status())
            }
            "remote" => {
                let folder = arg(&a, "folder")?;
                let text = string(&a, "text");
                ensure!(text.len() < 4096, "Search is too long");
                let mut key = string(&a, "searchId");
                if key.is_empty() {
                    key = random_id();
                }
                let next = mail
                    .sync()?
                    .page(folder, &text, &key, &string(&a, "cursor"), false)?;
                Ok(json!({"searchId":key,"next":next}))
            }
            "syncDrafts" => {
                let _lock = mail.cloud_drafts.lock().unwrap();
                mail.sync()?.drafts()?;
                Ok(Value::Null)
            }
            "cachedCalendar" => Ok(mail
                .db()
                .get("googleCalendarCache")?
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .unwrap_or(Value::Null)),
            "calendar" => {
                let start = a["start"].as_i64().context("Missing start")?;
                let end = a["end"].as_i64().context("Missing end")?;
                ensure!(
                    start > 0 && end > start && end - start <= 45 * 86400000,
                    "Choose a valid month"
                );
                ensure!(
                    mail.db().get("calendar")?.as_deref() == Some("1"),
                    "Connect Calendar first"
                );
                let events = mail
                    .gmail
                    .as_ref()
                    .context("Connect Gmail first")?
                    .calendar_events(start, end)?;
                ensure!(!mail.stopped(), "Mailbox changed");
                let batch = CalendarBatch {
                    start,
                    end,
                    events,
                    updated: now(),
                };
                mail.db().cache_calendar(&batch)?;
                value(batch)
            }
            "remind" => {
                let ids: Vec<String> = serde_json::from_value(a["ids"].clone())?;
                mail.db().set_reminders(
                    &ids,
                    a["due"].as_i64().context("Choose a date")?,
                    a["ifNoReply"] == true,
                )?;
                mail.changed();
                Ok(Value::Null)
            }
            "newLabel" | "renameLabel" | "deleteLabel" => {
                ensure!(
                    mail.account.mode != Mode::Preview,
                    "Sign in to manage Gmail labels"
                );
                let _lock = mail.gmail.as_ref().map(|g| g.label_guard.lock().unwrap());
                let mut labels = mail.db().labels()?;
                let existing = if r.op == "newLabel" {
                    None
                } else {
                    let id = arg(&a, "id")?;
                    ensure!(
                        !matches!(
                            id,
                            "INBOX"
                                | "SENT"
                                | "DRAFT"
                                | "UNREAD"
                                | "STARRED"
                                | "IMPORTANT"
                                | "TRASH"
                                | "SPAM"
                        ),
                        "System labels cannot be changed"
                    );
                    Some(
                        labels
                            .iter()
                            .find(|l| l.id == id && !Label::hidden_name(&l.name))
                            .context("This label no longer exists")?
                            .clone(),
                    )
                };
                if r.op == "deleteLabel" {
                    let label = existing.context("Select a label")?;
                    ensure!(
                        a["confirm"] == true && a["name"] == label.name,
                        "Confirm the label name before deleting"
                    );
                    if let Some(g) = &mail.gmail {
                        g.delete_label(&label.id)?;
                    }
                    labels.retain(|l| l.id != label.id);
                    mail.db().replace_labels(&labels)?;
                    mail.changed();
                    return Ok(Value::Null);
                }
                let name = arg(&a, "name")?.trim();
                ensure!(
                    !Label::hidden_name(name),
                    "Superhuman labels are hidden in Supermail"
                );
                ensure!(
                    !name.is_empty()
                        && name.chars().count() <= 225
                        && !name.chars().any(char::is_control),
                    "Enter a label name up to 225 characters"
                );
                ensure!(
                    !labels
                        .iter()
                        .any(|l| l.name.to_lowercase() == name.to_lowercase()
                            && existing.as_ref() != Some(l)),
                    "That label already exists"
                );
                let label = if let Some(mut l) = existing {
                    if let Some(g) = &mail.gmail {
                        g.rename_label(&l.id, name)?;
                    }
                    l.name = name.to_owned();
                    l
                } else if let Some(g) = &mail.gmail {
                    g.create_label(name)?
                } else {
                    Label {
                        id: random_id(),
                        name: name.to_owned(),
                        color: string(&a, "color"),
                    }
                };
                mail.db().add_label(&label)?;
                mail.changed();
                value(label)
            }
            "draft" => value(mail.db().edit_draft(arg(&a, "id")?)?),
            "draftForMessage" => {
                let mid = arg(&a, "message")?;
                value(
                    mail.db()
                        .remote_drafts()?
                        .into_iter()
                        .find(|(_, _, msg)| msg == mid)
                        .map(|(id, _, _)| id),
                )
            }
            "releaseDraft" => {
                mail.db().release_draft(arg(&a, "id")?)?;
                Ok(Value::Null)
            }
            "saveDraft" => {
                let draft: Draft = serde_json::from_value(a)?;
                mail.db().save_draft(&draft)?;
                let counts = mail.db().counts()?;
                Ok(counts)
            }
            "discard" => {
                let _lock = mail.cloud_drafts.lock().unwrap();
                let id = arg(&a, "id")?;
                let mut db = mail.db();
                let draft = db.draft(id)?;
                ensure!(
                    draft.state == "draft",
                    "Cancel delivery before discarding this draft"
                );
                if draft.remote_id.is_empty() {
                    ensure!(
                        a["version"].is_null(),
                        "Draft changed. Refresh Drafts first."
                    );
                    let undo = db.discard_local(draft)?;
                    drop(db);
                    mail.changed();
                    return Ok(json!({"undo":undo}));
                } else {
                    ensure!(a["confirm"] == true, "Confirm Gmail draft deletion first");
                    if let Some(version) = a["version"].as_str() {
                        ensure!(
                            version == draft.remote_message,
                            "Draft changed in Gmail. Refresh Drafts first."
                        );
                    }
                    drop(db);
                    mail.gmail
                        .as_ref()
                        .context("Sign in to discard this Gmail draft")?
                        .discard(&draft)?;
                }
                mail.db().discard_draft(id)?;
                mail.changed();
                Ok(Value::Null)
            }
            "finishDiscard" => {
                let restore = a["restore"] == true;
                mail.db().finish_discard(arg(&a, "token")?, restore)?;
                if restore {
                    mail.changed();
                }
                Ok(Value::Null)
            }
            "keepLocal" => {
                mail.db().keep_local(arg(&a, "id")?)?;
                mail.changed();
                Ok(Value::Null)
            }
            "publish" => {
                let _lock = mail.cloud_drafts.lock().unwrap();
                let mut d = mail.db().draft(arg(&a, "id")?)?;
                ensure!(d.state == "draft", "This draft is being delivered");
                mail.db().local_draft_files(&mut d.draft)?;
                let (remote, msg) = mail
                    .gmail
                    .as_ref()
                    .context("Connect Gmail to publish a draft")?
                    .publish(&mut d, &mail.account)?;
                mail.db().publish_result(&d.draft.id, &remote, &msg)?;
                mail.changed();
                Ok(json!({"remoteId":remote}))
            }
            "queue" => {
                let draft: Draft = serde_json::from_value(a["draft"].clone())?;
                ensure!(
                    !draft.track || mail.tracker.is_some(),
                    "Tracking is unavailable. Turn off Track to send."
                );
                let due = mail
                    .db()
                    .queue_draft(&draft, a["when"].as_i64().unwrap_or(0), now())?;
                mail.changed();
                Ok(json!({"due":due,"id":draft.id}))
            }
            "cancelDelivery" => {
                let d = mail.db().cancel_delivery(arg(&a, "id")?)?;
                mail.changed();
                value(d)
            }
            "upload" => {
                let data = arg(&a, "data")?;
                ensure!(
                    data.len() <= MAX_BYTES * 4 / 3 + 4,
                    "Attachment exceeds 24 MB"
                );
                let bytes = STANDARD.decode(data)?;
                let f = mail.db().upload(
                    arg(&a, "id")?,
                    arg(&a, "name")?,
                    &safe_mime(arg(&a, "mime")?),
                    &bytes,
                )?;
                value(f)
            }
            "download" => {
                let (attachment, data) =
                    mail.download(arg(&a, "thread")?, arg(&a, "message")?, arg(&a, "file")?)?;
                if self.root.is_some() {
                    let name =
                        save_download(&paths::home()?.join("Downloads"), &attachment.name, &data)?;
                    Ok(json!({"saved":name}))
                } else {
                    Ok(json!({"name":clean_name(&attachment.name),"data":STANDARD.encode(data)}))
                }
            }
            "preferences" => {
                ensure!(
                    a.is_object() && a.to_string().len() <= 65_536,
                    "Settings are too large"
                );
                mail.db().set("preferences", &a.to_string())?;
                Ok(Value::Null)
            }
            "openLink" => {
                ensure!(self.root.is_some(), "Open links from the desktop app");
                let u = Url::parse(arg(&a, "url")?)?;
                ensure!(
                    matches!(u.scheme(), "https" | "http")
                        && u.host().is_some()
                        && u.username().is_empty()
                        && u.password().is_none(),
                    "This link is blocked"
                );
                ensure!(
                    Command::new("/usr/bin/open")
                        .arg(u.as_str())
                        .status()?
                        .success(),
                    "Could not open the link"
                );
                Ok(Value::Null)
            }
            "cancelConnect" => {
                self.cancel.store(true, Ordering::Release);
                Ok(Value::Null)
            }
            "connect" => {
                let root = self
                    .root
                    .as_deref()
                    .context("Open Supermail.app to connect your Gmail account")?;
                let _sign = self
                    .signing_in
                    .try_lock()
                    .map_err(|_| anyhow!("Google sign-in is already open"))?;
                self.cancel.store(false, Ordering::Release);
                let hint = paths::read_account(root)?;
                let calendar = a["calendar"] == true;
                let account = auth::authorize_with_calendar(
                    root,
                    a["client"].as_str(),
                    hint.as_ref(),
                    &self.cancel,
                    calendar,
                )?;
                ensure!(!self.cancel.load(Ordering::Acquire), "Sign-in cancelled");
                let next = {
                    let mut saved = self.gmail.lock().unwrap();
                    if let Some(old) = saved.as_ref().filter(|m| m.gmail.is_some()) {
                        // Reuse the workers and DB. Reopening a live outbox could
                        // misclassify an in-flight handoff as an interrupted one.
                        ensure!(
                            old.account.email.eq_ignore_ascii_case(&account.email),
                            "Mailbox changed"
                        );
                        old.gmail.as_ref().unwrap().reset_session();
                        old.refresh()?;
                        old.clone()
                    } else {
                        paths::select_account(root, &account)?;
                        let next = Mailbox::start(Some(root), account)?;
                        if let Some(old) = saved.as_ref() {
                            old.stop();
                        }
                        *saved = Some(next.clone());
                        next
                    }
                };
                next.db()
                    .set("calendar", if calendar { "1" } else { "0" })?;
                if !calendar
                    && next.tracker.is_some()
                    && hint.as_ref().is_none_or(|a| a.mode != Mode::Gmail)
                {
                    if let Some(enabled) = a["track"].as_bool() {
                        let db = next.db();
                        let mut prefs = db
                            .get("preferences")?
                            .and_then(|p| serde_json::from_str::<Value>(&p).ok())
                            .filter(Value::is_object)
                            .unwrap_or(json!({}));
                        prefs["track"] = json!(enabled);
                        db.set("preferences", &prefs.to_string())?;
                    }
                }
                *self.active.write().unwrap() = next.clone();
                self.boot(&next)
            }
            "removeAccount" => {
                ensure!(
                    a["confirm"] == true && mail.account.mode != Mode::Demo,
                    "Confirm account removal first"
                );
                let _sign = self
                    .signing_in
                    .try_lock()
                    .map_err(|_| anyhow!("Finish sign-in before removing an account"))?;
                let root = self.root.as_deref().context("No desktop data directory")?;
                ensure!(
                    !mail.db().has_pending()?,
                    "Wait for pending changes, or cancel scheduled messages first"
                );
                if mail.account.mode == Mode::Gmail {
                    auth::forget(&mail.account.email)?;
                }
                mail.stop();
                *self.active.write().unwrap() = self.fallback.clone();
                *self.gmail.lock().unwrap() = None;
                std::fs::remove_file(root.join("account.json"))?;
                let db = paths::db_path(root, &mail.account);
                // Wait for active readers and the bounded background requests.
                // Never unlink a live SQLite WAL or reuse its path until closed.
                while Arc::strong_count(&mail) > 1 {
                    std::thread::sleep(std::time::Duration::from_millis(30));
                }
                // After closing the last SQLite handle the WAL may already be gone.
                drop(mail);
                for suffix in ["", "-wal", "-shm"] {
                    let mut os = db.clone().into_os_string();
                    os.push(suffix);
                    match std::fs::remove_file(os) {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                        _ => {}
                    }
                }
                self.boot(&self.fallback)
            }
            _ => bail!("Unknown mailbox request"),
        }
    }
}

impl crate::store::Store {
    fn has_pending(&self) -> Result<bool> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM edits) OR EXISTS(SELECT 1 FROM drafts WHERE state NOT IN ('draft','conflict'))",[],|r|r.get(0))?)
    }
}

fn clean_name(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(c,'/'|'\\'|':'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .take(180)
        .collect();
    let mut clean = s.trim().trim_start_matches('.').trim().to_string();
    while clean.len() > 220 {
        clean.pop();
    }
    if clean.is_empty() {
        "attachment".into()
    } else {
        clean
    }
}

fn save_download(dir: &Path, name: &str, bytes: &[u8]) -> Result<String> {
    let name = clean_name(name);
    let (stem, extension) = name
        .rsplit_once('.')
        .map(|(s, x)| (s, format!(".{x}")))
        .unwrap_or((&name, String::new()));
    for i in 0..10_000 {
        let filename = if i == 0 {
            name.clone()
        } else {
            format!("{stem} ({i}){extension}")
        };
        let path = dir.join(&filename);
        match paths::new_file(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(bytes) {
                    let _ = std::fs::remove_file(path);
                    return Err(e.into());
                }
                #[cfg(target_os = "macos")]
                {
                    let tag = format!("0081;{:x};Supermail;{}", now() / 1000, random_id());
                    let _ = Command::new("/usr/bin/xattr")
                        .args(["-w", "com.apple.quarantine", &tag])
                        .arg(&path)
                        .output();
                }
                return Ok(filename);
            }
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists) =>
            {
                continue;
            }
            Err(e) => return Err(e),
        }
    }
    bail!("Could not find an available filename")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_stay_in_downloads() {
        assert_eq!(clean_name("../../evil.txt"), "evil.txt");
        assert_eq!(clean_name(".hidden\u{202e}txt"), "hiddentxt");
        assert_eq!(clean_name(".."), "attachment");
    }
    #[test]
    fn superhuman_labels_stay_in_gmail_and_out_of_the_interface() {
        let app = App::start(None, true).unwrap();
        let mail = app.current();
        let request = |op: &str, args: Value| {
            app.handle(Request {
                id: 1,
                key: mail.key.clone(),
                op: op.to_owned(),
                args,
            })
        };
        let before = mail.db().labels().unwrap();
        for (id, name) in [
            ("hidden", "[Superhuman]"),
            ("child", "[Superhuman]/Done"),
            ("other", "Parent/[SUPERHUMAN]/Later"),
        ] {
            mail.db()
                .add_label(&Label {
                    id: id.into(),
                    name: name.into(),
                    color: String::new(),
                })
                .unwrap();
            assert!(request("deleteLabel", json!({"id":id,"name":name,"confirm":true})).is_err());
        }
        let initial = request("boot", Value::Null).unwrap();
        assert_eq!(initial["labels"], json!(before));
        assert_eq!(request("labels", Value::Null).unwrap(), initial["labels"]);
        assert_eq!(mail.db().labels().unwrap().len(), before.len() + 3);
        assert!(!Label::hidden_name("Superhuman meetup"));
    }

    #[test]
    fn sandbox_has_no_native_access() {
        let app = App::start(None, true).unwrap();
        for op in [
            "connect",
            "openLink",
            "removeAccount",
            "remote",
            "syncDrafts",
        ] {
            assert!(
                app.handle(Request {
                    id: 0,
                    key: app.fallback.key.clone(),
                    op: op.into(),
                    args: json!({"url":"https://example.org","confirm":true,"folder":"inbox"})
                })
                .is_err()
            );
        }
        assert!(
            app.handle(Request {
                id: 0,
                key: "old".into(),
                op: "change".into(),
                args: json!({"kind":"trash","ids":["sample-0"]})
            })
            .is_err()
        );
    }
}
