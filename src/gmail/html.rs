//! Preserve a small presentation vocabulary. No sender CSS selectors,
//! positioning, URL-valued properties, external images, forms or identifiers.
use ammonia::{Builder, UrlRelative};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

fn color(value: &str) -> bool {
    if let Some(hex) = value.strip_prefix('#') {
        return matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|c| c.is_ascii_hexdigit());
    }
    if let Some((name, fields)) = value.split_once('(') {
        return matches!(name, "rgb" | "rgba" | "hsl" | "hsla")
            && fields.strip_suffix(')').is_some_and(|fields| {
                fields
                    .bytes()
                    .all(|c| c.is_ascii_digit() || b",. %".contains(&c))
            });
    }
    value.len() <= 22 && value.bytes().all(|c| c.is_ascii_alphabetic())
}

fn dimension(token: &str, max: f32) -> bool {
    if token == "0" {
        return true;
    }
    for (suffix, scale) in [
        ("rem", 16.),
        ("em", 16.),
        ("px", 1.),
        ("pt", 1.33),
        ("%", 0.16),
    ] {
        if let Some(num) = token.strip_suffix(suffix) {
            return num.bytes().all(|c| c == b'.' || c.is_ascii_digit())
                && num
                    .parse::<f32>()
                    .is_ok_and(|x| x * scale <= max && (suffix != "%" || x <= 200.));
        }
    }
    false
}

fn style(raw: &str) -> Option<String> {
    let mut out = String::new();
    for pair in raw.split(';').take(80) {
        let Some((key, value)) = pair.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().to_ascii_lowercase();
        let v = value.trim_end_matches("!important").trim();
        if v.is_empty() || v.len() > 100 {
            continue;
        }
        let mut k = key.as_str();
        let safe = match k {
            "background" => {
                k = "background-color";
                color(v)
            }
            "color" | "background-color" | "border-color" => color(v),
            "font-style" => matches!(v, "italic" | "normal" | "oblique"),
            "font-weight" => matches!(
                v,
                "bold"
                    | "normal"
                    | "bolder"
                    | "300"
                    | "400"
                    | "500"
                    | "600"
                    | "700"
                    | "800"
                    | "900"
            ),
            "font-size" => dimension(v, 48.),
            "line-height" => {
                dimension(v, 60.) || v.parse::<f32>().is_ok_and(|n| (0.9..=2.5).contains(&n))
            }
            "text-align" => matches!(v, "left" | "right" | "center" | "start" | "end" | "justify"),
            "text-decoration" => matches!(v, "underline" | "line-through" | "none"),
            "vertical-align" => matches!(
                v,
                "top" | "bottom" | "middle" | "baseline" | "sub" | "super"
            ),
            "white-space" => matches!(v, "pre-wrap" | "pre-line" | "normal"),
            "display" => matches!(v, "none" | "inline-block" | "block" | "inline"),
            "padding" | "padding-left" | "padding-right" | "padding-top" | "padding-bottom"
            | "margin" | "margin-left" | "margin-right" | "margin-top" | "margin-bottom"
            | "border-radius" => v
                .split_ascii_whitespace()
                .all(|t| dimension(t, 64.) || (k.starts_with("margin") && t == "auto")),
            "border" | "border-left" | "border-top" | "border-bottom" | "border-right" => v
                .split_ascii_whitespace()
                .all(|t| dimension(t, 6.) || color(t)),
            "border-collapse" => matches!(v, "collapse" | "separate"),
            "width" | "max-width" => {
                dimension(v, 840.)
                    && v.strip_suffix('%')
                        .is_none_or(|x| x.parse::<f32>().is_ok_and(|n| n <= 100.))
            }
            "mso-hide" if v == "all" => {
                out.push_str("display:none;");
                false
            }
            "max-height" if matches!(v, "0px" | "0") => {
                out.push_str("display:none;");
                false
            }
            _ => false,
        };
        if safe {
            out.push_str(k);
            out.push(':');
            out.push_str(v);
            out.push(';');
        }
    }
    (!out.is_empty()).then_some(out)
}

fn filter<'a>(tag: &str, attr: &str, value: &'a str) -> Option<Cow<'a, str>> {
    let v = value.trim();
    if tag == "img" {
        return match attr {
            "alt" if !v.is_empty() && v.len() <= 300 && !v.contains("://") => Some(v.into()),
            "src"
                if v.starts_with("cid:")
                    && v.len() <= 350
                    && !v.chars().any(char::is_whitespace) =>
            {
                Some(v.into())
            }
            _ => None,
        };
    }
    let safe = match attr {
        "rel" => tag == "a" && v == "noopener noreferrer",
        "href" => matches!(
            v.split_once(':')?.0.to_ascii_lowercase().as_str(),
            "http" | "https" | "mailto"
        ),
        "style" => return style(v).map(Cow::Owned),
        "class" => {
            return v.split_ascii_whitespace().find_map(|s| {
                match s.to_ascii_lowercase().as_str() {
                    "gmail_quote" | "yahoo_quoted" | "protonmail_quote" => {
                        Some(Cow::Borrowed("mail-quote"))
                    }
                    "preheader" | "preheader-text" | "preheader_text" | "preview-text"
                    | "previewtext" | "hiddenpreheader" => Some(Cow::Borrowed("mail-preview")),
                    _ => None,
                }
            });
        }
        "hidden" => true,
        "dir" => matches!(v, "auto" | "rtl" | "ltr"),
        "valign" => matches!(v, "middle" | "top" | "bottom"),
        "align" => matches!(v, "left" | "right" | "center" | "justify"),
        "color" | "bgcolor" => color(v),
        "width" => {
            v.parse::<u16>().is_ok_and(|x| x <= 840)
                || v.strip_suffix('%')
                    .is_some_and(|x| x.parse::<u16>().is_ok_and(|x| x <= 100))
        }
        "colspan" | "rowspan" => v.parse::<u8>().is_ok_and(|x| (1..=32).contains(&x)),
        "cellpadding" | "cellspacing" | "border" => v.parse::<u8>().is_ok_and(|x| x <= 32),
        "role" => v == "presentation",
        "start" => v.parse::<u32>().is_ok(),
        _ => false,
    };
    safe.then(|| v.into())
}

pub fn clean_html(s: &str) -> String {
    static RULES: LazyLock<Builder<'static>> = LazyLock::new(|| {
        let mut b = Builder::default();
        b.tags("a p br div span center b i strong em ul ol li pre code kbd s u del ins blockquote table thead tbody tfoot caption tr td th h1 h2 h3 h4 h5 h6 hr small sub sup font img section article header footer address figure figcaption mark dl dt dd wbr".split_ascii_whitespace().collect())
        .generic_attributes(HashSet::from(["class","style","dir","hidden"]))
        .tag_attributes(HashMap::from([
            ("a",HashSet::from(["href"])),
            ("img",HashSet::from(["src","alt"])),
            ("font",HashSet::from(["color"])),
            ("ol",HashSet::from(["start"])),
            ("table",HashSet::from(["role","width","bgcolor","cellpadding","cellspacing","border","align"])),
            ("tr",HashSet::from(["align","valign","bgcolor"])),
            ("td",HashSet::from(["width","align","valign","colspan","rowspan","bgcolor"])),
            ("th",HashSet::from(["width","align","valign","colspan","rowspan","bgcolor"])),
            ("div",HashSet::from(["align"])),
            ("p",HashSet::from(["align"])),
        ]))
        .url_schemes(HashSet::from(["https","http","mailto","cid"]))
        .url_relative(UrlRelative::Deny)
        .attribute_filter(filter)
        .link_rel(Some("noopener noreferrer"))
        .add_clean_content_tags(["head","title","iframe","object","svg","math","template","noscript","video","audio","canvas","button","textarea","select"]);
        b
    });
    RULES.clean(s).to_string().replace("<img>", "")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_typography_and_tables_without_remote_resources_or_ui_controls() {
        let h = clean_html(
            r##"<style>body{display:none}</style><span class="preheader">summary</span>
            <table width="600" role="presentation" cellpadding="6"><tr><td colspan="2" align="center" style="padding: 12px 8px;background:#e0e0ff;position:fixed;top:0;display:block;background-image:url(https://tracking.invalid)">
            <a class="mail-row" data-act="send" style="font-size:18px;line-height:1.3;font-weight:600;color:rgb(45,40,66);border:1px solid #abc" href="https://example.org/">Open</a>
            <img src="https://tracking.invalid/pixel" onerror="alert(1)"><img src="cid:logo" alt="Brand"><img srcset="https://tracking.invalid/" alt="Useful title"></td></tr></table>"##,
        );
        for s in [
            "mail-preview",
            "colspan=\"2\"",
            "padding:12px 8px",
            "background-color:#e0e0ff",
            "font-weight:600",
            "cid:logo",
            "Useful title",
            "https://example.org/",
        ] {
            assert!(h.contains(s), "{h}");
        }
        for s in [
            "tracking",
            "onerror",
            "mail-row",
            "data-act",
            "position:",
            "srcset",
            "<style",
        ] {
            assert!(!h.contains(s), "{h}");
        }
    }
    #[test]
    fn rejects_unsafe_urls_and_unbounded_styles() {
        let h = clean_html(
            r#"<a href="cid:not-a-link" style="width:99999px;font-size:580px;margin:-9px;color:var(--paper);border:url(https://example.org);background:u\72l(x)">Link</a><img src="data:text/html,hello">"#,
        );
        assert_eq!(h, "<a rel=\"noopener noreferrer\">Link</a>");
    }
}
