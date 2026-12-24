//! Offline, reproducible performance harness. Contains no account paths, OAuth or network code.
use anyhow::{Result, ensure};
use std::{
    hint::black_box,
    path::PathBuf,
    time::{Duration, Instant},
};
use supermail::{
    model::*,
    paths,
    store::{Action, Store},
};

// Machine-readable records are opt-in, alongside the human-readable table.
fn record(value: serde_json::Value) {
    if std::env::var_os("SUPERMAIL_BENCH_RECORDS").is_some() {
        println!("@metric {value}");
    }
}

struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(i: usize, today: i64, mixed: bool) -> Conversation {
    let mut tags = ["INBOX", "IMPORTANT", "STARRED", "UNREAD", "project"]
        .iter()
        .enumerate()
        .filter(|(factor, _)| i % (factor + 1) == 0)
        .map(|(_, s)| s.to_string())
        .collect::<Labels>();
    if mixed && i >= 50 && i % 5 != 0 {
        tags.remove("INBOX");
    }
    let subject = format!(
        "{} update for team {}",
        ["Launch", "Trip", "Product", "Schedule", "Conference"][i % 5],
        i % 117
    );
    let snippet =
        format!("A quick follow-up on the next studio meeting. Bring the deck for session {i}.");
    let id = format!("thread{i}");
    let text = format!(
        "Hi Alex,\n\n{snippet}\n\n{}\n\nThanks,\nSender {}",
        "The morning session will start with a summary of the previous week. ".repeat(8),
        i % 251
    );
    let mut m = Message {
        id: id.clone(),
        date: today - (i * 60000) as i64,
        name: format!("Sender {}", i % 251),
        from: format!("sender{}@example.test", i % 251),
        to: "alex@example.test".into(),
        subject,
        snippet,
        text,
        labels: tags.clone(),
        ..Default::default()
    };
    let mut messages = Vec::new();
    if mixed {
        if i % 10 == 1 {
            for j in (1..=3 + i % 7).rev() {
                messages.push(Message {
                    id: format!("{id}-{j}"),
                    date: m.date - (j * 120000) as i64,
                    text: format!("Earlier reply {j} in thread {i}. {}", m.text),
                    ..m.clone()
                });
            }
        }
        if i % 9 == 0 {
            m.attachments.push(Attachment {
                id: format!("file{i}"),
                message_id: id.clone(),
                content_id: String::new(),
                name: "agenda.pdf".into(),
                mime: "application/pdf".into(),
                size: 32768,
                data: None,
            });
        }
    }
    messages.push(m);
    Conversation {
        id,
        messages,
        labels: tags,
        ..Default::default()
    }
}

fn measure<F: FnMut() -> Result<T>, T>(name: &str, n: usize, mut f: F) -> Result<Duration> {
    let mut results = Vec::with_capacity(n);
    for _ in 0..5 {
        black_box(f()?);
    }
    for _ in 0..n {
        let t = Instant::now();
        black_box(f()?);
        results.push(t.elapsed());
    }
    results.sort();
    let p = |q: usize| results[(q * n).div_ceil(100) - 1];
    let millis = |q| (p(q).as_secs_f64() * 1_000_000.).round() / 1000.;
    record(
        serde_json::json!({"name":name,"samples":n,"p50":millis(50),"p95":millis(95),"p99":millis(99)}),
    );
    println!(
        "{name:<36} {:>9.3} {:>9.3} {:>9.3}",
        p(50).as_secs_f64() * 1000.,
        p(95).as_secs_f64() * 1000.,
        p(99).as_secs_f64() * 1000.
    );
    Ok(p(95))
}

fn main() -> Result<()> {
    let mixed = std::env::var_os("SUPERMAIL_BENCH_MIXED").is_some();
    let n = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(20_000usize);
    ensure!(
        (200..=100_000).contains(&n),
        "Use between 200 and 100000 threads"
    );
    let temp = Temporary(std::env::temp_dir().join(format!("supermail-bench-{}", random_id())));
    paths::private_dir(&temp.0)?;
    let account = Account::demo();
    let db = Store::open(&temp.0, account.clone())?;
    let start = Instant::now();
    let date = now();
    for base in (0..n).step_by(250) {
        let threads = (base..n.min(base + 250))
            .map(|i| fixture(i, date, mixed))
            .collect::<Vec<_>>();
        db.store_threads(&threads)?;
    }
    let indexing = start.elapsed().as_secs_f64();
    ensure!(db.total()? == n as i64, "Incomplete fixture");
    println!(
        "{n} synthetic threads on disk in {:.2}s (mixed={mixed})",
        indexing
    );
    db.check()?;
    drop(db);
    let storage = std::fs::metadata(paths::db_path(&temp.0, &account))?.len();
    let t = Instant::now();
    let db = Store::open(&temp.0, account)?;
    let page = Query {
        limit: 80,
        ..Default::default()
    };
    let headers = db.page(&page)?;
    let data = serde_json::to_vec(&headers)?;
    let reopen = t.elapsed().as_secs_f64() * 1000.;
    record(
        serde_json::json!({"threads":n,"mixed":mixed,"indexMs":(indexing*1000.).round(),
        "threadsPerSecond":(n as f64/indexing).round(),"payloadBytes":data.len(),"cacheBytes":storage,
        "reopenMs":(reopen*1000.).round()/1000.}),
    );
    println!(
        "Reopen + first 80 headers to JSON: {:.3}ms ({} bytes)",
        reopen,
        data.len()
    );
    println!(
        "{:<36} {:>9} {:>9} {:>9}",
        "Operation (milliseconds)", "p50", "p95", "p99"
    );
    let mut worst = Duration::ZERO;
    let mut timed = |d| {
        worst = worst.max(d);
    };
    timed(measure("Inbox: 80 headers + JSON", 300, || {
        Ok(serde_json::to_vec(&db.page(&page)?)?)
    })?);
    timed(measure("List + counts + JSON", 150, || {
        Ok(serde_json::to_vec(
            &serde_json::json!({"page":db.page(&page)?,"counts":db.counts()?,"total":db.total()?,"next":db.get("next:inbox")?}),
        )?)
    })?);
    let mut i = 0;
    timed(measure("Open thread + JSON", 500, || {
        i = (i + 151) % n;
        Ok(serde_json::to_vec(&db.thread(&format!("thread{i}"))?)?)
    })?);
    for term in [
        "s",
        "from:sender",
        "from:sender12 subject:launch",
        "subject:launch",
        "studio",
        "studio before:2000/01/01",
        "label:unassigned",
        "is:unread has:attachment",
        "nomatchxyz987654",
    ] {
        let q = Query {
            text: term.to_string(),
            ..Default::default()
        };
        timed(measure(&format!("Search: {term}"), 75, || db.page(&q))?);
    }
    timed(measure("Unread and queue counts", 250, || db.counts())?);
    for (label, folder) in [
        ("Starred conversations", "starred"),
        ("All mail", "all"),
        ("Label filter", "label:project"),
    ] {
        let query = Query {
            folder: folder.into(),
            limit: 80,
            ..Default::default()
        };
        timed(measure(label, 150, || db.page(&query))?);
    }
    timed(measure("Contact suggestions", 125, || {
        db.contacts("sender2")
    })?);
    let mut draft = Draft {
        id: "bench-draft".into(),
        to: "reader@example.test".into(),
        subject: "Quick note".into(),
        ..Default::default()
    };
    timed(measure("Autosave draft", 125, || {
        draft.text.push_str("one more word ");
        db.save_draft(&draft)
    })?);
    timed(measure("Restore draft", 150, || db.draft(&draft.id))?);
    timed(measure("Format outgoing message", 125, || {
        supermail::gmail::mime::build_mime(&draft, &db.account, None)
    })?);
    timed(measure("Archive then undo (two commits)", 200, || {
        let receipt = db.change(
            &Action {
                kind: "archive".into(),
                ids: vec!["thread2".into()],
                ..Default::default()
            },
            date,
        )?;
        db.undo(&receipt.batch, date + 1)
    })?);
    timed(measure("Bulk archive 50 then undo", 35, || {
        let receipt = db.change(
            &Action {
                kind: "archive".into(),
                ids: (0..50).map(|x| format!("thread{x}")).collect(),
                ..Default::default()
            },
            date,
        )?;
        db.undo(&receipt.batch, date + 1)
    })?);
    println!("All measurements exclude network, WebKit and display time.");
    if std::env::var_os("SUPERMAIL_PERF_GATE").is_some() {
        ensure!(
            worst < Duration::from_millis(100),
            "Local p95 exceeded 100 ms"
        );
    }
    Ok(())
}
