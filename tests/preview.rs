//! Exercise the same preview and account switch code as the native app, using
//! an isolated temporary directory and only example.test addresses.
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
use supermail::{
    app::{App, Request},
    model::{Mode, random_id},
    paths, snapshot,
};

struct PrivateTemp(PathBuf);
impl PrivateTemp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!("supermail-preview-{}", random_id()));
        paths::private_dir(&p).unwrap();
        fs::write(
            p.join("client.json"),
            br#"{"client_id":"test.apps.googleusercontent.com"}"#,
        )
        .unwrap();
        Self(p)
    }
}
impl Drop for PrivateTemp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn snapshot_json() -> Value {
    json!({
        "profile":{"email":"preview@example.test","name":"Preview"},
        "labels":[{"type":"user","id":"Label_1","name":"Reports"}],
        "threads":[{"id":"abc","historyId":"123","messages":[
            {"id":"def","labelIds":["INBOX","UNREAD","Label_1"],"internalDate":"1791000000000",
             "payload":{"mimeType":"text/html","headers":[
                 {"name":"From","value":"Writer <writer@example.test>"},
                 {"name":"Subject","value":"Preview subject"}],
             "body":{"content":"<p>Hello</p><img src='https://blocked.example.test/'><script>external()</script>"}}
            }
        ]}]
    })
}
fn request(app: &App, key: &str, op: &str, args: Value) -> anyhow::Result<Value> {
    app.handle(Request {
        id: 1,
        op: op.into(),
        args,
        key: key.into(),
    })
}
#[test]
fn imports_are_repeatable_and_private() {
    let tmp = PrivateTemp::new();
    let root = &tmp.0;
    let lock = paths::lock(root).unwrap();
    assert!(paths::lock(root).is_err());
    drop(lock);
    let mut v = snapshot_json();
    for _ in 0..2 {
        snapshot::import(root, v.to_string().as_bytes()).unwrap();
    }
    let a = paths::read_account(root).unwrap().unwrap();
    assert_eq!(a.mode, Mode::Preview);
    for p in [paths::db_path(root, &a), root.join("account.json")] {
        assert_eq!(fs::metadata(p).unwrap().permissions().mode() & 0o077, 0);
    }
    assert_eq!(fs::metadata(root).unwrap().permissions().mode() & 0o077, 0);
    v["profile"]["email"] = json!("someone-else@example.test");
    assert!(snapshot::import(root, v.to_string().as_bytes()).is_err());
    snapshot::verify(root).unwrap();
    assert!(snapshot::sync_readonly(root).is_err());
    let app = App::cache_check(root).unwrap();
    let boot = request(&app, "", "boot", Value::Null).unwrap();
    assert_eq!(boot["account"]["mode"], "preview");
    assert_eq!(boot["total"], 1);
    assert_eq!(boot["counts"]["inbox"], 1);
    assert_eq!(boot["labels"][0]["name"], "Reports");
    let key = boot["key"].as_str().unwrap();
    for _ in 0..3 {
        let t = request(&app, key, "thread", json!({"id":"abc"})).unwrap();
        assert_eq!(t["messages"][0]["html"], "<p>Hello</p>");
        assert_eq!(t["messages"][0]["subject"], "Preview subject");
    }
    assert_eq!(
        request(&app, key, "boot", Value::Null).unwrap()["counts"]["inbox"],
        1
    );
}

#[test]
fn preview_rejects_gmail_writes_and_is_isolated_from_demo() {
    let tmp = PrivateTemp::new();
    let root = &tmp.0;
    snapshot::import(root, snapshot_json().to_string().as_bytes()).unwrap();
    let a = paths::read_account(root).unwrap().unwrap();
    let app = App::start(Some(root.clone()), false).unwrap();
    let boot = request(&app, "", "boot", Value::Null).unwrap();
    let key = boot["key"].as_str().unwrap();
    let draft =
        json!({"id":"draft-preview","to":"local@example.test","text":"unsent","subject":"Local"});
    request(&app, key, "saveDraft", draft.clone()).unwrap();
    for (op, args) in [
        ("change", json!({"kind":"seen","ids":["abc"]})),
        ("change", json!({"kind":"archive","ids":["abc"]})),
        ("change", json!({"kind":"trash","ids":["abc"]})),
        ("newLabel", json!({"name":"Example"})),
        ("queue", json!({"draft":draft})),
        ("publish", json!({"id":"draft-preview"})),
        ("remote", json!({"folder":"inbox"})),
        ("sync", json!({})),
        ("removeAccount", json!({"confirm":false})),
    ] {
        assert!(request(&app, key, op, args).is_err(), "{op}");
    }
    assert!(request(&app, key, "switch", json!({"mode":"demo"})).is_err());
    let back = request(&app, "", "boot", Value::Null).unwrap();
    assert_eq!(back["counts"]["drafts"], 1);
    assert_eq!(back["counts"]["outbox"], 0);
    assert_eq!(back["counts"]["inbox"], 1);
    assert_eq!(
        request(&app, key, "draft", json!({"id":"draft-preview"})).unwrap()["draft"]["text"],
        "unsent"
    );
    let result = request(&app, key, "removeAccount", json!({"confirm":true})).unwrap();
    assert_eq!(result["account"]["email"], "");
    assert_eq!(result["total"], 0);
    assert!(!paths::db_path(root, &a).exists());
    assert!(!root.join("account.json").exists());
    assert!(!root.join("demo.sqlite").exists());
}

#[test]
fn discard_is_local_and_reversible_or_requires_the_matching_gmail_version() {
    use supermail::{model::Draft, store::Store};
    let tmp = PrivateTemp::new();
    snapshot::import(&tmp.0, snapshot_json().to_string().as_bytes()).unwrap();
    let profile = paths::read_account(&tmp.0).unwrap().unwrap();
    let db = Store::open(&tmp.0, profile.clone()).unwrap();
    let file = db
        .upload("local", "note.txt", "text/plain", b"keep me")
        .unwrap();
    let draft = Draft {
        id: "local".into(),
        text: "Last edit".into(),
        attachments: vec![file.clone()],
        ..Draft::default()
    };
    db.save_draft(&draft).unwrap();
    db.import_draft(
        &Draft {
            id: "cloud".into(),
            ..Default::default()
        },
        "rd1",
        "v2",
        1,
    )
    .unwrap();
    drop(db);
    let app = App::start(Some(tmp.0.clone()), false).unwrap();
    let boot = request(&app, "", "boot", Value::Null).unwrap();
    let key = boot["key"].as_str().unwrap();
    let call = |op, args| request(&app, key, op, args);
    let list = call("list", json!({"folder":"drafts"})).unwrap();
    let rows = list["page"]["rows"].as_array().unwrap();
    assert_eq!(
        rows.iter().find(|r| r["id"] == "cloud").unwrap()["draftVersion"],
        "v2"
    );
    assert!(
        call("discard", json!({"id":"cloud"}))
            .unwrap_err()
            .to_string()
            .contains("Confirm")
    );
    assert!(
        call(
            "discard",
            json!({"id":"cloud","confirm":true,"version":"v1"})
        )
        .unwrap_err()
        .to_string()
        .contains("changed")
    );
    let result = call("discard", json!({"id":"local"})).unwrap();
    let token = result["undo"].as_str().unwrap();
    assert!(call("draft", json!({"id":"local"})).is_err());
    let restore = json!({"token":token,"restore":true});
    call("finishDiscard", json!({"token":"old"})).unwrap();
    call("finishDiscard", restore.clone()).unwrap();
    assert!(call("finishDiscard", restore).is_err());
    drop(app);
    let db = Store::open(&tmp.0, profile).unwrap();
    assert_eq!(db.draft("cloud").unwrap().remote_message, "v2");
    assert_eq!(db.draft("local").unwrap().draft.text, "Last edit");
    assert_eq!(db.file(&file.id).unwrap(), b"keep me");
}

#[test]
fn draft_labeled_inbox_keeps_the_thread_visible_without_becoming_sent() {
    let tmp = PrivateTemp::new();
    let mut input = snapshot_json();
    let mut previous = input["threads"][0]["messages"][0].clone();
    previous["labelIds"] = json!(["IMPORTANT"]);
    let mut draft = previous.clone();
    draft["labelIds"] = json!(["INBOX", "DRAFT"]);
    draft["id"] = json!("draft-mid");
    draft["internalDate"] = json!("1791000050000");
    let mut ordinary = draft.clone();
    ordinary["id"] = json!("ordinary-mid");
    ordinary["labelIds"] = json!(["DRAFT"]);
    input["threads"][0]["messages"] = json!([previous, draft, ordinary]);
    snapshot::import(&tmp.0, input.to_string().as_bytes()).unwrap();
    let app = App::cache_check(&tmp.0).unwrap();
    let boot = request(&app, "", "boot", Value::Null).unwrap();
    let key = boot["key"].as_str().unwrap();
    assert_eq!(boot["page"]["rows"][0]["count"], 2);
    let thread = request(&app, key, "thread", json!({"id":"abc"})).unwrap();
    assert_eq!(thread["messages"][1]["id"], "draft-mid");
    assert_eq!(thread["messages"][1]["labels"], json!(["DRAFT", "INBOX"]));
    let sent = request(&app, key, "list", json!({"folder":"sent"})).unwrap();
    assert!(sent["page"]["rows"].as_array().unwrap().is_empty());
}

#[test]
fn calendar_cache_is_read_only_and_account_scoped() {
    let temp = PrivateTemp::new();
    let root = &temp.0;
    snapshot::import(root, snapshot_json().to_string().as_bytes()).unwrap();
    let mut v = json!({"email":"someone-else@example.test","start":1780000000000i64,"end":1780100000000i64,"events":[{"summary":"Team","start":{"date":"2026-05-29"},"end":{"date":"2026-05-30"}}]});
    assert!(snapshot::import_calendar(root, v.to_string().as_bytes()).is_err());
    v["email"] = json!("preview@example.test");
    snapshot::import_calendar(root, v.to_string().as_bytes()).unwrap();
    v["events"][0]["start"] = Value::Null;
    assert!(snapshot::import_calendar(root, v.to_string().as_bytes()).is_err());
    let app = App::cache_check(root).unwrap();
    let boot = request(&app, "", "boot", Value::Null).unwrap();
    let key = boot["key"].as_str().unwrap();
    let calendar = request(&app, key, "cachedCalendar", json!({})).unwrap();
    assert!(calendar["updated"].as_i64().unwrap() > 0);
    assert_eq!(calendar["events"][0]["summary"], "Team");
    assert_eq!(calendar["events"].as_array().unwrap().len(), 1);
    assert!(request(&app, key, "calendar", v).is_err());
}

#[test]
fn embedded_images_are_resolved_only_inside_their_message() {
    let temp = PrivateTemp::new();
    let root = &temp.0;
    let mut v = snapshot_json();
    v["threads"][0]["messages"][0]["payload"] = json!({
        "mimeType":"multipart/related","parts":[
        {"mimeType":"text/html","body":{"content":"<table role='presentation'><tr><td style='color:#212121;'>Hi<img src='cid:badge' alt='Badge'><img src='https://example.test/tracker'></td></tr></table>"}},
        {"mimeType":"image/png","filename":"badge.png","headers":[{"name":"Content-ID","value":"<badge>"}],"body":{"data":"iVBORw0KGgo="}},
        {"mimeType":"image/svg+xml","filename":"drawing.svg","headers":[{"name":"Content-ID","value":"<drawing>"}],"body":{"content":"<svg/>"}}
    ]});
    snapshot::import(root, v.to_string().as_bytes()).unwrap();
    let app = App::cache_check(root).unwrap();
    let boot = request(&app, "", "boot", Value::Null).unwrap();
    let key = boot["key"].as_str().unwrap();
    let t = request(&app, key, "thread", json!({"id":"abc"})).unwrap();
    let msg = &t["messages"][0];
    assert_eq!(msg["formatted"], true);
    let html = msg["html"].as_str().unwrap();
    assert!(
        html.contains("cid:badge") && html.contains("color:#212121") && !html.contains("tracker")
    );
    let fetch = |mid: &str, cid: &str| {
        request(
            &app,
            key,
            "inlineImage",
            json!({"thread":"abc","message":mid,"cid":cid}),
        )
    };
    assert_eq!(
        fetch("def", "badge").unwrap(),
        "data:image/png;base64,iVBORw0KGgo="
    );
    assert!(fetch("def", "drawing").is_err());
    assert!(fetch("def", "anything").is_err());
    assert!(fetch("other", "badge").is_err());
}
