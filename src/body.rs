//! Render the same editable text for plain mail, HTML and optional activity links.
use crate::model::Draft;
use anyhow::{Result, ensure};
use html_escape::{encode_double_quoted_attribute, encode_text};
use std::borrow::Cow;
use url::Url;

pub(crate) fn web_url(s: &str) -> bool {
    s.len() <= 8192
        && !s
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '<' | '>'))
        && Url::parse(s).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.has_host()
                && u.username().is_empty()
                && u.password().is_none()
        })
}

impl Draft {
    pub(crate) fn validate_links(&self) -> Result<()> {
        let mut last = 0;
        ensure!(self.links.len() <= 1000, "Too many links in this message");
        for link in &self.links {
            ensure!(
                last <= link.start
                    && link.start < link.end
                    && self.text.get(link.start..link.end).is_some()
                    && web_url(&link.url),
                "Invalid link in this message"
            );
            last = link.end;
        }
        Ok(())
    }

    // Show the destination to recipients who read only the plain MIME part.
    pub(crate) fn plain_body(&self) -> Result<Cow<'_, str>> {
        if self.links.is_empty() {
            return Ok(Cow::Borrowed(&self.text));
        }
        self.validate_links()?;
        let mut out = String::with_capacity(self.text.len());
        let mut start = 0;
        for link in &self.links {
            out.push_str(&self.text[start..link.end]);
            if self.text[link.start..link.end] != link.url {
                out.push_str(" <");
                out.push_str(&link.url);
                out.push('>');
            }
            start = link.end;
        }
        out.push_str(&self.text[start..]);
        Ok(Cow::Owned(out))
    }

    pub(crate) fn html_body(
        &self,
        mut route: impl FnMut(&str) -> Option<String>,
    ) -> Result<String> {
        self.validate_links()?;
        let mut html = String::from("<div style=\"white-space:pre-wrap;overflow-wrap:anywhere\">");
        let mut start = 0;
        for link in &self.links {
            render_text(&mut html, &self.text[start..link.start], &mut route);
            anchor(
                &mut html,
                &self.text[link.start..link.end],
                &link.url,
                &mut route,
            );
            start = link.end;
        }
        render_text(&mut html, &self.text[start..], &mut route);
        html.push_str("</div>");
        Ok(html.replace("\r\n", "\n").replace('\n', "<br>"))
    }

    pub(crate) fn direct_html(&self) -> Result<String> {
        if self.links.is_empty() {
            return Ok(String::new());
        }
        self.html_body(|_| None)
    }
}

fn anchor(
    out: &mut String,
    label: &str,
    url: &str,
    route: &mut impl FnMut(&str) -> Option<String>,
) {
    let routed = route(url);
    out.push_str("<a href=\"");
    out.push_str(&encode_double_quoted_attribute(
        routed.as_deref().unwrap_or(url),
    ));
    out.push_str("\">");
    out.push_str(&encode_text(label));
    out.push_str("</a>");
}

// Recognize standalone URLs outside explicit links only. In particular, a
// link label that resembles a URL must never produce a nested anchor.
fn render_text(out: &mut String, text: &str, route: &mut impl FnMut(&str) -> Option<String>) {
    for word in text.split_inclusive(char::is_whitespace) {
        let rest = word.trim_start_matches(['(', '[', '<', '"', '\'', '“']);
        if !(rest.starts_with("https://") || rest.starts_with("http://")) {
            out.push_str(&encode_text(word));
            continue;
        }
        let mut link = rest
            .trim_end()
            .trim_end_matches(['.', ',', '!', ';', ']', '>', '"', '\'', '”']);
        let excess = link
            .matches(')')
            .count()
            .saturating_sub(link.matches('(').count());
        let trailing = link.len() - link.trim_end_matches(')').len();
        link = &link[..link.len() - excess.min(trailing)];
        if web_url(link) {
            out.push_str(&encode_text(&word[..word.len() - rest.len()]));
            anchor(out, link, link, route);
            out.push_str(&encode_text(&rest[link.len()..]));
        } else {
            out.push_str(&encode_text(word));
        }
    }
}
