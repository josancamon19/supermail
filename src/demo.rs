//! Fictional mailbox. It has its own database and never gets a Gmail transport.
use crate::{model::*, store::Store};
use anyhow::{Result, ensure};
use chrono::{Duration, Local, NaiveTime};

struct Sample {
    name: &'static str,
    subject: &'static str,
    time: &'static str,
    tags: &'static str,
    intro: &'static str,
    body: &'static str,
    file: &'static str,
}
macro_rules! mail {
    ($name:literal,$subject:literal,$time:literal,$tags:literal,$intro:literal,$body:literal,$file:literal) => {
        Sample {
            name: $name,
            subject: $subject,
            time: $time,
            tags: $tags,
            intro: $intro,
            body: $body,
            file: $file,
        }
    };
}

const INBOX: &[Sample] = &[
    mail!(
        "Maya Chen",
        "Launch notes for Friday",
        "10:42",
        "UNREAD IMPORTANT",
        "The final copy is ready for a look. I worked in your edits from yesterday and moved the short version up top.",
        "Hi Alex,\n\nThe final copy is ready for a look. I worked in your edits from yesterday and moved the short version up top.\n\nCan you give it one last read before I send it to the team on Friday?\n\nThanks,\nMaya",
        ""
    ),
    mail!(
        "Jon Bell",
        "Studio visit",
        "10:19",
        "UNREAD STARRED IMPORTANT",
        "Can we move this to 3?",
        "Hi Alex,\n\nCan we move this to 3? The photographer is running a little late and I'd love for you to see the prints together. The side door will be open.\n\nJon",
        ""
    ),
    mail!(
        "Nina Patel",
        "Updated floor plans",
        "09:47",
        "UNREAD IMPORTANT project",
        "Here are the latest revisions, with the larger table in the back room.",
        "Alex,\n\nHere are the latest revisions, with the larger table in the back room. There's space for two extra desks by the south windows.\n\nI've attached the room schedule with dimensions.\n\nNina",
        "Room dimensions.csv"
    ),
    mail!(
        "Theo Reed",
        "A few good reads",
        "08:55",
        "",
        "A short list of articles that are worth a look this weekend.",
        "A short list of articles that are worth a look this weekend. Start with the piece on hand-painted signs. The interviews with the shop owners are fantastic.\n\nhttps://example.org/reading-list\n\nTheo",
        ""
    ),
    mail!(
        "Ada Torres",
        "Dinner next week?",
        "08:24",
        "STARRED IMPORTANT personal",
        "Are you free on Thursday or Friday evening?",
        "Are you free on Thursday or Friday evening? We could try the little spot by the park. I can get a table for four around 7.\n\nAda",
        ""
    ),
    mail!(
        "Sam Rivera",
        "Brand guidelines",
        "08:07",
        "UNREAD project",
        "I’ve added the updated assets and usage notes to the folder.",
        "Hi Alex,\n\nI’ve added the updated assets and usage notes to the folder. The new section on typography starts on page 12.\n\nWill you share this with the rest of the team?\n\nSam",
        "Usage notes.txt"
    ),
    mail!(
        "Frank Wu",
        "Re: Photo selects",
        "07:41",
        "project",
        "Great picks — I’ve left a few comments on the last two.",
        "Great picks — I’ve left a few comments on the last two. I think the second image is the strongest option for the cover.\n\nFrank",
        ""
    ),
    mail!(
        "Elena Shaw",
        "Q2 roadmap",
        "16:37",
        "STARRED IMPORTANT project",
        "Here’s a first pass at the timeline and key milestones for Q2.",
        "Here’s a first pass at the timeline and key milestones for Q2. April is mostly interviews, and we should have a prototype by the first week of May.\n\nElena",
        "Roadmap.csv"
    ),
    mail!(
        "Chris Dunn",
        "Team offsite",
        "15:28",
        "UNREAD travel",
        "A few options for locations and dates before we book.",
        "A few options for locations and dates before we book. The cabins near Point Reyes are available on the 12th, and the place in Sonoma is free the following weekend.\n\nDo you have a preference?\n\nChris",
        ""
    ),
    mail!(
        "Maria Lee",
        "Hiring update",
        "14:11",
        "IMPORTANT",
        "We’ve moved forward with two finalists and scheduled the last interviews.",
        "Hi Alex,\n\nWe’ve moved forward with two finalists and scheduled the last interviews. Could you join the Friday afternoon conversation?\n\nMaria",
        ""
    ),
    mail!(
        "Daniel Park",
        "Contract review",
        "12:06",
        "project",
        "Can you take a look at the latest draft by EOD?",
        "Can you take a look at the latest draft by EOD? The only changes are to the timeline and the list of deliverables.\n\nThanks,\nDaniel",
        "Changes.txt"
    ),
    mail!(
        "Kiran Vora",
        "Design sync",
        "11:20",
        "STARRED IMPORTANT",
        "Notes and action items from today’s call are in the team doc.",
        "Notes and action items from today’s call are in the team doc. I’ll take the next pass at the empty states. Can you send over the final copy?\n\nKiran",
        ""
    ),
    mail!(
        "Marie Ellis",
        "Itinerary for Portland",
        "16:16",
        "UNREAD travel",
        "Your train leaves at 8 on Monday.",
        "Your train leaves at 8 on Monday. Let's meet at the station at 7:40. I'll bring coffee!\n\nMarie",
        ""
    ),
    mail!(
        "Ravi Anand",
        "Saturday ride",
        "11:54",
        "UNREAD personal",
        "Meet by the bridge at 9?",
        "Meet by the bridge at 9? We’ll do the short loop and grab breakfast on the way back.\n\nRavi",
        ""
    ),
    mail!(
        "Isla King",
        "Introduction to Marta",
        "09:36",
        "IMPORTANT",
        "I’d love to introduce you to Marta, who runs the studio across the street.",
        "Alex,\n\nI’d love to introduce you to Marta, who runs the studio across the street. I've copied her here so you two can find a time to chat.\n\nIsla",
        ""
    ),
    mail!(
        "Ben Ortiz",
        "Receipt for your workshop",
        "08:08",
        "UNREAD personal",
        "Thanks for signing up for the printmaking workshop.",
        "Thanks for signing up for the printmaking workshop. We've saved a place for you on Saturday. Please bring an apron.\n\nBen",
        ""
    ),
];

fn timestamp(days: i64, time: &str) -> i64 {
    let day = Local::now().date_naive() - Duration::days(days);
    day.and_time(NaiveTime::parse_from_str(time, "%H:%M").unwrap())
        .and_local_timezone(Local)
        .earliest()
        .map(|v| v.timestamp_millis())
        .unwrap_or_else(now)
}

pub fn seed(s: &Store) -> Result<()> {
    ensure!(
        s.account.mode == Mode::Demo,
        "Sample data only belongs in the demo mailbox"
    );
    if s.get("sample")?.is_some() {
        return Ok(());
    }
    let mut all = vec![];
    for (idx, sample) in INBOX.iter().enumerate() {
        let mut m = Message {
            id: format!("sample-{idx}"),
            date: timestamp(
                if idx < 7 {
                    0
                } else if idx < 12 {
                    1
                } else {
                    2
                },
                sample.time,
            ),
            from: format!(
                "{}@example.test",
                sample.name.replace(' ', ".").to_lowercase()
            ),
            name: sample.name.to_string(),
            to: s.account.email.clone(),
            subject: sample.subject.into(),
            calendar_part: idx == 1,
            text: sample.body.into(),
            snippet: sample.intro.into(),
            rfc_id: format!("sample-{idx}@example.test"),
            labels: sample
                .tags
                .split_whitespace()
                .chain(["INBOX"])
                .map(String::from)
                .collect(),
            ..Default::default()
        };
        if idx == 14 {
            m.cc = "marta@example.test".into();
        }
        if !sample.file.is_empty() {
            let (mime, data) = match idx {
                2 => (
                    "text/csv",
                    "Room,Width (m),Length (m)\nStudio,6,9\nWorkshop,5,8\nMeeting,4,5\n",
                ),
                7 => (
                    "text/csv",
                    "Milestone,Target\nInterviews,April\nPrototype,May\nLaunch,June\n",
                ),
                5 => (
                    "text/plain",
                    "Leave one cap height of clear space around the wordmark. Use the one-color version for printing.\n",
                ),
                _ => (
                    "text/plain",
                    "Timeline extended by one week. Include source files with the final deliverables.\n",
                ),
            };
            m.attachments.push(Attachment {
                id: format!("demo-file-{idx}"),
                name: sample.file.into(),
                mime: mime.into(),
                size: data.len(),
                data: Some(data.as_bytes().to_vec()),
                ..Default::default()
            });
        }
        let mut t = Conversation {
            id: m.id.clone(),
            ..Default::default()
        };
        if idx == 6 {
            t.messages.push(Message{id:"earlier".into(),date:m.date-86400000,from:s.account.email.clone(),name:s.account.name.clone(),
                to:m.from.clone(),subject:m.subject.clone(),text:"Frank,\n\nI narrowed it down to five shots. Let me know what you think.\n\nAlex".into(),
                labels:Labels::from(["SENT".into()]),rfc_id:"earlier@example.test".into(),..Default::default()});
        }
        t.messages.push(m);
        t.normalize();
        all.push(t);
    }
    for (idx, name, subject, folder) in [
        (16, "Eli Fox", "Print proofs approved", ""),
        (17, "Asha Bell", "Check in on the reservation", "snoozed"),
        (18, "Colin Yu", "Old shipping confirmation", "TRASH"),
        (19, "Jordan Blake", "Notes from the library", "SENT"),
    ] {
        let mut m = Message {
            id: format!("sample-{idx}"),
            date: timestamp(3, "09:30"),
            name: name.into(),
            from: format!(
                "{}@example.test",
                name.split(' ').next().unwrap().to_lowercase()
            ),
            to: s.account.email.clone(),
            subject: subject.into(),
            snippet: "Thanks for checking in. Everything is set.".into(),
            text: "Thanks for checking in. Everything is set. I'll see you on Friday.".into(),
            ..Default::default()
        };
        if folder == "SENT" {
            std::mem::swap(&mut m.from, &mut m.to);
            m.name = s.account.name.clone();
        }
        let mut t = Conversation {
            id: m.id.clone(),
            ..Default::default()
        };
        if folder == "snoozed" {
            t.snoozed = now() + 86400000;
        } else if !folder.is_empty() {
            m.labels.insert(folder.into());
        }
        t.messages.push(m);
        t.normalize();
        all.push(t);
    }
    s.store_threads(&all)?;
    for (id, name, color) in [
        ("project", "Project", "#8964ee"),
        ("personal", "Personal", "#4ec96d"),
        ("travel", "Travel", "#e9a00a"),
    ] {
        s.add_label(&Label {
            id: id.into(),
            name: name.into(),
            color: color.into(),
        })?;
    }
    for (idx, to, subject, text) in [
        (
            1,
            "jon.bell@example.test",
            "Next week",
            "Tuesday looks good on my end.",
        ),
        (
            2,
            "nina.patel@example.test",
            "Studio furniture",
            "Here are the dimensions we discussed.",
        ),
    ] {
        s.save_draft(&Draft {
            id: format!("draft-{idx}"),
            to: to.into(),
            subject: subject.into(),
            text: text.into(),
            ..Default::default()
        })?;
    }
    s.set("sample", "1")?;
    Ok(())
}

/// Optional load-test data for the isolated browser harness. The mailbox and
/// every address in it are synthetic. No app data directory is opened.
pub fn seed_extra(db: &Store, n: usize) -> Result<()> {
    ensure!(
        db.account.mode == Mode::Demo && n <= 100_000,
        "Choose up to 100,000 sample rows"
    );
    let at = timestamp(5, "12:00");
    for from in (0..n).step_by(250) {
        let rows = (from..n.min(from + 250))
            .map(|i| {
                let mut labels = Labels::from(["INBOX".to_owned()]);
                if i % 4 == 0 {
                    labels.insert("UNREAD".into());
                }
                if i % 6 == 0 {
                    labels.insert("IMPORTANT".into());
                }
                let id = format!("test-{i}");
                let snippet = format!("Notes for review, item {i}");
                let m = Message {
                    id: id.clone(),
                    date: at - i as i64 * 1_800_000,
                    from: format!("writer{}@example.test", i % 301),
                    name: format!("Writer {}", i % 301),
                    subject: format!("Review {i}"),
                    to: db.account.email.clone(),
                    text: snippet.clone(),
                    snippet,
                    labels: labels.clone(),
                    ..Default::default()
                };
                Conversation {
                    id,
                    messages: vec![m],
                    labels,
                    ..Default::default()
                }
            })
            .collect::<Vec<_>>();
        db.store_threads(&rows)?;
    }
    Ok(())
}
