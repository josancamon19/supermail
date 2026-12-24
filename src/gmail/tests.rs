//! Local HTTP fixtures exercise the real request builder, transport, MIME and
//! storage together. A test client can only use the loopback server below.
use super::*;
use crate::store::Store;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64},
    },
    thread,
    time::Duration,
};
use tiny_http::{Response, Server};

struct Step(&'static str, &'static str, u16, Value);
struct Request {
    url: Url,
    body: Value,
}
fn get(path: &'static str, data: Value) -> Step {
    Step("GET", path, 200, data)
}
fn account() -> Account {
    Account {
        mode: Mode::Gmail,
        ..Account::demo()
    }
}

fn script(steps: Vec<Step>, run: impl FnOnce(&Gmail)) -> Vec<Request> {
    let server = Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", server.server_addr());
    let gmail = Gmail {
        reads: Default::default(),
        label_guard: Mutex::new(()),
        agent: auth::http_agent(),
        session: auth::Session::new(account().email),
        test_base: Some(base.clone()),
    };
    let handle = thread::spawn(move || {
        let mut received = Vec::new();
        for Step(method, path, status, body) in steps {
            let mut req = server
                .recv_timeout(Duration::from_secs(4))
                .unwrap()
                .expect("Expected a Gmail request");
            assert_eq!(req.method().as_str(), method);
            let url = Url::parse(&base).unwrap().join(req.url()).unwrap();
            assert_eq!(url.path(), path);
            let bearer = req
                .headers()
                .iter()
                .find(|h| h.field.equiv("authorization"))
                .unwrap();
            assert_eq!(bearer.value.as_str(), "Bearer synthetic-test-token");
            let data = if matches!(method, "POST" | "PUT" | "PATCH") {
                serde_json::from_reader(req.as_reader()).unwrap()
            } else {
                Value::Null
            };
            received.push(Request { url, body: data });
            req.respond(Response::from_string(body.to_string()).with_status_code(status))
                .unwrap();
        }
        received
    });
    run(&gmail);
    handle.join().unwrap()
}

fn message(mid: &str) -> Value {
    json!({"id":mid,"threadId":"a","internalDate":"1789200500000","labelIds":["INBOX","UNREAD"],
      "payload":{"mimeType":"text/plain","body":{"data":"aGVsbG8"},"headers":[
          {"name":"From","value":"Someone <someone@example.test>"},
          {"name":"To","value":"alex@example.test"},
          {"name":"Subject","value":"The plan"},
          {"name":"Message-ID","value":"<a@example.test>"}]}})
}
fn conversation(history: &str) -> Value {
    json!({"id":"a","historyId":history,"messages":[message("m")]})
}
fn profile(cursor: &str) -> Step {
    get(
        "/profile",
        json!({"emailAddress":account().email,"historyId":cursor}),
    )
}
fn labels() -> Step {
    get(
        "/labels",
        json!({"labels":[{"id":"INBOX","type":"system"},{"id":"Label_12","name":"Notes","type":"user"}]}),
    )
}
fn query(r: &Request, k: &str) -> String {
    r.url
        .query_pairs()
        .find(|(key, _)| key == k)
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}
fn run(gmail: &Gmail, db: &Mutex<Store>) -> Result<()> {
    sync::Sync {
        gmail,
        db,
        revision: &AtomicU64::default(),
        stop: &AtomicBool::default(),
    }
    .run(false)
}

#[test]
fn first_fill_paged_delta_and_expired_cursor() {
    let db = Mutex::new(Store::memory(account()).unwrap());
    let page = || {
        get(
            "/threads",
            json!({"threads":[{"id":"a","historyId":"47"}],"nextPageToken":"p+1"}),
        )
    };
    let seen = script(
        vec![
            profile("50"),
            page(),
            get("/threads/a", conversation("47")),
            labels(),
            get(
                "/history",
                json!({"history":[{"messagesAdded":[{"message":{"threadId":"a"}}]}],"nextPageToken":"next"}),
            ),
            get(
                "/history",
                json!({"history":[{"labelsAdded":[{"message":{"threadId":"a"}}]}],"historyId":"62"}),
            ),
            get("/threads/a", conversation("59")),
            labels(),
            Step("GET", "/history", 404, json!({})),
            profile("70"),
            page(),
            get("/threads/a", conversation("68")),
            labels(),
            get(
                "/history",
                json!({"history":[{"messagesDeleted":[{"message":{"threadId":"a"}}]}],"historyId":"75"}),
            ),
            Step("GET", "/threads/a", 404, json!({})),
            labels(),
        ],
        |gmail| {
            for (cursor, id) in [
                ("50", Some(47)),
                ("62", Some(59)),
                ("70", Some(68)),
                ("75", None),
            ] {
                run(gmail, &db).unwrap();
                let store = db.lock().unwrap();
                assert_eq!(store.get("history").unwrap().unwrap(), cursor);
                assert_eq!(store.history("a").unwrap(), id);
                assert_eq!(store.get("next:inbox").unwrap().unwrap(), "p+1");
                assert_eq!(store.labels().unwrap().len(), 1);
                assert_eq!(store.counts().unwrap()["inbox"], u8::from(id.is_some()));
                store.check().unwrap();
            }
        },
    );
    assert_eq!(query(&seen[1], "labelIds"), "INBOX");
    assert_eq!(query(&seen[4], "startHistoryId"), "50");
    assert_eq!(query(&seen[5], "pageToken"), "next");
}

#[test]
fn failed_refresh_is_resumable_and_reconciles_snapshot() {
    let db = Mutex::new(Store::memory(account()).unwrap());
    db.lock()
        .unwrap()
        .store_threads(&[mime::parse_thread(&conversation("10")).unwrap()])
        .unwrap();
    script(
        vec![
            profile("50"),
            get("/threads", json!({})),
            labels(),
            get("/threads/a", conversation("48")),
            get(
                "/history",
                json!({"history":[{"labelsRemoved":[{"message":{"threadId":"a"}}]}],"historyId":"60"}),
            ),
            Step("GET", "/threads/a", 429, json!({})),
            get("/history", json!({"historyId":"60"})),
            Step("GET", "/labels", 503, json!({})),
            get("/history", json!({"historyId":"60"})),
            labels(),
        ],
        |gmail| {
            run(gmail, &db).unwrap();
            assert_eq!(db.lock().unwrap().history("a").unwrap(), Some(48));
            for error in [429, 503] {
                assert_eq!(http_status(&run(gmail, &db).unwrap_err()), Some(error));
                assert_eq!(db.lock().unwrap().get("history").unwrap().unwrap(), "50");
            }
            run(gmail, &db).unwrap();
            assert_eq!(db.lock().unwrap().get("history").unwrap().unwrap(), "60");
        },
    );
}

#[test]
fn labels_attachments_and_query_encoding() {
    let requests = script(
        vec![
            get("/threads", json!({"threads":[]})),
            get("/threads", json!({})),
            Step("POST", "/labels", 200, json!({"id":"Label_41"})),
            Step(
                "POST",
                "/threads/a/modify",
                200,
                json!({"id":"a","historyId":"99"}),
            ),
            get("/messages/m/attachments/att-2", json!({"data":"aGVsbG8="})),
        ],
        |gmail| {
            assert!(gmail.thread("../profile", Reads::Page).is_err());
            gmail
                .list("all", "subject:fish & chips", "a+b==", 700)
                .unwrap();
            gmail.list("all", "in:trash", "", 0).unwrap();
            let l = gmail.create_label("Archive 2026").unwrap();
            let patch = Patch {
                add: Labels::from([l.id]),
                remove: Labels::from(["INBOX".into()]),
                ..Default::default()
            };
            assert_eq!(gmail.modify("a", &patch).unwrap(), 99);
            let a = Attachment {
                message_id: "m".into(),
                id: "att-2".into(),
                size: 5,
                ..Default::default()
            };
            assert_eq!(gmail.attachment(&a).unwrap(), b"hello");
        },
    );
    assert_eq!(query(&requests[0], "q"), "subject:fish & chips");
    assert_eq!(query(&requests[0], "pageToken"), "a+b==");
    assert_eq!(query(&requests[0], "includeSpamTrash"), "");
    assert_eq!(query(&requests[0], "maxResults"), "100");
    assert_eq!(query(&requests[1], "includeSpamTrash"), "true");
    assert_eq!(
        requests[3].body,
        json!({"addLabelIds":["Label_41"],"removeLabelIds":["INBOX"]})
    );
}

#[test]
fn draft_version_checks_publication_delivery_and_reply_headers() {
    let db = Store::memory(account()).unwrap();
    let draft = Draft {
        id: "compose-1".into(),
        thread_id: "a".into(),
        in_reply_to: "a@example.test".into(),
        to: "someone@example.test".into(),
        subject: "Re: The plan".into(),
        text: "Yes please.".into(),
        ..Default::default()
    };
    db.save_draft(&draft).unwrap();
    let mut saved = db.draft(&draft.id).unwrap();
    let version = |mid: &str| json!({"id":"r-1","message":{"id":mid}});
    let steps = vec![
        Step("POST", "/drafts", 200, version("m1")),
        get("/drafts/r-1", version("m1")),
        Step("PUT", "/drafts/r-1", 200, version("m2")),
        get("/drafts/r-1", version("m3")),
        get("/drafts/r-1", version("m2")),
        Step(
            "POST",
            "/drafts/send",
            200,
            json!({"id":"m-send","threadId":"a"}),
        ),
        Step(
            "POST",
            "/messages/send",
            200,
            json!({"id":"m-new","threadId":"b"}),
        ),
        get("/drafts/r-1", version("m2")),
        Step("DELETE", "/drafts/r-1", 204, Value::Null),
    ];
    let req = script(steps, |g| {
        (saved.remote_id, saved.remote_message) = g.publish(&mut saved, &account()).unwrap();
        (saved.remote_id, saved.remote_message) = g.publish(&mut saved, &account()).unwrap();
        assert!(g.discard(&saved).is_err());
        let prepared = g.prepare(&mut saved, &account()).unwrap();
        assert_eq!(
            g.deliver(prepared.clone(), &saved.remote_id).unwrap().0,
            "m-send"
        );
        assert_eq!(g.deliver(prepared, "").unwrap().0, "m-new");
        g.discard(&saved).unwrap();
    });
    assert_eq!(req[5].body["id"], "r-1");
    let raw = &req[5].body["message"];
    assert_eq!(raw["threadId"], "a");
    let bytes = mime::unbase64(raw["raw"].as_str().unwrap()).unwrap();
    let parsed = mail_parser::MessageParser::default().parse(&bytes).unwrap();
    assert_eq!(parsed.subject(), Some("Re: The plan"));
    assert_eq!(parsed.in_reply_to().as_text(), Some("a@example.test"));
    assert_eq!(parsed.body_text(0).unwrap().trim(), "Yes please.");
}

#[test]
fn remote_draft_conflict_keeps_both() {
    let db = Mutex::new(Store::memory(account()).unwrap());
    let version = |id: &str| json!({"id":"r-1","message":message(id)});
    let list = |id: &str| get("/drafts", json!({"drafts":[version(id)]}));
    script(
        vec![
            list("m1"),
            get("/drafts/r-1", version("m1")),
            list("m1"),
            list("m2"),
            get("/drafts/r-1", version("m2")),
            list("m2"),
            get("/drafts/r-1", version("m2")),
            get("/drafts", json!({})),
        ],
        |g| {
            let s = sync::Sync {
                gmail: g,
                db: &db,
                revision: &AtomicU64::default(),
                stop: &AtomicBool::default(),
            };
            s.drafts().unwrap();
            s.drafts().unwrap();
            let id = "gmail-r-1";
            let mut d = db.lock().unwrap().draft(id).unwrap().draft;
            d.text = "edited here".into();
            db.lock().unwrap().save_draft(&d).unwrap();
            s.drafts().unwrap();
            assert_eq!(db.lock().unwrap().draft(id).unwrap().state, "conflict");
            db.lock().unwrap().keep_local(id).unwrap();
            s.drafts().unwrap();
            assert_eq!(db.lock().unwrap().counts().unwrap()["drafts"], 2);
            s.drafts().unwrap();
            assert_eq!(db.lock().unwrap().counts().unwrap()["drafts"], 1);
        },
    );
}

#[test]
fn authorization_retry_is_bounded_and_uncertain_delivery_is_not_replayed() {
    script(
        vec![
            Step("GET", "/profile", 401, json!({})),
            Step("GET", "/profile", 401, json!({})),
            Step("POST", "/messages/send", 503, json!({})),
            profile("19"),
        ],
        |g| {
            assert_eq!(http_status(&g.profile().unwrap_err()), Some(401));
            assert_eq!(
                http_status(&g.deliver(json!({"raw":"synthetic"}), "").unwrap_err()),
                Some(503)
            );
            assert_eq!(g.profile().unwrap().1, 19);
        },
    );
}

#[test]
#[ignore = "optional network check, unauthenticated GET without account data"]
fn google_tls_without_credentials() {
    let response = auth::http_agent()
        .get(&format!("{BASE}profile"))
        .call()
        .unwrap();
    assert!(matches!(response.status().as_u16(), 401 | 403));
}

fn worker(g: &Gmail) -> crate::engine::Mailbox {
    let base = g.test_base.as_ref().unwrap();
    assert!(base.starts_with("http://127.0.0.1:"));
    crate::engine::Mailbox::test_worker(
        Gmail {
            reads: Default::default(),
            label_guard: Mutex::new(()),
            agent: g.agent.clone(),
            session: auth::Session::new(account().email),
            test_base: Some(base.clone()),
        },
        account(),
    )
}

#[test]
fn worker_delivers_once_and_requires_review_on_failures() {
    let req = script(
        vec![
            Step("POST", "/messages/send", 503, json!({})),
            Step("POST", "/messages/send", 400, json!({})),
            Step(
                "POST",
                "/messages/send",
                200,
                json!({"id":"ok","threadId":"b"}),
            ),
        ],
        |g| {
            let m = worker(g);
            for (id, state) in [
                ("ambiguous", "uncertain"),
                ("rejected", "failed"),
                ("delivered", "sent"),
            ] {
                let mut d = Draft {
                    id: id.into(),
                    subject: "Test mail".into(),
                    to: "demo@example.test".into(),
                    text: "Hello".into(),
                    ..Default::default()
                };
                d.attachments.push(
                    m.db()
                        .upload(id, "plan.txt", "text/plain", b"test")
                        .unwrap(),
                );
                m.db().queue_draft(&d, 0, 1).unwrap();
                m.step();
                m.step();
                if state == "sent" {
                    let s = m.db();
                    assert!(s.draft(id).is_err());
                    let t = s.thread("b").unwrap();
                    assert_eq!(t.messages.len(), 1);
                    assert_eq!(t.messages[0].id, "ok");
                    assert!(t.labels.contains("SENT"));
                    assert_eq!(s.file(&t.messages[0].attachments[0].id).unwrap(), b"test");
                } else {
                    assert_eq!(m.db().draft(id).unwrap().state, state);
                }
            }
            assert_eq!(m.status()["sent"], 1);
            assert_eq!(m.status()["failed"], 2);
            assert_eq!(m.db().counts().unwrap()["outbox"], 2);
        },
    );
    assert_eq!(req.len(), 3);
    for r in req {
        let mime = mime::unbase64(r.body["raw"].as_str().unwrap()).unwrap();
        let parsed = mail_parser::MessageParser::default().parse(&mime).unwrap();
        assert_eq!(parsed.attachment(0).unwrap().contents(), b"test");
    }
}

#[test]
fn worker_retries_edits_in_order_and_handles_deleted_conversations() {
    use crate::store::Action;
    let req = script(
        vec![
            Step("POST", "/threads/a/modify", 429, json!({})),
            Step("POST", "/threads/a/modify", 200, json!({"historyId":"60"})),
            Step("POST", "/threads/a/modify", 200, json!({"historyId":"62"})),
            Step("POST", "/threads/a/modify", 404, json!({})),
        ],
        |g| {
            let m = worker(g);
            m.db()
                .store_threads(&[mime::parse_thread(&conversation("42")).unwrap()])
                .unwrap();
            let apply = |kind: &str| {
                m.db()
                    .change(
                        &Action {
                            ids: vec!["a".into()],
                            kind: kind.into(),
                            ..Default::default()
                        },
                        1,
                    )
                    .unwrap()
            };
            apply("archive");
            apply("star");
            m.step();
            assert_eq!(m.db().counts().unwrap()["pending"], 1);
            assert!(!m.status()["delivery"].as_str().unwrap().is_empty());
            m.refresh().unwrap();
            m.step();
            assert_eq!(m.db().counts().unwrap()["pending"], 0);
            assert_eq!(m.db().history("a").unwrap(), Some(62));
            assert_eq!(m.status()["delivery"], "");
            apply("trash");
            m.step();
            assert_eq!(m.db().total().unwrap(), 0);
        },
    );
    assert_eq!(req[0].body, req[1].body);
    assert_eq!(req[2].body["addLabelIds"][0], "STARRED");
}

#[test]
fn open_draft_keeps_original_version_until_editor_releases_it() {
    let db = Store::memory(account()).unwrap();
    let mut d = Draft {
        id: "gmail-r-1".into(),
        text: "Original".into(),
        ..Default::default()
    };
    db.import_draft(&d, "r-1", "m1", 101).unwrap();
    let open = db.edit_draft(&d.id).unwrap();
    d.text = "Cloud edit".into();
    db.import_draft(&d, "r-1", "m2", 102).unwrap();
    db.missing_remote_draft(&d.id).unwrap();
    assert_eq!(db.draft(&d.id).unwrap().remote_message, "m1");
    let mut local = open.draft;
    local.text = "Local edit".into();
    db.save_draft(&local).unwrap();
    db.release_draft(&d.id).unwrap();
    db.import_draft(&d, "r-1", "m2", 102).unwrap();
    let result = db.draft(&d.id).unwrap();
    assert_eq!(result.state, "conflict");
    assert_eq!(result.draft.text, "Local edit");
}

#[test]
fn remote_label_management_and_paginated_read_only_calendar() {
    let seen = script(
        vec![
            Step(
                "PATCH",
                "/labels/Label_12",
                200,
                json!({"id":"Label_12","name":"Weekend"}),
            ),
            Step("DELETE", "/labels/Label_12", 204, Value::Null),
            get(
                "/calendars/primary/events",
                json!({"items":[{"summary":"Planning","start":{"date":"2026-12-19"}}],"nextPageToken":"next"}),
            ),
            get(
                "/calendars/primary/events",
                json!({"items":[{"summary":"Cancelled","status":"cancelled"},{"summary":"Declined","attendees":[{"self":true,"responseStatus":"declined"}]},{"summary":"Check-in","attendees":[{"self":false,"responseStatus":"declined"}]}]}),
            ),
        ],
        |g| {
            assert!(g.rename_label("../test", "Example").is_err());
            g.rename_label("Label_12", "Weekend").unwrap();
            g.delete_label("Label_12").unwrap();
            let events = g.calendar_events(1797638400000, 1797724800000).unwrap();
            assert_eq!(events.len(), 2);
            assert_eq!(events[0]["summary"], "Planning");
            assert_eq!(events[1]["summary"], "Check-in");
            assert!(events[1].get("attendees").is_none());
        },
    );
    assert_eq!(seen[0].body, json!({"name":"Weekend"}));
    assert_eq!(query(&seen[2], "singleEvents"), "true");
    assert_eq!(query(&seen[3], "pageToken"), "next");
}

#[test]
fn slow_snapshot_repair_cannot_block_live_history() {
    let db = Mutex::new(Store::memory(account()).unwrap());
    db.lock()
        .unwrap()
        .store_threads(&[mime::parse_thread(&conversation("10")).unwrap()])
        .unwrap();
    script(
        vec![
            profile("50"),
            get("/threads", json!({})),
            labels(),
            Step(
                "GET",
                "/threads/a",
                403,
                json!({"error":{"errors":[{"reason":"userRateLimitExceeded"}]}}),
            ),
            get(
                "/history",
                json!({"historyId":"51","history":[{"id":"51","messagesAdded":[{"message":{"threadId":"a"}}]}]}),
            ),
            get("/threads/a", conversation("51")),
            labels(),
            get("/history", json!({"historyId":"51"})),
        ],
        |g| {
            run(g, &db).unwrap();
            assert_eq!(
                db.lock().unwrap().get("history").unwrap().as_deref(),
                Some("50")
            );
            run(g, &db).unwrap();
            assert_eq!(db.lock().unwrap().history("a").unwrap(), Some(51));
            run(g, &db).unwrap();
        },
    );
}

#[test]
fn read_budget_preserves_capacity_for_send_and_recovers() {
    let b = ReadBudget::default();
    for _ in 0..24 {
        b.reserve(120, Reads::Maintenance).unwrap();
    }
    let delay = b.reserve(60, Reads::Maintenance).unwrap_err();
    assert_eq!(http_status(&delay), None);
    assert!(delay.downcast_ref::<ReadDelay>().unwrap().0.as_secs() >= 58);
    for _ in 0..8 {
        b.reserve(120, Reads::Page).unwrap();
    }
    assert!(b.reserve(120, Reads::Page).is_err());
    for _ in 0..8 {
        b.reserve(120, Reads::Inbox).unwrap();
    }
    assert!(b.reserve(120, Reads::Inbox).is_err());
    for (t, _) in b.0.lock().unwrap().iter_mut() {
        *t -= Duration::from_secs(61);
    }
    b.reserve(120, Reads::Maintenance).unwrap();
}

#[test]
fn label_sweeps_do_not_download_uncached_archive_or_hide_arrivals() {
    let db = Mutex::new(Store::memory(account()).unwrap());
    db.lock().unwrap().set("history", "50").unwrap();
    db.lock()
        .unwrap()
        .set("next:label:Label_12", "old-page")
        .unwrap();
    let removals = (0..1000)
        .map(|n| json!({"message":{"threadId":format!("old{n}")},"labelIds":["Label_removed"]}))
        .collect::<Vec<_>>();
    script(
        vec![
            get(
                "/history",
                json!({"historyId":"75","history":[
                    {"id":"60","labelsRemoved":removals},
                    {"id":"61","labelsAdded":[{"message":{"threadId":"archived"},"labelIds":["Label_12"]}]},
                    {"id":"70","labelsAdded":[{"message":{"threadId":"a"},"labelIds":["INBOX"]}]}
                ]}),
            ),
            get("/threads/a", conversation("70")),
            labels(),
        ],
        |g| {
            run(g, &db).unwrap();
            let s = db.lock().unwrap();
            assert_eq!(s.total().unwrap(), 1);
            assert_eq!(s.get("history").unwrap().as_deref(), Some("75"));
            assert_eq!(s.get("next:label:Label_12").unwrap(), None);
        },
    );
}

#[test]
fn busy_downloads_yield_to_arrivals_and_queue_old_metadata() {
    let db = Mutex::new(Store::memory(account()).unwrap());
    db.lock().unwrap().set("history", "50").unwrap();
    let mut old = conversation("45");
    old["id"] = json!("old");
    old["messages"][0]["id"] = json!("oldmsg");
    old["messages"][0]["threadId"] = json!("old");
    db.lock()
        .unwrap()
        .store_threads(&[mime::parse_thread(&old).unwrap()])
        .unwrap();
    script(
        vec![
            get(
                "/history",
                json!({"history":[{"id":"51","labelsRemoved":[{"message":{"threadId":"old"}}]},
                        {"id":"52","messagesAdded":[{"message":{"threadId":"a"}}]}],"historyId":"52"}),
            ),
            get("/threads/a", conversation("52")),
            labels(),
            get("/history", json!({"historyId":"52"})),
            get("/threads/old", old),
        ],
        |gmail| {
            gmail.reads.reserve(3840, Reads::Page).unwrap();
            run(gmail, &db).unwrap();
            let queued = || {
                db.lock()
                    .unwrap()
                    .db
                    .query_row("SELECT count(*) FROM recheck", [], |r| r.get::<_, i64>(0))
                    .unwrap()
            };
            assert_eq!(db.lock().unwrap().history("a").unwrap(), Some(52));
            assert_eq!(
                db.lock().unwrap().get("history").unwrap().as_deref(),
                Some("52")
            );
            assert_eq!(queued(), 1);
            for (t, _) in gmail.reads.0.lock().unwrap().iter_mut() {
                *t -= Duration::from_secs(61);
            }
            run(gmail, &db).unwrap();
            assert_eq!(queued(), 0);
        },
    );
}

#[test]
fn inline_calendar_mail_does_not_need_a_filename_or_a_calendar_grant() {
    let mut invite = message("calendar");
    invite["payload"]["mimeType"] = json!("multipart/alternative");
    invite["payload"]["parts"] = json!([{"mimeType":"text/calendar; method=REQUEST","body":{}}]);
    assert!(
        mime::parse_thread(&json!({"id":"a","messages":[invite]}))
            .unwrap()
            .messages[0]
            .calendar_part
    );
    let calls = script(vec![get("/threads", json!({"threads":[]}))], |g| {
        g.list("event-mail", "", "", 20).unwrap();
    });
    assert!(query(&calls[0], "q").contains("in:inbox"));
    assert!(query(&calls[0], "q").contains("filename:ics"));
    assert!(query(&calls[0], "q").contains("-in:spam"));
}

#[test]
fn worker_signs_only_at_handoff_and_keeps_plain_and_attachments() {
    let req = script(
        vec![Step(
            "POST",
            "/messages/send",
            200,
            json!({"id":"mid","threadId":"thread"}),
        )],
        |g| {
            let mut m = worker(g);
            m.tracker = Some(crate::activity::ActivityService::Personal(
                crate::activity::fixture(),
            ));
            let mut d = Draft {
                id: "tracked".into(),
                track: true,
                request_receipt: true,
                to: "test@example.org".into(),
                text: "Hello https://example.org/a?b=c".into(),
                ..Default::default()
            };
            d.attachments.push(
                m.db()
                    .upload(&d.id, "note.txt", "text/plain", b"note")
                    .unwrap(),
            );
            m.db().queue_draft(&d, 0, now()).unwrap();
            assert!(m.db().cancel_delivery(&d.id).unwrap().draft.track);
            assert_eq!(
                m.db()
                    .db
                    .query_row("SELECT count(*) FROM activity_keys", [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                0
            );
            m.db().queue_draft(&d, 0, 1).unwrap();
            m.step();
            assert_eq!(
                m.db().activity("thread").unwrap()["messages"][0]["tracked"],
                true
            );
        },
    );
    let bytes = mime::unbase64(req[0].body["raw"].as_str().unwrap()).unwrap();
    let parsed = mail_parser::MessageParser::default().parse(&bytes).unwrap();
    assert_eq!(
        parsed.body_text(0).unwrap().trim(),
        "Hello https://example.org/a?b=c"
    );
    assert!(String::from_utf8_lossy(&bytes).contains("Disposition-Notification-To:"));
    let html = parsed.body_html(0).unwrap();
    assert!(html.contains("https://unit-test.run.app/c/"));
    assert!(html.contains("https://unit-test.run.app/o/"));
    assert_eq!(parsed.attachment(0).unwrap().contents(), b"note");
}
