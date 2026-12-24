use supermail::{demo, model::*, store::*};
fn seed() -> Store {
    let s = Store::memory(Account::demo()).unwrap();
    demo::seed(&s).unwrap();
    s
}
fn query(s: &Store, text: &str) -> Vec<Row> {
    s.page(&Query {
        text: text.to_string(),
        ..Default::default()
    })
    .unwrap()
    .rows
}
fn action(kind: &str, id: &str) -> Action {
    Action {
        kind: kind.into(),
        ids: vec![id.to_owned()],
        ..Default::default()
    }
}

#[test]
fn index_list_and_retrieve() {
    let s = seed();
    assert_eq!(s.total().unwrap(), 20);
    assert_eq!(s.counts().unwrap()["inbox"], 8);
    assert_eq!(s.counts().unwrap()["drafts"], 2);
    assert_eq!(query(&s, "").len(), 16);
    assert_eq!(query(&s, "")[0].id, "sample-0");
    for (text, n) in [
        ("maya", 1),
        ("from:maya subject:launch", 1),
        ("is:unread", 8),
        ("in:trash", 1),
        ("to:me is:starred", 4),
        ("has:attachment", 4),
        ("label:travel", 2),
        ("label:travel -from:chris", 1),
        ("in:inbox is:read", 8),
        ("\"floor plans\"", 1),
        ("notes is:unread", 2),
        ("in:snoozed", 1),
        ("from:maya.chen@example.test", 1),
        ("from:me", 2),
    ] {
        assert_eq!(query(&s, text).len(), n, "{text}");
    }
    assert_eq!(s.thread("sample-6").unwrap().messages.len(), 2);
    s.remove_thread("sample-0").unwrap();
    assert!(query(&s, "maya").is_empty());
    s.check().unwrap();
}
#[test]
fn search_uses_label_intersections_and_exact_date_boundaries() {
    let s = seed();
    let mut thread = s.thread("sample-0").unwrap();
    thread.messages[0].text = "Moonrise".into();
    thread.messages[0].date = 1_700_000_000_000;
    thread.labels = Labels::from(["INBOX".into(), "UNREAD".into(), "SMALL".into()]);
    // All 24 messages have the same timestamp. Exercise both sizes of the
    // label + text query and pagination through a tied date boundary.
    let mut copies = vec![];
    for i in 0..24 {
        thread.id = format!("moon-{i:02}");
        if i == 3 {
            thread.labels.remove("UNREAD");
        }
        copies.push(thread.clone());
    }
    for label in ["TRASH", "SPAM"] {
        thread.id = label.to_owned();
        thread.labels.insert(label.into());
        copies.push(thread.clone());
        thread.labels.remove(label);
    }
    s.store_threads(&copies).unwrap();
    for (text, expected) in [
        ("label:small", 24),
        ("label:small is:unread in:inbox", 3),
        ("label:small -is:unread", 21),
        ("label:small after:1700000000", 24),
        ("label:small before:1700000000", 0),
        ("moonrise label:small is:unread", 3),
        ("moonrise label:small -is:unread", 21),
        ("moonrise after:1700000000 before:1700000001", 24),
        ("moonrise before:1700000000", 0),
        ("moonrise -before:1700000000", 24),
        ("moonrise in:anywhere", 26),
        ("moonrise in:trash", 1),
        ("moonrise in:spam", 1),
        ("moonrise label:trash", 0),
        ("moonrise label:missing", 0),
    ] {
        assert_eq!(query(&s, text).len(), expected, "{text}");
    }
    let page = s
        .page(&Query {
            text: "moonrise label:small".into(),
            limit: 4,
            offset: 2,
            ..Default::default()
        })
        .unwrap();
    assert!(page.more);
    assert_eq!(page.rows[0].id, "moon-21");
    assert_eq!(page.rows[3].id, "moon-18");
}

#[test]
fn optimistic_edits_undo_and_wake() {
    let s = seed();
    let receipt = s.change(&action("archive", "sample-0"), 100).unwrap();
    assert_eq!(query(&s, "").len(), 15);
    assert_eq!(s.counts().unwrap()["inbox"], 7);
    s.undo(&receipt.batch, 500).unwrap();
    assert_eq!(query(&s, "").len(), 16);
    let mut a = action("snooze", "sample-0");
    a.until = 100_000;
    s.change(&a, 200).unwrap();
    assert_eq!(query(&s, "in:snoozed").len(), 2);
    assert_eq!(s.wake_due(99_999).unwrap(), 0);
    assert_eq!(s.wake_due(100_000).unwrap(), 1);
    assert_eq!(query(&s, "").len(), 16);
    s.change(&action("trash", "sample-3"), 100).unwrap();
    assert!(query(&s, "from:theo").is_empty());
    s.change(&action("restore", "sample-3"), 150).unwrap();
    assert_eq!(query(&s, "from:theo").len(), 1);
}

#[test]
fn draft_send_cancel_attach_and_search() {
    let s = seed();
    let mut d = s.draft("draft-1").unwrap().draft;
    d.attachments
        .push(s.upload(&d.id, "hi.txt", "text/plain", b"Hi").unwrap());
    s.queue_draft(&d, 0, 100).unwrap();
    assert!(s.claim_send(500).unwrap().is_none());
    assert!(s.save_draft(&d).is_err());
    s.cancel_delivery(&d.id).unwrap();
    s.queue_draft(&d, 50000, 100).unwrap();
    let mut job = s.claim_send(50000).unwrap().unwrap();
    assert!(s.claim_send(50001).unwrap().is_none());
    assert!(s.cancel_delivery(&d.id).is_err());
    s.local_draft_files(&mut job.draft).unwrap();
    s.finish_send(&job.draft, "sent-mid", "sent-tid", 150)
        .unwrap();
    let t = s.thread("sent-tid").unwrap();
    assert_eq!(s.file(&t.messages[0].attachments[0].id).unwrap(), b"Hi");
    assert_eq!(query(&s, "in:sent subject:next").len(), 1);
    assert!(s.draft("draft-1").is_err());
}

#[test]
fn pending_edits_survive_a_refresh() {
    let mut s = seed();
    s.account.mode = Mode::Gmail;
    let mut t = s.thread("sample-0").unwrap();
    t.history = 12;
    s.change(&action("archive", &t.id), 100).unwrap();
    s.change(&action("star", &t.id), 200).unwrap();
    s.store_threads(&[t.clone()]).unwrap();
    let after = s.thread(&t.id).unwrap();
    assert!(after.labels.contains("STARRED"));
    assert!(!after.labels.contains("INBOX"));
    let j = s.claim_edit(20000).unwrap().unwrap();
    assert!(s.claim_edit(20000).unwrap().is_none());
    s.finish_edit(&j, 20).unwrap();
    s.store_threads(&[t]).unwrap();
    assert!(!s.thread("sample-0").unwrap().labels.contains("INBOX"));
    assert!(s.claim_edit(20000).unwrap().is_some());
}

#[test]
fn preview_is_read_only_and_batch_is_atomic() {
    let mut s = seed();
    let mut a = action("archive", "sample-0");
    a.ids.push("nonexistent".into());
    assert!(s.change(&a, 0).is_err());
    assert_eq!(query(&s, "").len(), 16);
    s.account.mode = Mode::Preview;
    assert!(s.change(&action("seen", "sample-0"), 0).is_err());
    assert!(
        s.queue_draft(&s.draft("draft-1").unwrap().draft, 0, 0)
            .is_err()
    );
    assert!(s.claim_send(20000).is_err());
}

#[test]
fn staging_survives_autosave_and_forward_survives_source_removal() {
    let s = seed();
    let mut d = s.draft("draft-1").unwrap().draft;
    let a = s
        .upload(&d.id, "notes.txt", "text/plain", b"Test upload")
        .unwrap();
    s.save_draft(&d).unwrap(); // Previous autosave, before file selection.
    d.attachments.push(a);
    let t = s.thread("sample-2").unwrap();
    let f = t.messages.last().unwrap().attachments[0].clone();
    let bytes = s.file(&f.id).unwrap();
    d.attachments.push(f);
    s.save_draft(&d).unwrap();
    s.remove_thread("sample-2").unwrap();
    s.save_draft(&d).unwrap();
    let mut prepared = s.draft(&d.id).unwrap().draft;
    s.local_draft_files(&mut prepared).unwrap();
    assert_eq!(
        prepared.attachments[0].data.as_ref().unwrap(),
        b"Test upload"
    );
    assert_eq!(prepared.attachments[1].data.as_ref().unwrap(), &bytes);
    let mut other = s.draft("draft-2").unwrap().draft;
    other.attachments.push(d.attachments.remove(0));
    assert!(s.save_draft(&other).is_err());
}

#[test]
fn interrupted_handoff_is_never_resent_and_queued_draft_survives_restart() {
    let tmp = std::env::temp_dir().join(format!("supermail-test-{}", random_id()));
    supermail::paths::private_dir(&tmp).unwrap();
    {
        let s = Store::open(&tmp, Account::demo()).unwrap();
        demo::seed(&s).unwrap();
        for (id, due) in [("draft-1", 12000), ("draft-2", 50000)] {
            let mut d = s.draft(id).unwrap().draft;
            d.to = "someone@example.test".into();
            s.queue_draft(&d, due, 100).unwrap();
        }
        assert_eq!(s.claim_send(12000).unwrap().unwrap().draft.id, "draft-1");
    }
    {
        let s = Store::open(&tmp, Account::demo()).unwrap();
        assert_eq!(s.draft("draft-1").unwrap().state, "uncertain");
        assert!(s.claim_send(49000).unwrap().is_none());
        assert_eq!(s.claim_send(51000).unwrap().unwrap().draft.id, "draft-2");
        assert!(s.claim_send(51001).unwrap().is_none());
        assert_eq!(s.cancel_delivery("draft-1").unwrap().state, "draft");
        s.check().unwrap();
    }
    std::fs::remove_dir_all(tmp).unwrap();
}

#[test]
fn fts_keeps_order_with_timestamp_ties_updates_and_exclusions() {
    let s = seed();
    let mut row = s.thread("sample-0").unwrap();
    row.messages[0].text = "uniquephrase orchids".into();
    row.id = "tie-a".into();
    s.store_threads(&[row.clone()]).unwrap();
    row.id = "tie-b".into();
    row.messages[0].text = "uniquephrase daisies".into();
    s.store_threads(&[row.clone()]).unwrap();
    assert_eq!(query(&s, "uniquephrase").len(), 2);
    assert_eq!(query(&s, "uniquephrase -daisies")[0].id, "tie-a");
    row.messages[0].date -= 86400000;
    row.messages[0].text = "uniquephrase tulips".into();
    s.store_threads(&[row]).unwrap();
    assert_eq!(query(&s, "uniquephrase")[1].id, "tie-b");
    assert!(query(&s, "daisies").is_empty());
    s.remove_thread("tie-a").unwrap();
    assert_eq!(query(&s, "uniquephrase").len(), 1);
    for q in [
        "\" OR 1=1 --",
        "**)* :",
        "(NEAR) ***",
        "subject:\"* \"",
        "is:read -is:unread -in:trash",
    ] {
        let _ = query(&s, q);
    }
    s.check().unwrap();
}

#[test]
fn reminder_appears_after_delivery_and_only_incoming_mail_cancels_it() {
    let s = seed();
    let started = now();
    let due = started + 3_600_000;
    let d = Draft {
        id: random_id(),
        to: "peer@example.test".into(),
        subject: "Follow up".into(),
        text: "Hello".into(),
        remind_at: due,
        if_no_reply: true,
        ..Default::default()
    };
    let reminders = || {
        s.page(&Query {
            folder: "reminders".into(),
            ..Default::default()
        })
        .unwrap()
        .rows
    };
    assert!(s.queue_draft(&d, due + 1, started).is_err());
    let send_at = s.queue_draft(&d, 0, started).unwrap();
    assert!(reminders().is_empty());
    let job = s.claim_send(send_at).unwrap().unwrap();
    s.finish_send(&job.draft, "sent-id", "confirmed-thread", send_at)
        .unwrap();
    assert_eq!(reminders()[0].remind_at, due);
    assert!(reminders()[0].if_no_reply);
    assert!(s.get("googleCalendarCache").unwrap().is_none());
    let mut t = s.thread("confirmed-thread").unwrap();
    let mut msg = t.messages[0].clone();
    msg.date += 100;
    msg.id = random_id();
    t.messages.push(msg.clone());
    s.store_threads(&[t.clone()]).unwrap();
    assert_eq!(reminders().len(), 1);
    msg.date += 10;
    msg.id = random_id();
    msg.from = "peer@example.test".into();
    msg.labels = Labels::from(["INBOX".into()]);
    t.messages.push(msg);
    t.normalize();
    s.store_threads(&[t.clone()]).unwrap();
    assert!(reminders().is_empty());
    s.set_reminders(&[t.id.clone()], due, false).unwrap();
    t.messages.last_mut().unwrap().date += 1;
    s.store_threads(&[t.clone()]).unwrap();
    assert_eq!(reminders().len(), 1);
    s.set_reminders(&[t.id], 0, false).unwrap();
    assert!(reminders().is_empty());
}

#[test]
fn label_removal_keeps_mail_and_unrelated_edits() {
    let mut s = seed();
    s.account.mode = Mode::Gmail;
    let id = "sample-0";
    let before = s.thread(id).unwrap();
    let original = s.total().unwrap();
    let labels = s.labels().unwrap();
    let mut l = Label {
        id: "Label_local".into(),
        name: "Gigs".into(),
        color: String::new(),
    };
    s.add_label(&l).unwrap();
    let mut a = action("label", id);
    a.label = l.id.clone();
    s.change(&a, 0).unwrap();
    s.change(&action("archive", id), 0).unwrap();
    l.name = "Renamed".into();
    s.add_label(&l).unwrap();
    assert_eq!(query(&s, "label:renamed").len(), 1);
    assert!(s.replace_labels(&labels).unwrap());
    assert_eq!(s.total().unwrap(), original);
    assert_eq!(s.thread(id).unwrap().messages.len(), before.messages.len());
    assert!(!s.thread(id).unwrap().labels.contains(&l.id));
    let edit = s.claim_edit(20_000).unwrap().unwrap();
    assert!(edit.patch.remove.contains("INBOX"));
    assert!(edit.patch.add.is_empty());
    s.check().unwrap();
}

#[test]
fn calendar_tab_finds_invites_and_responses_in_inbox_and_archive_only() {
    let s = seed();
    let mut mail = s.thread("sample-3").unwrap();
    let templates = [
        ("ics", "Project session", vec!["INBOX"]),
        ("response", "Accepted: Project session @ Thu 4pm", vec![]),
        (
            "change",
            "Updated invitation: Project session",
            vec!["INBOX"],
        ),
        ("cancel", "Canceled event: Project session", vec!["TRASH"]),
        ("unrelated", "Accepted: your application", vec!["INBOX"]),
        ("spam", "Invitation: Test @ 11am", vec!["SPAM"]),
    ];
    for (id, sub, labels) in templates {
        mail.id = id.into();
        let msg = &mut mail.messages[0];
        msg.id = id.into();
        msg.subject = sub.into();
        msg.labels = labels.into_iter().map(str::to_owned).collect();
        msg.attachments.clear();
        if id == "ics" {
            msg.attachments.push(Attachment {
                name: "meeting.ICS".into(),
                ..Default::default()
            });
        }
        mail.normalize();
        s.store_threads(&[mail.clone()]).unwrap();
    }
    let ids = |folder: &str, filter: &str| {
        let mut ids: Vec<_> = s
            .page(&Query {
                folder: folder.into(),
                filter: filter.into(),
                ..Default::default()
            })
            .unwrap()
            .rows
            .into_iter()
            .map(|r| r.id)
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(ids("event-mail", "all"), ["change", "ics", "sample-1"]);
    let archived = s.change(&action("archive", "ics"), now()).unwrap();
    assert_eq!(ids("event-mail", "all"), ["change", "sample-1"]);
    s.undo(&archived.batch, now()).unwrap();
    assert_eq!(ids("inbox", "events"), ["change", "ics", "sample-1"]);
    assert_eq!(ids("archive", "events"), ["response"]);
    s.remove_thread("response").unwrap();
    assert_eq!(ids("event-mail", "all"), ["change", "ics", "sample-1"]);
    let mut mail = s.thread("ics").unwrap();
    mail.messages[0].attachments.clear();
    s.store_threads(&[mail]).unwrap();
    assert_eq!(ids("event-mail", "all"), ["change", "sample-1"]);
}

#[test]
fn html_refresh_preserves_local_archive_and_pending_undo() {
    let s = seed();
    let mut mail = s.thread("sample-3").unwrap();
    mail.messages[0].html = "<p>Text</p>".into();
    mail.messages[0].formatted = false;
    s.store_threads(&[mail.clone()]).unwrap();
    let receipt = s.change(&action("archive", &mail.id), now()).unwrap();
    let first = mail.messages[0].id.clone();
    mail.messages[0].formatted = true;
    mail.messages[0].html = "<p style=\"font-weight:bold;\">Text</p>".into();
    mail.messages.push(Message {
        id: "not-in-cache".into(),
        ..Default::default()
    });
    let before = s.thread(&mail.id).unwrap();
    let fresh = s.upgrade_rendering(&mail).unwrap();
    assert_eq!(before.messages.len(), fresh.messages.len());
    assert_eq!(fresh.messages[0].id, first);
    assert_eq!(before.labels, fresh.labels);
    assert!(!fresh.labels.contains("INBOX"));
    assert!(
        s.thread(&mail.id).unwrap().messages[0]
            .html
            .contains("font-weight")
    );
    s.undo(&receipt.batch, now()).unwrap();
    assert!(s.thread(&mail.id).unwrap().labels.contains("INBOX"));
}
