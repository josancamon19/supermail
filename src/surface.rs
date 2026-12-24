//! One document is bundled into the executable. The normal Mac app speaks IPC
//! only. The opt-in HTTP harness is bound to loopback and only has fake mail.
use crate::{
    app::{App, Request},
    model::random_id,
};
use anyhow::{Result, anyhow};
use std::io::Read;
use tiny_http::{Header, Method, Response, Server};

#[derive(Copy, Clone, PartialEq)]
pub enum Check {
    None,
    Demo,
    Cache,
}

pub fn document(check: Check) -> String {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let font = STANDARD.encode(include_bytes!("../resources/fonts/inter-latin.woff2"));
    let nonce = random_id();
    let shared = concat!(
        include_str!("../ui/icons.js"),
        "\n",
        include_str!("../ui/tabs.js")
    );
    let scripts = concat!(
        include_str!("../ui/core.js"),
        "\n",
        include_str!("../ui/rich.js"),
        "\n",
        include_str!("../ui/mail.js"),
        "\n",
        include_str!("../ui/links.js"),
        "\n",
        include_str!("../ui/compose.js"),
        "\n",
        include_str!("../ui/time.js"),
        "\n",
        include_str!("../ui/dialogs.js"),
        "\n",
        include_str!("../ui/organize.js"),
        "\n",
        include_str!("../ui/calendar.js"),
        "\n",
        include_str!("../ui/activity.js"),
        "\n",
        include_str!("../ui/main.js")
    );
    include_str!("../ui/shell.html")
        .replace("{{nonce}}", &nonce)
        .replace("{{style}}", include_str!("../ui/style.css"))
        .replace("{{font}}", &font)
        .replace("{{shared}}", shared)
        .replace("{{script}}", scripts)
        .replace(
            "{{smoke}}",
            match check {
                Check::Demo => include_str!("../ui/smoke.js"),
                Check::Cache => include_str!("../ui/cache-check.js"),
                Check::None => "",
            },
        )
}

pub fn serve(port: u16, extra: usize) -> Result<()> {
    let app = App::start(None, true)?;
    app.load_fixture(extra)?;
    let addr = format!("127.0.0.1:{port}");
    let server = Server::http(&addr).map_err(|e| anyhow!(e.to_string()))?;
    let host = server.server_addr().to_string();
    let origin = format!("http://{host}");
    println!("Supermail demo on {origin}/ (in-memory sample mailbox only)");
    for mut req in server.incoming_requests() {
        let header = |key: &'static str| {
            req.headers()
                .iter()
                .find(|h| h.field.equiv(key))
                .map(|h| h.value.as_str())
        };
        let (status, mime, body) = if header("Host") != Some(&host) {
            (403, "text/plain", "Invalid host".into())
        } else if req.method() == &Method::Get && req.url() == "/" {
            (200, "text/html; charset=utf-8", document(Check::None))
        } else if req.method() == &Method::Post
            && req.url() == "/api"
            && header("Origin") == Some(&origin)
            && header("X-Supermail") == Some("1")
            && header("Content-Type") == Some("application/json")
            && req.body_length().is_some_and(|n| n <= 36 * 1024 * 1024)
        {
            let mut bytes = Vec::with_capacity(req.body_length().unwrap_or(0));
            let body = if req
                .as_reader()
                .take(36 * 1024 * 1024)
                .read_to_end(&mut bytes)
                .is_ok()
            {
                serde_json::from_slice::<Request>(&bytes)
                    .ok()
                    .map(|r| app.respond(r))
            } else {
                None
            };
            (
                if body.is_some() { 200 } else { 400 },
                "application/json",
                body.unwrap_or_default(),
            )
        } else if req.url() == "/favicon.ico" {
            (204, "image/x-icon", String::new())
        } else {
            (403, "text/plain", "This request is unavailable".into())
        };
        let mut response = Response::from_string(body).with_status_code(status);
        for (key, v) in [
            ("Content-Type", mime),
            ("X-Content-Type-Options", "nosniff"),
            ("X-Frame-Options", "DENY"),
            ("Referrer-Policy", "no-referrer"),
            ("Cache-Control", "no-store"),
        ] {
            response.add_header(Header::from_bytes(key.as_bytes(), v.as_bytes()).unwrap());
        }
        let _ = req.respond(response);
    }
    Ok(())
}
