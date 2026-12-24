//! Only random keys, signed route digests and event metadata leave the app.
//! A single MIME message has one set of keys, even with multiple recipients.
use crate::{engine::Mailbox, gmail::auth, model::*, store::Store};
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use hmac::{Hmac, Mac};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, sync::Mutex, time::Duration};
use url::Url;

#[derive(Deserialize, Clone)]
pub(crate) struct Tracker {
    base: String,
    key: String,
    owner: String,
    #[serde(skip)]
    reading: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Enrollment {
    feed: String,
    signing: String,
    reading: String,
}

#[derive(Serialize, Deserialize)]
struct SavedFeed {
    origin: String,
    credentials: Enrollment,
}

pub(crate) enum ActivityService {
    Personal(Tracker),
    Hosted(String),
}

const FEED_SETTING: &str = "hostedActivityV2";

fn valid_origin(base: &str) -> bool {
    Url::parse(base).is_ok_and(|u| {
        base == u.origin().ascii_serialization()
            && u.scheme() == "https"
            && u.port().is_none()
            && u.domain()
                .is_some_and(|domain| domain.ends_with(".run.app"))
    })
}

pub(crate) fn hosted_origin() -> Option<&'static str> {
    option_env!("SUPERMAIL_ACTIVITY_ORIGIN").filter(|s| valid_origin(s))
}

impl Enrollment {
    fn valid(&self) -> bool {
        self.feed.len() == 32
            && self.signing.len() == 43
            && self.reading.len() == 43
            && self.signing != self.reading
            && [&self.feed, &self.signing, &self.reading]
                .iter()
                .all(|s| s.bytes().all(safe_char))
    }
}

impl ActivityService {
    pub fn load(root: &Path, account: &Account) -> Option<Self> {
        if account.mode != Mode::Gmail || account.email.is_empty() {
            return None;
        }
        Tracker::load(root, account)
            .map(Self::Personal)
            .or_else(|| hosted_origin().map(|origin| Self::Hosted(origin.into())))
    }

    fn enroll(base: &str) -> Result<Enrollment> {
        // No grant, account details, destination URL or email data are sent.
        let mut res = auth::http_agent()
            .post(format!("{base}/v2/register"))
            .config()
            .timeout_global(Some(Duration::from_secs(12)))
            .build()
            .header("X-Supermail", "2")
            .send_empty()?;
        ensure!(res.status().as_u16() == 201, "Activity registration failed");
        let credentials: Enrollment = res.body_mut().with_config().limit(4096).read_json()?;
        ensure!(credentials.valid(), "Unexpected activity response");
        Ok(credentials)
    }

    fn feed(&self, db: &Mutex<Store>, create: bool) -> Result<Tracker> {
        let base = match self {
            Self::Personal(cfg) => return Ok(cfg.clone()),
            Self::Hosted(base) => base,
        };
        ensure!(valid_origin(base), "Invalid activity service");
        let existing = db.lock().unwrap().get(FEED_SETTING)?;
        let read = |data: &str| -> Result<Enrollment> {
            let cfg: SavedFeed = serde_json::from_str(data)?;
            ensure!(
                &cfg.origin == base && cfg.credentials.valid(),
                "Activity account mismatch"
            );
            Ok(cfg.credentials)
        };
        let credentials = if let Some(saved) = existing {
            read(&saved)?
        } else {
            // Only the outbox can create a feed, after the undo interval.
            // Never hold the user's SQLite lock during a network request.
            ensure!(create, "Activity has not been initialized");
            let fresh = SavedFeed {
                origin: base.clone(),
                credentials: Self::enroll(base)?,
            };
            let db = db.lock().unwrap();
            db.db.execute(
                "INSERT OR IGNORE INTO settings(key,value) VALUES(?,?)",
                params![FEED_SETTING, serde_json::to_string(&fresh)?],
            )?;
            read(
                &db.get(FEED_SETTING)?
                    .ok_or_else(|| anyhow::anyhow!("Activity was not saved"))?,
            )?
        };
        Ok(Tracker {
            base: format!("{base}/v2/{}", credentials.feed),
            key: credentials.signing,
            reading: Some(credentials.reading),
            owner: String::new(),
        })
    }

    pub fn plan(&self, db: &Mutex<Store>, draft: &Draft) -> Result<Plan> {
        let tracker = self.feed(db, true).map_err(|_| {
            anyhow::anyhow!("Couldn’t set up tracking. Retry or turn off Track to send.")
        })?;
        tracker.plan(draft)
    }

    pub fn refresh(&self, mail: &Mailbox) -> Result<()> {
        self.feed(&mail.db, false)?.refresh(mail)
    }
}

pub(crate) struct Plan {
    pub html: String,
    routes: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct Hit {
    key: String,
    unique: String,
    at: i64,
    kind: String,
    source: String,
    client: String,
    platform: String,
}

#[derive(Deserialize)]
struct Page {
    events: Vec<Hit>,
    next: String,
    now: i64,
}

fn safe_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')
}

impl Tracker {
    pub fn load(root: &Path, account: &Account) -> Option<Self> {
        if account.mode != Mode::Gmail {
            return None;
        }
        let path = root.join("activity.json");
        let info = fs::symlink_metadata(&path).ok()?;
        if !info.is_file() || info.permissions().mode() & 0o077 != 0 || info.len() > 4096 {
            return None;
        }
        let cfg: Self = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        (cfg.key.len() == 43
            && cfg.key.bytes().all(safe_char)
            && valid_origin(&cfg.base)
            && cfg.owner
                == format!(
                    "{:x}",
                    Sha256::digest(account.email.to_lowercase().as_bytes())
                ))
        .then_some(cfg)
    }

    fn signed(&self, path: &str) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.key.as_bytes())
            .expect("HMAC accepts any key length");
        mac.update(path.as_bytes());
        format!(
            "{}/{}/{}",
            self.base,
            path,
            B64.encode(mac.finalize().into_bytes())
        )
    }

    pub fn plan(&self, draft: &Draft) -> Result<Plan> {
        let image = random_id();
        let mut routes = vec![(image.clone(), String::new())];
        let body = draft.html_body(|link| {
            if routes.len() > 100 || link.len() > 1200 {
                return None;
            }
            let key = random_id();
            let path = format!("c/{key}/{}", B64.encode(Sha256::digest(link.as_bytes())));
            let href = format!("{}#{}", self.signed(&path), B64.encode(link));
            routes.push((key, link.to_owned()));
            Some(href)
        })?;
        let pixel = self.signed(&format!("o/{image}"));
        let html = format!(
            r#"<!doctype html><html><body>{body}<p style="color:#777;font-size:11px">Open and link activity may be recorded.</p><img alt="" width="1" height="1" src="{pixel}.gif"></body></html>"#
        );
        Ok(Plan { html, routes })
    }

    // Use the service clock and overlap reads. A concurrent object upload can
    // finish just after a listing. The event ID makes the replay idempotent.
    fn pages(
        &self,
        from: i64,
        mut save: impl FnMut(&[Hit], Option<i64>) -> Result<()>,
    ) -> Result<()> {
        let agent = auth::http_agent();
        let mut cursor = String::new();
        let mut start = None;
        for _ in 0..100 {
            let feed_path = if self.reading.is_some() {
                "events"
            } else {
                "v1/events"
            };
            let mut url = Url::parse(&format!("{}/{feed_path}", self.base))?;
            url.query_pairs_mut()
                .append_pair("from", &from.to_string())
                .append_pair("cursor", &cursor);
            let mut res = agent
                .get(url.as_str())
                .header(
                    "Authorization",
                    format!("Bearer {}", self.reading.as_ref().unwrap_or(&self.key)),
                )
                .call()?;
            ensure!(res.status().is_success(), "Activity request failed");
            let page: Page = res.body_mut().read_json()?;
            let watermark = *start.get_or_insert((page.now - 30_000).max(0));
            let done = page.next.is_empty();
            save(&page.events, done.then_some(watermark))?;
            if done {
                return Ok(());
            }
            cursor = page.next;
        }
        bail!("Activity result too large")
    }

    pub fn refresh(&self, mail: &Mailbox) -> Result<()> {
        let since = mail
            .db()
            .get("activitySince")?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        self.pages(since, |hits, stamp| mail.db().save_hits(hits, stamp))
    }
}

fn sent(m: &Message) -> bool {
    m.labels.contains("SENT") && !m.labels.contains("DRAFT")
}

impl Store {
    pub(crate) fn register_plan(&self, id: &str, plan: &Plan) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        // A rejected attempt can be edited before retry. Keep only the new
        // destinations, never associate old activity with the edited version.
        self.db
            .execute("DELETE FROM activity_keys WHERE draft=?", [id])?;
        for (i, (key, url)) in plan.routes.iter().enumerate() {
            self.db
                .prepare_cached("INSERT INTO activity_keys VALUES(?,?,?,?)")?
                .execute(params![key, id, url, i])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn save_hits(&self, hits: &[Hit], stamp: Option<i64>) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        for h in hits {
            self.db.prepare_cached("INSERT OR IGNORE INTO activity_hits SELECT ?,key,?,?,?,?,? FROM activity_keys WHERE key=?")?
                .execute(params![h.unique,h.at,h.kind,h.source,h.client,h.platform,h.key])?;
        }
        if let Some(stamp) = stamp {
            self.set("activitySince", &stamp.to_string())?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn index_reports(&self, t: &Conversation, existing: bool) -> Result<()> {
        if existing {
            self.db
                .prepare_cached("DELETE FROM activity_reports WHERE tid=?")?
                .execute([&t.id])?;
        }
        for m in &t.messages {
            if sent(m) || m.labels.contains("DRAFT") {
                continue;
            }
            for r in &m.reports {
                self.db
                    .prepare_cached(
                        "INSERT OR REPLACE INTO activity_reports VALUES(?,?,?,?,?,?,?)",
                    )?
                    .execute(params![
                        t.id,
                        m.id,
                        r.origin,
                        m.date,
                        r.kind,
                        r.recipient,
                        r.code
                    ])?;
            }
        }
        Ok(())
    }

    pub(crate) fn activity(&self, tid: &str) -> Result<Value> {
        let t = self.thread(tid)?;
        let mut messages = vec![];
        let mut by_ref = std::collections::HashMap::new();
        let mut latest = None;
        for m in &t.messages {
            if sent(m) {
                let draft: Option<String> = self
                    .db
                    .prepare_cached("SELECT draft FROM tracked_messages WHERE mid=?")?
                    .query_row([&m.id], |r| r.get(0))
                    .optional()?;
                let mut links = vec![];
                let mut events = vec![];
                if let Some(id) = &draft {
                    let mut stmt=self.db.prepare_cached("SELECT link FROM activity_keys WHERE draft=? AND position>0 ORDER BY position")?;
                    links = stmt
                        .query_map([id], |r| r.get::<_, String>(0))?
                        .collect::<rusqlite::Result<_>>()?;
                    let mut stmt=self.db.prepare_cached("SELECT stamp,kind,source,client,platform,position FROM activity_hits JOIN activity_keys USING(key) WHERE draft=? ORDER BY stamp")?;
                    for hit in stmt.query_map([id],|r|Ok(json!({"at":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?,"source":r.get::<_,String>(2)?,"client":r.get::<_,String>(3)?,"platform":r.get::<_,String>(4)?,"position":r.get::<_,i64>(5)?})))?{
                        events.push(hit?);
                    }
                }
                if !m.rfc_id.is_empty() {
                    by_ref.insert(m.rfc_id.as_str(), messages.len());
                    let mut stmt = self.db.prepare_cached(
                        "SELECT stamp,kind,recipient,code FROM activity_reports WHERE origin=?",
                    )?;
                    for r in stmt.query_map([&m.rfc_id],|r|Ok(json!({"at":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?,"who":r.get::<_,String>(2)?,"code":r.get::<_,String>(3)?})))? {
                        events.push(r?);
                    }
                }
                latest = Some(messages.len());
                messages.push(json!({"id":m.id,"subject":m.subject,"to":m.to,"cc":m.cc,"bcc":m.bcc,"sentAt":m.date,"tracked":draft.is_some(),"links":links,"events":events}));
            } else if !m.labels.contains("DRAFT")
                && m.reports.is_empty()
                && !m.from.eq_ignore_ascii_case(&self.account.email)
            {
                let direct = m
                    .references
                    .last()
                    .and_then(|s| by_ref.get(s.as_str()))
                    .copied();
                if let Some(i) = direct.or(latest) {
                    let kind = if m.automatic {
                        "automatic"
                    } else if direct.is_some() {
                        "reply"
                    } else {
                        "threadReply"
                    };
                    messages[i]["events"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"kind":kind,"at":m.date,"who":m.from}));
                }
            }
        }
        messages.reverse();
        Ok(json!({"messages":messages}))
    }
}

#[cfg(test)]
pub(crate) fn fixture() -> Tracker {
    Tracker {
        base: "https://unit-test.run.app".into(),
        owner: String::new(),
        key: "k".repeat(43),
        reading: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gmail::mime::parse_message;

    #[test]
    fn only_live_profiles_reuse_valid_credentials_for_the_pinned_service() -> Result<()> {
        let path = std::env::temp_dir().join(random_id());
        for mode in [Mode::Demo, Mode::Preview] {
            let profile = Account {
                mode,
                ..Account::demo()
            };
            assert!(ActivityService::load(&path, &profile).is_none());
        }
        for bad in [
            "http://server.run.app",
            "https://server.run.app/route",
            "https://user@server.run.app",
            "https://server.run.app.evil.test",
        ] {
            assert!(!valid_origin(bad));
        }
        let origin = "https://fixture.run.app".to_string();
        let service = ActivityService::Hosted(origin.clone());
        let db = Mutex::new(Store::memory(Account::demo())?);
        assert!(service.feed(&db, false).is_err());
        assert!(db.lock().unwrap().get(FEED_SETTING)?.is_none());
        let data = SavedFeed {
            origin,
            credentials: Enrollment {
                feed: random_id(),
                signing: "s".repeat(43),
                reading: "r".repeat(43),
            },
        };
        db.lock()
            .unwrap()
            .set(FEED_SETTING, &serde_json::to_string(&data)?)?;
        let feed = service.feed(&db, true)?;
        assert_eq!(
            feed.reading.as_deref(),
            Some(data.credentials.reading.as_str())
        );
        let plan = service.plan(
            &db,
            &Draft {
                text: "https://example.org/test".into(),
                ..Default::default()
            },
        )?;
        assert!(
            plan.html
                .contains(&format!("/v2/{}/o/", data.credentials.feed))
        );
        assert!(!plan.html.contains(&data.credentials.signing));
        assert!(!plan.html.contains(&data.credentials.reading));
        let changed = ActivityService::Hosted("https://other.run.app".into());
        assert!(changed.feed(&db, true).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "Explicit live, synthetic multi-installation test. Does not access Google grants or real mail."]
    fn shared_service_roundtrip() -> Result<()> {
        let origin = hosted_origin().expect("Build with SUPERMAIL_ACTIVITY_ORIGIN");
        let service = ActivityService::Hosted(origin.into());
        let agent = auth::http_agent();
        let db_a = Mutex::new(Store::memory(Account::demo())?);
        let db_b = Mutex::new(Store::memory(Account::demo())?);
        let mut feeds = vec![];
        for db in [&db_a, &db_b] {
            let plan = service.plan(
                db,
                &Draft {
                    text: "https://example.org/synthetic".into(),
                    ..Default::default()
                },
            )?;
            let feed = service.feed(db, false)?;
            let again = service.feed(db, true)?;
            assert!(feed.key == again.key && feed.base == again.base);
            db.lock().unwrap().register_plan("fake", &plan)?;
            let url = plan
                .html
                .split_once("src=\"")
                .unwrap()
                .1
                .split('"')
                .next()
                .unwrap();
            let res = agent
                .get(url)
                .header("User-Agent", "Supermail-isolation-test-bot")
                .call()
                .map_err(|_| anyhow::anyhow!("Cannot reach receiver"))?;
            assert!(res.status().is_success());
            feeds.push((feed, plan.routes[0].0.clone()));
        }
        assert!(feeds[0].0.reading != feeds[1].0.reading && feeds[0].0.base != feeds[1].0.base);
        for (feed, key) in &feeds {
            let mut keys = vec![];
            feed.pages(0, |hits, _| {
                keys.extend(hits.iter().map(|h| h.key.clone()));
                Ok(())
            })
            .map_err(|_| anyhow::anyhow!("Couldn't read shared feed"))?;
            assert!(keys.len() == 1 && &keys[0] == key);
        }
        let response = agent
            .get(format!("{}/events", feeds[0].0.base))
            .header(
                "Authorization",
                format!("Bearer {}", feeds[1].0.reading.as_ref().unwrap()),
            )
            .call()
            .map_err(|_| anyhow::anyhow!("Could not check feed isolation"))?;
        assert_eq!(response.status().as_u16(), 401);
        Ok(())
    }

    #[test]
    fn labelled_links_track_the_destination_and_sent_uses_direct_links() -> Result<()> {
        let url = "https://example.org/a?x=1&b=2#test";
        let draft = Draft {
            id: random_id(),
            track: true,
            text: "See my notes and https://example.org/extra".into(),
            links: vec![DraftLink {
                start: 4,
                end: 12,
                url: url.into(),
            }],
            ..Default::default()
        };
        let plan = fixture().plan(&draft)?;
        assert_eq!(plan.routes.len(), 3);
        assert_eq!(plan.routes[1].1, url);
        assert!(plan.html.contains(">my notes</a>"));
        let sent =
            crate::gmail::mime::parse_message(&json!({"id":"sent","labelIds":["SENT"],"payload":{
                "headers":[{"name":"X-Supermail-Activity","value":"1"}],
                "parts":[{"mimeType":"text/plain","body":{"content":draft.plain_body()?}},
                         {"mimeType":"text/html","body":{"content":plan.html}}]
            }}))?;
        assert!(sent.html.contains(">my notes</a>"), "{}", sent.html);
        assert!(sent.html.contains("https://example.org/a?x=1&amp;b=2#test"));
        assert!(!sent.html.contains(&fixture().base));
        assert!(!sent.html.contains("<img"));
        Ok(())
    }

    #[test]
    fn plan_escapes_and_preserves_links() {
        let url = "https://example.org/a_(b)?a=1&b=2#c";
        let plan = fixture()
            .plan(&Draft {
                text: format!(
                    "<tag>\n({url}). {url} http://user:pass@host.tld/ javascript:alert(1)"
                ),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(plan.routes.len(), 3);
        assert_eq!(plan.routes[1].1, url);
        assert_eq!(plan.routes[2].1, url);
        assert_ne!(plan.routes[1].0, plan.routes[2].0);
        assert!(plan.html.contains("&lt;tag&gt;<br>"));
        assert!(plan.html.contains(&format!("#{}\"", B64.encode(url))));
        assert_eq!(plan.html.matches("<img ").count(), 1);
        assert_eq!(plan.html.matches("<a href=").count(), 2);
        assert!(!plan.html.contains(&fixture().key));
    }

    #[test]
    fn activity_matches_reports_and_replies_once() -> Result<()> {
        let db = Store::memory(Account::demo())?;
        let p = fixture().plan(&Draft {
            text: "https://example.org/".into(),
            ..Default::default()
        })?;
        db.register_plan("d", &p)?;
        db.finish_send(
            &Draft {
                id: "d".into(),
                track: true,
                ..Default::default()
            },
            "one",
            "thread",
            1234,
        )?;
        db.finish_send(
            &Draft {
                id: "d2".into(),
                ..Default::default()
            },
            "two",
            "thread",
            1300,
        )?;
        let mut t = db.thread("thread")?;
        t.messages.push(Message {
            id: "incoming".into(),
            date: 3300,
            from: "test@example.org".into(),
            references: vec!["d@supermail.local".into()],
            ..Default::default()
        });
        db.upsert(&t)?;
        let bounce = parse_message(
            &json!({"id":"report","internalDate":"1400","payload":{"mimeType":"multipart/report","parts":[
                {"mimeType":"message/delivery-status","body":{"content":"Reporting-MTA: dns; example.org\r\n\r\nFinal-Recipient: rfc822; a@example.org\r\nAction: failed\r\nStatus: 5.1.1\r\n\r\nFinal-Recipient: rfc822; b@example.org\r\nAction: delayed\r\nStatus: 4.2.2"}},
                {"mimeType":"text/rfc822-headers","body":{"content":"Message-ID: <d@supermail.local>\r\n"}}
            ]}}),
        )?;
        assert_eq!(bounce.reports.len(), 2);
        assert_eq!(bounce.reports[0].code, "5.1.1");
        let receipt = parse_message(
            &json!({"id":"receipt","internalDate":"1490","payload":{"mimeType":"multipart/report","parts":[
                {"mimeType":"message/disposition-notification","body":{"content":"Original-Message-ID: <d@supermail.local>\r\nFinal-Recipient: rfc822; user@example.org\r\nDisposition: manual-action/MDN-sent-manually; displayed\r\n"}}
            ]}}),
        )?;
        assert_eq!(receipt.reports[0].kind, "receipt");
        let report = Conversation {
            id: "others".into(),
            messages: vec![bounce, receipt],
            ..Default::default()
        };
        db.upsert(&report)?;
        db.upsert(&report)?;
        let hits = vec![
            Hit {
                key: p.routes[1].0.clone(),
                at: 1500,
                kind: "follow".into(),
                source: "unverified".into(),
                client: "Chrome".into(),
                platform: "macOS".into(),
                unique: random_id(),
            },
            Hit {
                key: random_id(),
                at: 1501,
                kind: "image".into(),
                source: "proxy".into(),
                client: "Gmail".into(),
                platform: "Unknown".into(),
                unique: random_id(),
            },
        ];
        db.save_hits(&hits, None)?;
        db.save_hits(&hits, Some(5678))?;
        assert_eq!(db.get("activitySince")?.as_deref(), Some("5678"));
        let view = db.activity("thread")?;
        assert_eq!(view["messages"][0]["tracked"], false);
        assert_eq!(view["messages"][0]["events"], json!([]));
        let first = &view["messages"][1];
        assert_eq!(first["tracked"], true);
        assert_eq!(first["links"][0], "https://example.org/");
        let events = first["events"].as_array().unwrap();
        assert_eq!(events.len(), 5);
        for kind in ["reply", "bounce", "delayed", "follow", "receipt"] {
            assert!(events.iter().any(|e| e["kind"] == kind));
        }
        Ok(())
    }

    #[test]
    #[ignore = "Tests a configured activity service with synthetic keys, no Gmail access"]
    fn hosted_roundtrip() -> Result<()> {
        let root = crate::paths::root()?;
        let account = crate::paths::read_account(&root)?.expect("Missing account");
        let cfg = Tracker::load(&root, &account).expect("Activity configuration unavailable");
        let plan = cfg.plan(&Draft {
            text: "https://example.org/".into(),
            ..Default::default()
        })?;
        let db = Store::memory(Account::demo())?;
        db.register_plan("check", &plan)?;
        db.finish_send(
            &Draft {
                id: "check".into(),
                track: true,
                ..Default::default()
            },
            "mid",
            "thread",
            now(),
        )?;
        let agent = auth::http_agent();
        for attr in ["src=\"", "href=\""] {
            let raw = plan
                .html
                .split_once(attr)
                .unwrap()
                .1
                .split('"')
                .next()
                .unwrap()
                .split('#')
                .next()
                .unwrap();
            let response = agent
                .get(raw)
                .header("User-Agent", "Supermail-test-bot")
                .call()
                .map_err(|_| anyhow::anyhow!("Hosted route unreachable"))?;
            assert!(response.status().is_success());
        }
        cfg.pages(now() - 120000, |hits, stamp| db.save_hits(hits, stamp))
            .map_err(|_| anyhow::anyhow!("Could not fetch activity"))?;
        let view = db.activity("thread")?;
        let events = view["messages"][0]["events"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|e| e["source"] == "automated"));
        assert!(events.iter().any(|e| e["kind"] == "image"));
        assert!(
            events
                .iter()
                .any(|e| e["kind"] == "request" && e["position"] == 1)
        );
        Ok(())
    }
}
