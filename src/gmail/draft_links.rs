//! Recover labelled links from a sanitized Gmail draft. Preserve the supplied
//! plain text, including whitespace, rather than importing arbitrary markup.
use crate::{body::web_url, model::DraftLink};
use html5ever::tokenizer::{
    BufferQueue, CharacterTokens, EndTag, StartTag, TagToken, Token, TokenSink, TokenSinkResult,
    Tokenizer,
};
use std::cell::RefCell;

#[derive(Default)]
struct Anchors {
    active: Option<(String, String)>,
    links: Vec<(String, String)>,
}

#[derive(Default)]
struct Collector(RefCell<Anchors>);

impl TokenSink for Collector {
    type Handle = ();
    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut state = self.0.borrow_mut();
        match token {
            TagToken(t) if &*t.name == "a" && t.kind == StartTag => {
                state.active = t
                    .attrs
                    .iter()
                    .find(|a| &*a.name.local == "href")
                    .map(|a| (a.value.to_string(), String::new()));
            }
            TagToken(t) if &*t.name == "a" && t.kind == EndTag => {
                if let Some((url, label)) = state.active.take() {
                    if !label.trim().is_empty() && state.links.len() < 1000 {
                        state.links.push((url, label));
                    }
                }
            }
            TagToken(t) if &*t.name == "br" => {
                if let Some((_, label)) = state.active.as_mut() {
                    label.push('\n');
                }
            }
            CharacterTokens(s) => {
                if let Some((_, label)) = state.active.as_mut() {
                    label.push_str(&s);
                }
            }
            _ => (),
        }
        TokenSinkResult::Continue
    }
}

pub(super) fn extract(plain: &str, html: &str, tracked: bool) -> (String, Vec<DraftLink>) {
    let tokenizer = Tokenizer::new(Collector::default(), Default::default());
    let input = BufferQueue::default();
    input.push_back(html.into());
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    let mut rest = plain;
    let mut text = String::with_capacity(plain.len());
    let mut links = Vec::new();
    for (mut url, label) in tokenizer.sink.0.into_inner().links {
        if tracked {
            // Never open our own activity routes from Sent. Accept a decoded
            // destination only if the plain part also contains it verbatim.
            if let Some((_, fragment)) = url.split_once('#') {
                if let Some(decoded) = super::mime::unbase64(fragment)
                    .ok()
                    .and_then(|b| String::from_utf8(b).ok())
                {
                    if web_url(&decoded) && rest.contains(&format!("<{decoded}>")) {
                        url = decoded;
                    }
                }
            }
        }
        if !web_url(&url) {
            continue;
        }
        let fallback = format!("{label} <{url}>");
        let (before, after) = if let Some(parts) = rest.split_once(&fallback) {
            parts
        } else if !tracked {
            let Some(parts) = rest.split_once(&label) else {
                continue;
            };
            parts
        } else {
            continue;
        };
        text.push_str(before);
        let start = text.len();
        text.push_str(&label);
        links.push(DraftLink {
            start,
            end: text.len(),
            url,
        });
        rest = after;
    }
    text.push_str(rest);
    (text, links)
}
