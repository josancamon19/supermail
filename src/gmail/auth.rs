//! Installed-app OAuth. Only the public desktop client configuration can be shared
//! with another tool. The user's grant is made in the system browser for this app.
use crate::{
    model::{Account, Mode, random_id},
    paths,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};
use url::Url;

const SCOPE: &str = "https://www.googleapis.com/auth/gmail.modify";
const CALENDAR_SCOPE: &str = "https://www.googleapis.com/auth/calendar.events.readonly";
const TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "app.supermail.desktop.google";

pub fn http_agent() -> Agent {
    Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(45)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .user_agent(concat!("Supermail/", env!("CARGO_PKG_VERSION"), " (gzip)"))
        .build()
        .into()
}

#[derive(Serialize, Deserialize)]
struct Client {
    client_id: String,
    #[serde(default)]
    client_secret: String,
}

#[derive(Serialize, Deserialize)]
struct Grant {
    client: Client,
    refresh_token: String,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    expires_in: u64,
    #[serde(default)]
    refresh_token: String,
    scope: Option<String>,
}

fn client_json(json: &[u8]) -> Result<Client> {
    let value: serde_json::Value =
        serde_json::from_slice(json).context("Choose a Google Desktop app OAuth JSON file")?;
    ensure!(
        value.get("web").is_none(),
        "Use a Desktop app OAuth client, not a web client"
    );
    let client: Client = serde_json::from_value(value.get("installed").cloned().unwrap_or(value))
        .context("The OAuth client JSON is missing its client ID")?;
    ensure!(
        client.client_id.ends_with(".apps.googleusercontent.com")
            && client
                .client_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)),
        "Invalid Google desktop client"
    );
    Ok(client)
}

// An explicit override belongs to the user. An unrelated tool's registration
// is a convenience for local builds only. Never probe it in a hosted download.
fn local_client_path(
    root: &Path,
    override_path: Option<PathBuf>,
    hosted: bool,
    home: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    [override_path, Some(root.join("client.json"))]
        .into_iter()
        .flatten()
        .find(|path| path.is_file())
        .or_else(|| {
            if hosted {
                return None;
            }
            let path = home()?.join("Library/Application Support/gogcli/credentials.json");
            path.is_file().then_some(path)
        })
}

fn local_client(root: &Path) -> Option<PathBuf> {
    local_client_path(
        root,
        env::var_os("SUPERMAIL_GOOGLE_CLIENT").map(Into::into),
        crate::activity::hosted_origin().is_some(),
        || paths::home().ok(),
    )
}

fn sign_in_client(root: &Path, provided: Option<&str>, hint: Option<&Account>) -> Result<Client> {
    if let Some(json) = provided.filter(|s| !s.is_empty()) {
        return client_json(json.as_bytes());
    }
    // A reauthorization (including adding Calendar) must stay on the same
    // registration where possible. A deleted Keychain entry can be recovered.
    if let Some(account) = hint.filter(|a| a.mode == Mode::Gmail) {
        if let Ok(grant) = load_grant(&account.email) {
            return Ok(grant.client);
        }
    }
    if let Some(path) = local_client(root) {
        ensure!(
            path.metadata()?.len() < 65536,
            "OAuth client configuration is too large"
        );
        return client_json(&fs::read(path)?);
    }
    if let Some(base) = crate::activity::hosted_origin() {
        return published_client(base);
    }
    bail!("Choose the JSON file for a Google Desktop app OAuth client")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicId {
    client_id: String,
}

impl PublicId {
    fn into_client(self, expected_project: Option<&str>) -> Result<Client> {
        let (project, name) = self
            .client_id
            .strip_suffix(".apps.googleusercontent.com")
            .and_then(|s| s.split_once('-'))
            .context("Invalid Supermail sign-in configuration")?;
        ensure!(
            !project.is_empty()
                && project.bytes().all(|b| b.is_ascii_digit())
                && !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                && expected_project.is_none_or(|expected| expected == project),
            "The sign-in configuration does not match Supermail's Google project."
        );
        Ok(Client {
            client_id: self.client_id,
            client_secret: String::new(),
        })
    }
}

// This lookup happens only on a user's explicit sign-in. The public
// directory can supply an identifier, never authorization endpoints or
// credentials. The system browser and this Mac talk directly to Google.
fn published_client(base: &str) -> Result<Client> {
    let mut response = http_agent()
        .get(format!("{base}/v2/desktop"))
        .config()
        .timeout_global(Some(Duration::from_secs(12)))
        .build()
        .call()
        .map_err(|_| anyhow!("Couldn't reach Supermail to start Google sign-in. Try again."))?;
    match response.status().as_u16() {
        200 => {}
        404 => bail!("The publisher hasn’t enabled Google sign-in for this download yet."),
        _ => bail!("Google sign-in is temporarily unavailable. Please try again."),
    }
    let id: PublicId = response
        .body_mut()
        .with_config()
        .limit(1024)
        .read_json()
        .context("Invalid Supermail sign-in configuration")?;
    id.into_client(option_env!("SUPERMAIL_GOOGLE_PROJECT_NUMBER").filter(|s| !s.is_empty()))
}

pub fn configured(root: &Path) -> bool {
    local_client(root).is_some()
}

#[cfg(target_os = "macos")]
fn save_grant(email: &str, grant: &Grant) -> Result<()> {
    security_framework::passwords::set_generic_password(
        KEYCHAIN_SERVICE,
        email,
        &serde_json::to_vec(grant)?,
    )
    .context("Allow Supermail to save its grant to Keychain")
}
#[cfg(not(target_os = "macos"))]
fn save_grant(_: &str, _: &Grant) -> Result<()> {
    bail!("Keychain requires macOS")
}

#[cfg(target_os = "macos")]
fn load_grant(email: &str) -> Result<Grant> {
    let bytes = security_framework::passwords::get_generic_password(KEYCHAIN_SERVICE, email)
        .context("Sign in again to use Gmail, or allow Supermail to use Keychain")?;
    serde_json::from_slice(&bytes).context("Sign in again to use Gmail")
}
#[cfg(not(target_os = "macos"))]
fn load_grant(_: &str) -> Result<Grant> {
    bail!("Keychain requires macOS")
}

pub fn forget(email: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    if let Err(e) = security_framework::passwords::delete_generic_password(KEYCHAIN_SERVICE, email)
    {
        if e.code() != -25300 {
            return Err(e).context("Could not remove Supermail's Keychain entry");
        }
    }
    let _ = email;
    Ok(())
}

fn exchange(agent: &Agent, client: &Client, extra: &[(&str, &str)]) -> Result<Token> {
    let mut params = vec![("client_id", client.client_id.as_str())];
    if !client.client_secret.is_empty() {
        params.push(("client_secret", &client.client_secret));
    }
    params.extend_from_slice(extra);
    let mut response = agent
        .post(TOKEN_URI)
        .send_form(params)
        .map_err(|_| anyhow!("Unable to reach Google. Check your connection and retry."))?;
    if !response.status().is_success() {
        let error = response.body_mut().read_json::<serde_json::Value>().ok();
        match error.as_ref().and_then(|e| e["error"].as_str()) {
            Some("invalid_grant") => {
                bail!("Google authorization expired. Sign in again to resume sync.")
            }
            Some("invalid_client") => {
                bail!("Google rejected this client. Choose another Desktop app JSON.")
            }
            _ => bail!("Google could not authorize Supermail. Sign in again."),
        }
    }
    let token: Token = response
        .body_mut()
        .read_json()
        .context("Google returned an invalid token response")?;
    if let Some(ref scopes) = token.scope {
        ensure!(
            scopes
                .split_whitespace()
                .any(|s| s == SCOPE || s == "https://mail.google.com/"),
            "Allow Gmail access in the Google consent screen"
        );
    }
    ensure!(!token.access_token.is_empty(), "Missing access token");
    Ok(token)
}

/// A single refresh is shared by every fetch worker for this mailbox.
pub(super) struct Session {
    email: String,
    cached: Mutex<Option<(Instant, String)>>,
}
impl Session {
    pub fn new(email: String) -> Self {
        Self {
            email,
            cached: Mutex::new(None),
        }
    }
    pub fn access(&self, agent: &Agent) -> Result<String> {
        let mut guard = self.cached.lock().unwrap();
        if let Some((expires, value)) = &*guard {
            if *expires > Instant::now() {
                return Ok(value.clone());
            }
        }
        let mut grant = load_grant(&self.email)?;
        let token = exchange(
            agent,
            &grant.client,
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &grant.refresh_token),
            ],
        )?;
        if !token.refresh_token.is_empty() {
            grant.refresh_token = token.refresh_token;
            save_grant(&self.email, &grant)?;
        }
        *guard = Some((
            Instant::now() + Duration::from_secs(token.expires_in.saturating_sub(90)),
            token.access_token.clone(),
        ));
        Ok(token.access_token)
    }
    pub fn invalidate(&self, previous: &str) {
        let mut guard = self.cached.lock().unwrap();
        if guard.as_ref().is_some_and(|(_, val)| val == previous) {
            *guard = None;
        }
    }
    pub fn reset(&self) {
        *self.cached.lock().unwrap() = None;
    }
}

fn parse_callback(line: &str, state: &str) -> Option<Result<String>> {
    let target = line.strip_prefix("GET ")?.split_once(' ')?.0;
    if !target.starts_with("/?") {
        return None;
    }
    let u = Url::parse(&format!("http://127.0.0.1{target}")).ok()?;
    let get = |key: &str| {
        u.query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    if get("state")? != state {
        return None;
    }
    Some(
        get("code")
            .filter(|v| !v.is_empty())
            .context("Sign-in was cancelled. You can try again."),
    )
}

fn callback(socket: &mut TcpStream, state: &str) -> Option<Result<String>> {
    use std::io::Read;
    socket.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut line = String::new();
    BufReader::new((&mut *socket).take(16_384))
        .read_line(&mut line)
        .ok()?;
    let answer = parse_callback(&line, state);
    let (code, message) = match answer {
        Some(Ok(_)) => (
            "200 OK",
            "Return to Supermail to finish connecting. You can close this tab.",
        ),
        Some(Err(_)) => (
            "400 Bad Request",
            "Sign-in cancelled. You can close this tab.",
        ),
        None => ("400 Bad Request", "Invalid sign-in request."),
    };
    let _ = write!(
        socket,
        "HTTP/1.1 {code}\r\nContent-Length: {}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{message}",
        message.len()
    );
    answer
}

fn authorization_url(
    client_id: &str,
    redirect: &str,
    state: &str,
    verifier: &str,
    hint: Option<&Account>,
    calendar: bool,
) -> Result<Url> {
    let scope = if calendar {
        format!("{SCOPE} {CALENDAR_SCOPE}")
    } else {
        SCOPE.to_owned()
    };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut u = Url::parse("https://accounts.google.com/o/oauth2/v2/auth")?;
    u.query_pairs_mut().extend_pairs([
        ("client_id", client_id),
        ("redirect_uri", redirect),
        ("response_type", "code"),
        ("scope", scope.as_str()),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("state", state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ]);
    if let Some(a) = hint {
        u.query_pairs_mut().append_pair("login_hint", &a.email);
    }
    Ok(u)
}

pub fn authorize(
    root: &Path,
    json: Option<&str>,
    hint: Option<&Account>,
    cancel: &AtomicBool,
) -> Result<Account> {
    authorize_with_calendar(root, json, hint, cancel, false)
}

pub fn authorize_with_calendar(
    root: &Path,
    json: Option<&str>,
    hint: Option<&Account>,
    cancel: &AtomicBool,
    calendar: bool,
) -> Result<Account> {
    let client = sign_in_client(root, json, hint)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let redirect = format!("http://{}/", listener.local_addr()?);
    let state = random_id();
    let verifier = format!("{}{}", random_id(), random_id());
    let u = authorization_url(
        &client.client_id,
        &redirect,
        &state,
        &verifier,
        hint,
        calendar,
    )?;
    let status = Command::new("/usr/bin/open")
        .arg(u.as_str())
        .status()
        .context("Could not open your browser")?;
    ensure!(status.success(), "Could not open Google in your browser");
    let end = Instant::now() + Duration::from_secs(600);
    let code = loop {
        ensure!(!cancel.load(Ordering::Relaxed), "Sign-in cancelled");
        ensure!(Instant::now() < end, "Google sign-in timed out. Try again.");
        match listener.accept() {
            Ok((mut stream, _)) => {
                if let Some(answer) = callback(&mut stream, &state) {
                    break answer?;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(80))
            }
            Err(e) => return Err(e.into()),
        }
    };
    drop(listener);
    let agent = http_agent();
    let token = exchange(
        &agent,
        &client,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &verifier),
            ("redirect_uri", &redirect),
        ],
    )?;
    ensure!(
        !token.refresh_token.is_empty(),
        "Google did not return a refresh token. Sign in again."
    );
    if calendar {
        ensure!(
            token.scope.as_deref().is_some_and(|s| s
                .split_whitespace()
                .any(|v| v == CALENDAR_SCOPE
                    || v == "https://www.googleapis.com/auth/calendar.readonly"
                    || v == "https://www.googleapis.com/auth/calendar")),
            "Allow read-only Calendar access to display events"
        );
    }
    let mut res = agent
        .get("https://gmail.googleapis.com/gmail/v1/users/me/profile")
        .header("Authorization", format!("Bearer {}", token.access_token))
        .call()
        .map_err(|_| anyhow!("Could not reach Gmail"))?;
    ensure!(
        res.status().is_success(),
        "Gmail refused access. Enable the Gmail API in your client project and try again."
    );
    let body = res.body_mut().read_json::<serde_json::Value>()?;
    let email = body["emailAddress"]
        .as_str()
        .context("Missing Gmail address")?
        .to_lowercase();
    if let Some(a) = hint {
        ensure!(
            email.eq_ignore_ascii_case(&a.email),
            "Please sign in with the account shown in Supermail"
        );
    }
    let name = hint
        .map(|a| a.name.clone())
        .unwrap_or_else(|| email.split('@').next().unwrap_or_default().to_string());
    ensure!(!cancel.load(Ordering::Relaxed), "Sign-in cancelled");
    save_grant(
        &email,
        &Grant {
            client,
            refresh_token: token.refresh_token,
        },
    )?;
    Ok(Account {
        email,
        name,
        mode: Mode::Gmail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn download_discovers_a_public_id_and_requests_only_selected_scopes() {
        let project = option_env!("SUPERMAIL_GOOGLE_PROJECT_NUMBER")
            .filter(|s| !s.is_empty())
            .unwrap_or("123456");
        let id = format!("{project}-test.apps.googleusercontent.com");
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.server_addr());
        let payload = serde_json::json!({"client_id": id}).to_string();
        let worker = thread::spawn(move || {
            let request = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            assert_eq!(request.url(), "/v2/desktop");
            assert!(
                !request
                    .headers()
                    .iter()
                    .any(|header| header.field.equiv("Authorization"))
            );
            request
                .respond(tiny_http::Response::from_string(payload))
                .unwrap();
        });
        let client = published_client(&base).unwrap();
        worker.join().unwrap();
        assert_eq!(client.client_id, id);
        assert!(client.client_secret.is_empty());
        let redirect = "http://127.0.0.1:54321/";
        let verifier = format!("{}{}", random_id(), random_id());
        for calendar in [false, true] {
            let url = authorization_url(
                &client.client_id,
                redirect,
                "test-state",
                &verifier,
                None,
                calendar,
            )
            .unwrap();
            assert_eq!(
                url.origin().ascii_serialization(),
                "https://accounts.google.com"
            );
            assert_eq!(url.path(), "/o/oauth2/v2/auth");
            assert!(!url.as_str().contains(&verifier));
            let params = url
                .query_pairs()
                .collect::<std::collections::HashMap<_, _>>();
            assert_eq!(params["client_id"], id);
            assert_eq!(params["redirect_uri"], redirect);
            assert_eq!(params["state"], "test-state");
            assert_eq!(params["access_type"], "offline");
            assert_eq!(params["code_challenge_method"], "S256");
            assert_eq!(
                params["code_challenge"],
                URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
            );
            assert!(!params.contains_key("client_secret"));
            let scope = if calendar {
                format!("{SCOPE} {CALENDAR_SCOPE}")
            } else {
                SCOPE.to_owned()
            };
            assert_eq!(params["scope"], scope);
        }
    }

    #[test]
    fn only_accept_our_own_callback() {
        assert!(parse_callback("GET /?code=a&state=wrong HTTP/1.1", "right").is_none());
        assert!(parse_callback("GET /?code=a HTTP/1.1", "right").is_none());
        assert!(parse_callback("POST /?code=a&state=right HTTP/1.1", "right").is_none());
        assert!(
            parse_callback("GET /?state=right&error=access_denied HTTP/1.1", "right")
                .unwrap()
                .is_err()
        );
        assert_eq!(
            parse_callback("GET /?code=a%2Fb&state=right HTTP/1.1", "right")
                .unwrap()
                .unwrap(),
            "a/b"
        );
    }
    #[test]
    fn hosted_downloads_never_probe_another_apps_registration() {
        let root = env::temp_dir().join(random_id());
        fs::create_dir(&root).unwrap();
        let no_gog = || panic!("looked for a gog registration");
        assert_eq!(local_client_path(&root, None, true, no_gog), None);
        let explicit = root.join("custom.json");
        let local = root.join("client.json");
        fs::write(&local, b"{}").unwrap();
        fs::write(&explicit, b"{}").unwrap();
        assert_eq!(local_client_path(&root, None, true, no_gog), Some(local));
        assert_eq!(
            local_client_path(&root, Some(explicit.clone()), true, no_gog),
            Some(explicit)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn directory_must_return_only_a_public_id_for_the_publisher() {
        let id = || PublicId {
            client_id: "123456-sample.apps.googleusercontent.com".to_owned(),
        };
        assert!(
            id().into_client(Some("123456"))
                .unwrap()
                .client_secret
                .is_empty()
        );
        assert!(id().into_client(Some("12345")).is_err());
        assert!(id().into_client(Some("999999")).is_err());
        for invalid in ["-sample", "abc-test", "123456-", "123456-bad.name"] {
            assert!(
                PublicId {
                    client_id: format!("{invalid}.apps.googleusercontent.com")
                }
                .into_client(None)
                .is_err()
            );
        }
        assert!(serde_json::from_str::<PublicId>(
            r#"{"client_id":"123456-sample.apps.googleusercontent.com","client_secret":"unexpected"}"#
        ).is_err());
    }

    #[test]
    fn accepts_desktop_config_only() {
        assert!(client_json(br#"{"web":{"client_id":"id.apps.googleusercontent.com"}}"#).is_err());
        assert!(
            client_json(br#"{"installed":{"client_id":"id.apps.googleusercontent.com"}}"#).is_ok()
        );
        assert!(client_json(br#"{"client_id":"id.apps.googleusercontent.com"}"#).is_ok());
        assert!(client_json(br#"{"client_id":"malformed"}"#).is_err());
    }
}
