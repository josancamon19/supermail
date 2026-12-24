use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct DeliveryReport {
    pub origin: String,
    pub recipient: String,
    pub kind: String,
    pub code: String,
}

pub type Labels = BTreeSet<String>;
pub const UNDO_MS: i64 = 8_000;
pub const MAX_FILES: usize = 20;
pub const MAX_BYTES: usize = 24 * 1024 * 1024;

pub fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn random_id() -> String {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).expect("Operating system random source");
    URL_SAFE_NO_PAD.encode(bytes)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Demo,
    Preview,
    Gmail,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Account {
    pub email: String,
    pub name: String,
    pub mode: Mode,
}

impl Account {
    pub fn demo() -> Self {
        Self {
            email: "alex@example.test".into(),
            name: "Test mailbox".into(),
            mode: Mode::Demo,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Attachment {
    /// Local opaque file key, or the Gmail attachment ID if it has not been downloaded yet.
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: usize,
    pub message_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub content_id: String,
    #[serde(skip)]
    pub data: Option<Vec<u8>>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Message {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reports: Vec<DeliveryReport>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
    pub id: String,
    pub date: i64,
    pub from: String,
    pub name: String,
    pub reply_to: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub snippet: String,
    pub text: String,
    pub html: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub formatted: bool,
    pub rfc_id: String,
    pub references: Vec<String>,
    pub labels: Labels,
    pub attachments: Vec<Attachment>,
    pub partial: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub calendar_part: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub history: u64,
    pub messages: Vec<Message>,
    pub labels: Labels,
    pub snoozed: i64,
}

impl Conversation {
    pub fn normalize(&mut self) {
        self.messages.sort_by_key(|m| m.date);
        self.labels = self
            .messages
            .iter()
            .flat_map(|m| m.labels.iter().cloned())
            .collect();
        // Gmail applies labels per message. A single trashed reply must not hide the thread.
        for special in ["TRASH", "SPAM"] {
            if !self.messages.iter().all(|m| m.labels.contains(special)) {
                self.labels.remove(special);
            }
        }
    }
}

/// Half-open UTF-8 byte range in Draft::text. Arbitrary editor HTML never
/// crosses the IPC boundary or reaches an outgoing message.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DraftLink {
    pub start: usize,
    pub end: usize,
    pub url: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Draft {
    pub track: bool,
    pub request_receipt: bool,
    pub id: String,
    pub thread_id: String,
    pub remind_at: i64,
    pub if_no_reply: bool,
    pub in_reply_to: String,
    pub references: Vec<String>,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<DraftLink>,
    pub attachments: Vec<Attachment>,
}

impl Draft {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.id.is_empty()
                && self.id.len() <= 256
                && self
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-=".contains(&c)),
            "Invalid draft identifier"
        );
        for value in [
            &self.to,
            &self.cc,
            &self.bcc,
            &self.subject,
            &self.in_reply_to,
            &self.thread_id,
        ]
        .into_iter()
        .chain(self.references.iter())
        {
            ensure!(
                !value.contains(['\r', '\n', '\0']) && value.len() <= 16_384,
                "Invalid email header"
            );
        }
        ensure!(self.text.len() <= 4_000_000, "Message body is too large");
        self.validate_links()?;
        ensure!(
            self.attachments.len() <= MAX_FILES,
            "Attach at most {MAX_FILES} files"
        );
        let mut size = 0usize;
        for file in &self.attachments {
            size = size.saturating_add(file.size);
            ensure!(
                !file.name.is_empty()
                    && !file.name.contains(['\r', '\n', '\0'])
                    && file.name.len() <= 1024,
                "Invalid filename"
            );
            ensure!(
                file.mime.split('/').count() == 2
                    && file
                        .mime
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"/.+_-".contains(&c)),
                "Invalid attachment type"
            );
        }
        ensure!(size <= MAX_BYTES, "Attachments must total 24 MB or less");
        Ok(())
    }
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Patch {
    pub add: Labels,
    pub remove: Labels,
    pub snoozed: Option<i64>,
}

impl Patch {
    pub fn apply(&self, labels: &mut Labels, until: &mut i64) {
        labels.retain(|l| !self.remove.contains(l));
        labels.extend(self.add.iter().cloned());
        if let Some(v) = self.snoozed {
            *until = v;
        }
    }
    pub fn inverse(&self, labels: &Labels, until: i64) -> Self {
        Self {
            add: self.remove.intersection(labels).cloned().collect(),
            remove: self.add.difference(labels).cloned().collect(),
            snoozed: self.snoozed.map(|_| until),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Label {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub color: String,
}

#[derive(Serialize, Deserialize)]
pub struct CalendarBatch {
    pub start: i64,
    pub end: i64,
    pub events: Vec<serde_json::Value>,
    #[serde(default)]
    pub updated: i64,
}

impl Label {
    pub fn hidden_name(name: &str) -> bool {
        name.to_ascii_lowercase().contains("[superhuman]")
    }
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Query {
    pub folder: String,
    pub split: String,
    pub filter: String,
    pub text: String,
    pub offset: usize,
    pub limit: usize,
    pub remote: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: String,
    pub sender: String,
    pub email: String,
    pub subject: String,
    pub snippet: String,
    pub date: i64,
    pub count: i64,
    pub attached: bool,
    pub labels: Labels,
    pub snoozed: i64,
    pub remind_at: i64,
    pub if_no_reply: bool,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft_version: Option<String>,
    pub error: String,
    pub due: i64,
}

#[derive(Serialize, Default)]
pub struct Page {
    pub rows: Vec<Row>,
    pub more: bool,
}
