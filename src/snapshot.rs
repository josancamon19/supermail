//! One-way import of recent Gmail API Thread resources. This path has no access
//! to OAuth tokens or the delivery worker and never marks mail as read.
use crate::{
    gmail::mime::{array, parse_thread, str_field},
    model::*,
    paths,
    store::Store,
};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{io::Read, path::Path};

/// No background workers, send queue, edits or mark-as-read calls are started.
/// OAuth refresh may contact the token endpoint. Every Gmail request is a GET.
pub fn sync_readonly(root: &Path) -> Result<()> {
    use crate::gmail::{Gmail, sync::Sync};
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64},
    };
    let account =
        paths::read_account(root)?.ok_or_else(|| anyhow::anyhow!("No connected account"))?;
    ensure!(
        account.mode == Mode::Gmail,
        "Finish Google sign-in before refreshing the read-only cache"
    );
    {
        let gmail = Gmail::new(&account);
        let db = Mutex::new(Store::open(root, account)?);
        let sync = Sync {
            gmail: &gmail,
            db: &db,
            revision: &AtomicU64::default(),
            stop: &AtomicBool::default(),
        };
        sync.run(true)?;
        sync.drafts()?;
        sync.run(false)?;
    }
    verify(root)
}

pub fn import(root: &Path, reader: impl Read) -> Result<()> {
    let raw: Value = serde_json::from_reader(reader.take(80 * 1024 * 1024))?;
    let email = str_field(&raw["profile"], "email").to_lowercase();
    ensure!(
        email_address::EmailAddress::is_valid(&email) && email != "alex@example.test",
        "Provide a Gmail account"
    );
    let mut name = str_field(&raw["profile"], "name").to_owned();
    if name.is_empty() {
        name = email.split('@').next().unwrap_or_default().to_owned();
    }
    let account = Account {
        email,
        name,
        mode: Mode::Preview,
    };
    if let Some(a) = paths::read_account(root)? {
        ensure!(
            a.email == account.email && a.mode == Mode::Preview,
            "Sign out of the active mailbox before importing a read-only cache"
        );
    }
    let s = Store::open(root, account.clone())?;
    let labels: Vec<Label> = array(&raw["labels"])
        .iter()
        .filter(|l| l["type"] == "user")
        .map(|l| Label {
            id: str_field(l, "id").to_owned(),
            name: str_field(l, "name").to_owned(),
            color: str_field(&l["color"], "backgroundColor").to_owned(),
        })
        .collect();
    let threads = array(&raw["threads"])
        .iter()
        .map(parse_thread)
        .collect::<Result<Vec<_>>>()?;
    ensure!(!threads.is_empty(), "No conversations received");
    s.replace_labels(&labels)?;
    s.store_threads(&threads)?;
    s.set("snapshotAt", &now().to_string())?;
    s.check()?;
    paths::select_account(root, &account)?;
    let messages: usize = threads.iter().map(|t| t.messages.len()).sum();
    let full = threads
        .iter()
        .flat_map(|t| &t.messages)
        .filter(|m| !m.partial)
        .count();
    println!(
        "Read-only import verified. {} conversations in cache, {messages} messages processed ({full} full), {} user labels.",
        s.total()?,
        labels.len()
    );
    Ok(())
}

pub fn verify(root: &Path) -> Result<()> {
    let account =
        paths::read_account(root)?.ok_or_else(|| anyhow::anyhow!("No account connected"))?;
    let s = Store::open(root, account)?;
    s.check()?;
    let page = s.page(&Query::default())?;
    let mut messages = 0;
    for r in &page.rows {
        let t = s.thread(&r.id)?;
        ensure!(
            t.labels == r.labels && r.count == t.messages.len() as i64,
            "Cached metadata mismatch"
        );
        messages += t.messages.len();
    }
    println!(
        "{:?} cache passed SQLite and FTS checks. Loaded {} inbox rows, {} messages, {} cached conversations. No mailbox changes.",
        s.account.mode,
        page.rows.len(),
        messages,
        s.total()?
    );
    Ok(())
}

/// Import a minimal primary-calendar snapshot without starting any Google
/// transport or delivery worker. Account identity is checked before writing.
pub fn import_calendar(root: &Path, input: impl Read) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Export {
        email: String,
        #[serde(flatten)]
        batch: CalendarBatch,
    }
    let account =
        paths::read_account(root)?.ok_or_else(|| anyhow::anyhow!("Connect Gmail first"))?;
    let mut export: Export = serde_json::from_reader(input.take(16 * 1024 * 1024))?;
    ensure!(
        account.email.eq_ignore_ascii_case(&export.email),
        "Calendar belongs to another account"
    );
    export.batch.updated = now();
    let s = Store::open(root, account)?;
    s.cache_calendar(&export.batch)?;
    println!(
        "Cached {} Google Calendar events. No Google writes.",
        export.batch.events.len()
    );
    Ok(())
}
