//! Gmail REST transport. There are no proxy credentials or application servers.
//! All URLs are built here, regardless of the contents of a message or client file.
pub mod auth;
mod draft_links;
mod html;
pub mod mime;
pub mod sync;
#[cfg(test)]
mod tests;
use crate::{model::*, store::SavedDraft};
use anyhow::{Context, Result, anyhow, bail, ensure};
use mime::{array, number, str_field};
use serde_json::{Value, json};
use std::{error::Error, fmt};
use ureq::Agent;
use url::Url;

const BASE: &str = "https://gmail.googleapis.com/gmail/v1/users/me/";

#[derive(Debug)]
pub struct ApiError(pub u16);

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            0 => "Gmail could not be reached. Check your connection.",
            400 => "Gmail rejected this request. Check the address, labels or search terms.",
            401 => "Google authorization expired. Sign in again.",
            403 => "Gmail denied access. Check your account permissions and API quota.",
            404 => "This item is no longer available in Gmail.",
            409 => "This item changed in Gmail. Refresh to try again.",
            413 => "This message is too large for Gmail.",
            429 => "Gmail is rate limiting requests. Try again in a moment.",
            _ => "Gmail did not confirm this request. Try again later.",
        })
    }
}
impl Error for ApiError {}
pub fn http_status(error: &anyhow::Error) -> Option<u16> {
    error.downcast_ref::<ApiError>().map(|e| e.0)
}

// Never surface a server-provided message, URL, address or token in the UI/log.
fn response_error(status: u16, data: &Value) -> anyhow::Error {
    let reason = data["error"]["errors"][0]["reason"]
        .as_str()
        .unwrap_or_default();
    let error = anyhow!(ApiError(status));
    match reason {
        "rateLimitExceeded" | "userRateLimitExceeded" | "quotaExceeded" => {
            error.context("Google is limiting requests. Wait a minute before trying again.")
        }
        "dailyLimitExceeded" => error.context("The Google API daily quota is exhausted."),
        "insufficientPermissions" | "authError" => {
            error.context("Sign in again and allow access to Gmail.")
        }
        "domainPolicy" => {
            error.context("Your Google Workspace administrator has restricted this app.")
        }
        "accessNotConfigured" => {
            error.context("Enable the Gmail API in your Google Cloud project.")
        }
        "forbidden" => error.context("Google denied this operation for the connected account."),
        _ => error,
    }
}

// These caps share one rolling window. Background downloads yield first,
// then folder/search pages. Reserve eight full threads for incoming mail.
#[derive(Clone, Copy)]
enum Reads {
    Maintenance = 2880,
    Page = 3840,
    Inbox = 4800,
}

#[derive(Debug)]
pub(crate) struct ReadDelay(pub std::time::Duration);
impl fmt::Display for ReadDelay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Downloading mail in batches")
    }
}
impl Error for ReadDelay {}

#[derive(Default)]
struct ReadBudget(std::sync::Mutex<std::collections::VecDeque<(std::time::Instant, u32)>>);
impl ReadBudget {
    fn reserve(&self, cost: u32, class: Reads) -> Result<()> {
        let mut q = self.0.lock().unwrap();
        let now = std::time::Instant::now();
        let window = std::time::Duration::from_secs(60);
        while q
            .front()
            .is_some_and(|(t, _)| now.duration_since(*t) >= window)
        {
            q.pop_front();
        }
        let limit = class as u32;
        let mut total = q.iter().map(|(_, units)| *units).sum::<u32>() + cost;
        if total > limit {
            for (at, units) in q.iter() {
                total -= units;
                if total <= limit {
                    return Err(ReadDelay(window - now.duration_since(*at)).into());
                }
            }
            bail!("Read exceeds the entire download window");
        }
        if cost > 0 {
            q.push_back((now, cost));
        }
        Ok(())
    }
}

pub struct Gmail {
    reads: ReadBudget,
    pub(crate) label_guard: std::sync::Mutex<()>,
    agent: Agent,
    session: auth::Session,
    #[cfg(test)]
    test_base: Option<String>,
}

pub struct ThreadPage {
    pub ids: Vec<(String, u64)>,
    pub next: String,
}

pub fn safe_id(s: &str) -> Result<&str> {
    ensure!(
        !s.is_empty()
            && s.len() < 8192
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-=".contains(&b)),
        "Invalid Gmail identifier"
    );
    Ok(s)
}

impl Gmail {
    pub(crate) fn reset_session(&self) {
        self.session.reset();
    }
    pub fn new(account: &Account) -> Self {
        Self {
            reads: ReadBudget::default(),
            label_guard: std::sync::Mutex::new(()),
            agent: auth::http_agent(),
            session: auth::Session::new(account.email.clone()),
            #[cfg(test)]
            test_base: None,
        }
    }

    fn call(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, &str)],
        data: Option<&Value>,
    ) -> Result<Value> {
        self.request(method, path, query, data, Reads::Maintenance)
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, &str)],
        data: Option<&Value>,
        class: Reads,
    ) -> Result<Value> {
        let base = if path == "calendars/primary/events" && method == "GET" {
            "https://www.googleapis.com/calendar/v3/"
        } else {
            BASE
        };
        #[cfg(test)]
        let base = self.test_base.as_deref().unwrap_or(base);
        let mut url = Url::parse(&format!("{base}{path}"))?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        for attempt in 0..2 {
            if method == "GET" && query.contains(&("format", "full")) {
                let cost = if path.starts_with("threads/") {
                    120
                } else {
                    60
                };
                self.reads.reserve(cost, class)?;
            }
            #[cfg(test)]
            let token = if self.test_base.is_some() {
                String::from("synthetic-test-token")
            } else {
                self.session.access(&self.agent)?
            };
            #[cfg(not(test))]
            let token = self.session.access(&self.agent)?;
            let auth = format!("Bearer {token}");
            let mut response = match method {
                "GET" => self
                    .agent
                    .get(url.as_str())
                    .header("Authorization", auth)
                    .call(),
                "DELETE" => self
                    .agent
                    .delete(url.as_str())
                    .header("Authorization", auth)
                    .call(),
                "POST" => self
                    .agent
                    .post(url.as_str())
                    .header("Authorization", auth)
                    .send_json(data.context("No POST body")?),
                "PUT" => self
                    .agent
                    .put(url.as_str())
                    .header("Authorization", auth)
                    .send_json(data.context("No PUT body")?),
                "PATCH" => self
                    .agent
                    .patch(url.as_str())
                    .header("Authorization", auth)
                    .send_json(data.context("No PATCH body")?),
                _ => bail!("Invalid operation"),
            }
            .map_err(|_| ApiError(0))?;
            let status = response.status().as_u16();
            if status == 401 && attempt == 0 {
                self.session.invalidate(&token);
                continue;
            }
            if !(200..300).contains(&status) {
                let body = response
                    .body_mut()
                    .with_config()
                    .limit(65536)
                    .read_json::<Value>()
                    .unwrap_or_default();
                let detail = response_error(status, &body);
                let operation = match (method, path.split('/').next().unwrap_or_default()) {
                    (_, "calendars") => "Google Calendar",
                    (_, "profile") => "Checking account",
                    ("GET", "threads") if path.contains('/') => "Reading a conversation",
                    ("GET", "threads") => "Listing conversations",
                    (_, "threads") => "Updating a conversation",
                    (_, "history") => "Checking for changes",
                    (_, "labels") => "Gmail labels",
                    (_, "drafts") => "Gmail drafts",
                    _ => "Gmail message",
                };
                let message = format!("{operation} ({status}). {detail}");
                return Err(detail.context(message));
            }
            if status == 204 || method == "DELETE" {
                return Ok(Value::Null);
            }
            return response
                .body_mut()
                .with_config()
                .limit(80 * 1024 * 1024)
                .read_json()
                .map_err(|_| anyhow!(ApiError(502)));
        }
        Err(ApiError(401).into())
    }

    pub fn profile(&self) -> Result<(String, u64)> {
        let profile = self.call("GET", "profile", &[], None)?;
        let history = number(&profile["historyId"]);
        ensure!(history != 0, "Missing Gmail history cursor");
        Ok((str_field(&profile, "emailAddress").to_lowercase(), history))
    }

    pub fn labels(&self) -> Result<Vec<Label>> {
        let data = self.call("GET", "labels", &[], None)?;
        ensure!(
            data["labels"].is_array(),
            "Gmail returned an incomplete list of labels"
        );
        Ok(array(&data["labels"])
            .iter()
            .filter(|l| l["type"] == "user")
            .map(|l| Label {
                id: str_field(l, "id").into(),
                name: str_field(l, "name").into(),
                color: str_field(&l["color"], "backgroundColor").into(),
            })
            .collect())
    }

    pub fn create_label(&self, name: &str) -> Result<Label> {
        let v=self.call("POST","labels",&[],Some(&json!({"name":name,"messageListVisibility":"show","labelListVisibility":"labelShow"})))?;
        let id = safe_id(str_field(&v, "id"))?.into();
        Ok(Label {
            id,
            name: name.into(),
            color: String::new(),
        })
    }

    pub fn rename_label(&self, id: &str, name: &str) -> Result<()> {
        self.call(
            "PATCH",
            &format!("labels/{}", safe_id(id)?),
            &[],
            Some(&json!({"name":name})),
        )?;
        Ok(())
    }

    pub fn delete_label(&self, id: &str) -> Result<()> {
        self.call("DELETE", &format!("labels/{}", safe_id(id)?), &[], None)?;
        Ok(())
    }

    pub fn list(&self, folder: &str, search: &str, page: &str, limit: usize) -> Result<ThreadPage> {
        let count = limit.clamp(1, 100).to_string();
        let mut args = vec![
            ("maxResults", count.as_str()),
            ("fields", "threads(id,historyId),nextPageToken"),
        ];
        if !page.is_empty() {
            args.push(("pageToken", page));
        }
        if !search.is_empty() {
            args.push(("q", search));
            if search.split_whitespace().any(|s| {
                matches!(
                    s.to_ascii_lowercase().as_str(),
                    "in:trash" | "in:spam" | "in:anywhere" | "is:spam" | "is:trash"
                )
            }) {
                args.push(("includeSpamTrash", "true"));
            }
        } else {
            match folder {
                "inbox" | "" => args.push(("labelIds", "INBOX")),
                "sent" => args.push(("labelIds", "SENT")),
                "starred" => args.push(("labelIds", "STARRED")),
                "trash" => args.extend([("labelIds", "TRASH"), ("includeSpamTrash", "true")]),
                "spam" => args.extend([("labelIds", "SPAM"), ("includeSpamTrash", "true")]),
                "archive" => args.push(("q", "-in:inbox -in:trash -in:spam -in:drafts")),
                "event-mail" => args.push(("q", r#"in:inbox {filename:ics from:calendar-notification@google.com from:calendar-notifications@google.com subject:"updated invitation" subject:"canceled event" subject:"cancelled event" "Invitation from Google Calendar"} -in:spam -in:trash"#)),
                "all" => {}
                f if f.starts_with("label:") => args.push(("labelIds", safe_id(&f[6..])?)),
                _ => bail!("This view only uses local mail"),
            }
        }
        let v = self.call("GET", "threads", &args, None)?;
        let ids = array(&v["threads"])
            .iter()
            .map(|t| Ok((safe_id(str_field(t, "id"))?.into(), number(&t["historyId"]))))
            .collect::<Result<_>>()?;
        Ok(ThreadPage {
            ids,
            next: str_field(&v, "nextPageToken").to_owned(),
        })
    }

    fn thread(&self, id: &str, class: Reads) -> Result<Conversation> {
        let raw = self.request(
            "GET",
            &format!("threads/{}", safe_id(id)?),
            &[("format", "full")],
            None,
            class,
        )?;
        ensure!(
            str_field(&raw, "id") == id && raw["messages"].is_array(),
            "Incomplete conversation returned by Gmail"
        );
        mime::parse_thread(&raw)
    }

    pub(crate) fn formatted_thread(&self, id: &str) -> Result<Conversation> {
        self.thread(id, Reads::Maintenance)
    }

    pub fn calendar_events(&self, start: i64, end: i64) -> Result<Vec<Value>> {
        let iso = |t| {
            chrono::DateTime::from_timestamp_millis(t)
                .context("Invalid calendar range")
                .map(|v| v.to_rfc3339())
        };
        let (from, to) = (iso(start)?, iso(end)?);
        let mut cursor = String::new();
        let mut events = Vec::new();
        loop {
            let mut args = vec![
                ("timeMin", from.as_str()),
                ("timeMax", to.as_str()),
                ("singleEvents", "true"),
                ("orderBy", "startTime"),
                ("maxResults", "250"),
                (
                    "fields",
                    "items(summary,start,end,htmlLink,location,hangoutLink,status,colorId,attendees(self,responseStatus)),nextPageToken",
                ),
            ];
            if !cursor.is_empty() {
                args.push(("pageToken", &cursor));
            }
            let page=self.call("GET","calendars/primary/events",&args,None).map_err(|e|match http_status(&e){
                Some(403) => anyhow!("Calendar access was denied. Enable the Calendar API for your Google client and reconnect Calendar."),
                _=>e,
            })?;
            events.extend(
                array(&page["items"])
                    .iter()
                    .filter(|e| {
                        e["status"] != "cancelled"
                            && !array(&e["attendees"])
                                .iter()
                                .any(|a| a["self"] == true && a["responseStatus"] == "declined")
                    })
                    .cloned()
                    .map(|mut e| {
                        if let Some(fields) = e.as_object_mut() {
                            fields.remove("attendees");
                        }
                        e
                    }),
            );
            let next = str_field(&page, "nextPageToken");
            if next.is_empty() {
                break;
            }
            ensure!(
                next != cursor && events.len() < 10000,
                "Too many events in this range"
            );
            cursor = next.into();
        }
        Ok(events)
    }

    pub fn history(&self, since: u64, page: &str) -> Result<Value> {
        let since = since.to_string();
        let mut args = vec![("startHistoryId", since.as_str()), ("maxResults", "200")];
        if !page.is_empty() {
            args.push(("pageToken", page));
        }
        self.call("GET", "history", &args, None)
    }

    pub fn modify(&self, id: &str, patch: &Patch) -> Result<u64> {
        if patch.add.is_empty() && patch.remove.is_empty() {
            return Ok(0);
        }
        let path = format!("threads/{}/modify", safe_id(id)?);
        let body = json!({"addLabelIds":patch.add,"removeLabelIds":patch.remove});
        let result = self.call("POST", &path, &[("fields", "id,historyId")], Some(&body))?;
        Ok(number(&result["historyId"]))
    }

    pub fn attachment(&self, a: &Attachment) -> Result<Vec<u8>> {
        ensure!(
            a.size <= MAX_BYTES,
            "Download larger attachments from Gmail"
        );
        let path = format!(
            "messages/{}/attachments/{}",
            safe_id(&a.message_id)?,
            safe_id(&a.id)?
        );
        let data = self.call("GET", &path, &[], None)?;
        let bytes = mime::unbase64(data["data"].as_str().context("Attachment unavailable")?)?;
        ensure!(
            bytes.len() == a.size,
            "Gmail returned an incomplete attachment"
        );
        Ok(bytes)
    }

    pub fn list_drafts(&self, page: &str) -> Result<Value> {
        let mut args = vec![("maxResults", "100")];
        if !page.is_empty() {
            args.push(("pageToken", page));
        }
        self.call("GET", "drafts", &args, None)
    }

    pub fn draft(&self, id: &str) -> Result<Value> {
        self.call(
            "GET",
            &format!("drafts/{}", safe_id(id)?),
            &[("format", "full")],
            None,
        )
    }

    fn check_version(&self, d: &SavedDraft) -> Result<()> {
        if !d.remote_id.is_empty() {
            let path = format!("drafts/{}", safe_id(&d.remote_id)?);
            let data = self.call(
                "GET",
                &path,
                &[("format", "minimal"), ("fields", "message(id)")],
                None,
            )?;
            ensure!(
                str_field(&data["message"], "id") == d.remote_message,
                "This draft changed in Gmail. Sync before continuing."
            );
        }
        Ok(())
    }

    pub fn discard(&self, d: &SavedDraft) -> Result<()> {
        if !d.remote_id.is_empty() {
            self.check_version(d)?;
            self.call(
                "DELETE",
                &format!("drafts/{}", safe_id(&d.remote_id)?),
                &[],
                None,
            )?;
        }
        Ok(())
    }

    pub fn prepare(&self, d: &mut SavedDraft, account: &Account) -> Result<Value> {
        self.prepare_send(d, account, None)
    }

    pub(crate) fn prepare_send(
        &self,
        d: &mut SavedDraft,
        account: &Account,
        html: Option<&str>,
    ) -> Result<Value> {
        for a in &mut d.draft.attachments {
            if a.data.is_none() {
                a.data = Some(self.attachment(a)?);
            }
        }
        self.check_version(d)?;
        let raw = mime::build_mime(&d.draft, account, html)?;
        let mut message = json!({"raw":raw});
        if !d.draft.thread_id.is_empty() {
            message["threadId"] = json!(safe_id(&d.draft.thread_id)?);
        }
        Ok(message)
    }

    pub fn publish(&self, d: &mut SavedDraft, account: &Account) -> Result<(String, String)> {
        let message = self.prepare(d, account)?;
        let body = json!({"message":message});
        let v = if d.remote_id.is_empty() {
            self.call("POST", "drafts", &[], Some(&body))?
        } else {
            self.call(
                "PUT",
                &format!("drafts/{}", safe_id(&d.remote_id)?),
                &[],
                Some(&body),
            )?
        };
        Ok((
            str_field(&v, "id").to_owned(),
            str_field(&v["message"], "id").to_owned(),
        ))
    }

    /// A failed transport after POST has an unknown outcome. The worker never
    /// repeats an ambiguous send. Gmail does not provide an idempotency key.
    pub fn deliver(&self, message: Value, remote_id: &str) -> Result<(String, String)> {
        let v = if remote_id.is_empty() {
            self.call("POST", "messages/send", &[], Some(&message))?
        } else {
            self.call(
                "POST",
                "drafts/send",
                &[],
                Some(&json!({"id":safe_id(remote_id)?,"message":message})),
            )?
        };
        let id = str_field(&v, "id");
        let tid = str_field(&v, "threadId");
        if id.is_empty() || tid.is_empty() {
            return Err(ApiError(502).into());
        }
        Ok((id.into(), tid.into()))
    }
}
