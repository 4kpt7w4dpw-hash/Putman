//! Bridge to the browser extension: it hands over the cookies and requests of chosen domains.

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::capture_proxy::{capture_push, TrafficSource, CapturedRequest};
use super::mock_server::{read_request, MockRequest};
use super::Cookie;

const FILES: [(&str, &str); 2] = [
    ("manifest.json", include_str!("../../assets/interceptor/manifest.json")),
    ("background.js", include_str!("../../assets/interceptor/background.js")),
];
/// The extension asks for its settings every 30 seconds.
const ALIVE: Duration = Duration::from_secs(75);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InterceptorSettings {
    pub enabled: bool,
    pub port: u16,
    /// Shared with the extension only, so no website can talk to the bridge.
    pub token: String,
    pub domains: Vec<String>,
    pub cookies: bool,
    pub requests: bool,
}

impl Default for InterceptorSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 10533,
            token: uuid::Uuid::new_v4().simple().to_string() + &uuid::Uuid::new_v4().simple().to_string(),
            domains: Vec::new(),
            cookies: true,
            requests: false,
        }
    }
}

/// A cookie that was set, or with `gone` one that was deleted.
#[derive(Clone, Debug, Deserialize)]
pub struct BrowserCookie {
    #[serde(flatten)]
    pub cookie: Cookie,
    #[serde(default)]
    pub gone: bool,
}

#[derive(Default)]
struct Shared {
    settings: InterceptorSettings,
    cookies: Vec<BrowserCookie>,
    last_seen: Option<Instant>,
}

struct Bridge {
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
}

static BRIDGE: Mutex<Option<Bridge>> = Mutex::new(None);

fn dir(root: &Path) -> PathBuf {
    root.join("interceptor")
}

pub fn load_settings(root: &Path) -> InterceptorSettings {
    std::fs::read_to_string(dir(root).join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Saves the settings, writes the extension folder and starts or stops the bridge.
pub fn apply(root: &Path, settings: &InterceptorSettings) -> Result<(), String> {
    let folder = extension_dir(root);
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    std::fs::write(dir(root).join("settings.json"), text).map_err(|e| e.to_string())?;
    for (name, content) in FILES {
        std::fs::write(folder.join(name), content).map_err(|e| e.to_string())?;
    }
    let config = format!("export const PORT = {};\nexport const TOKEN = {};\n", settings.port, json!(settings.token));
    std::fs::write(folder.join("config.js"), config).map_err(|e| e.to_string())?;

    let mut bridge = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(b) = bridge.as_ref() {
        let mut shared = b.shared.lock().unwrap_or_else(|e| e.into_inner());
        if settings.enabled && shared.settings.port == settings.port {
            shared.settings = settings.clone();
            return Ok(());
        }
    }
    if let Some(old) = bridge.take() {
        old.stop.store(true, Ordering::SeqCst);
    }
    if settings.enabled {
        *bridge = Some(start(settings.clone())?);
    }
    Ok(())
}

pub fn extension_dir(root: &Path) -> PathBuf {
    dir(root).join("extension")
}

fn with<T>(f: impl FnOnce(&mut Shared) -> T) -> Option<T> {
    let bridge = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
    bridge.as_ref().map(|b| f(&mut b.shared.lock().unwrap_or_else(|e| e.into_inner())))
}

/// Whether the extension reported lately.
pub fn connected() -> bool {
    with(|s| s.last_seen.is_some_and(|t| t.elapsed() < ALIVE)).unwrap_or(false)
}

/// Cookies that arrived since the last call.
pub fn take_cookies() -> Vec<BrowserCookie> {
    with(|s| std::mem::take(&mut s.cookies)).unwrap_or_default()
}

fn start(settings: InterceptorSettings) -> Result<Bridge, String> {
    let listener =
        TcpListener::bind(("127.0.0.1", settings.port)).map_err(|e| format!("Port {} is not available: {e}", settings.port))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let shared = Arc::new(Mutex::new(Shared { settings, ..Default::default() }));
    let (done, state) = (stop.clone(), shared.clone());
    std::thread::spawn(move || {
        while !done.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let state = state.clone();
                    std::thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        let _ = handle(stream, &state);
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => break,
            }
        }
    });
    Ok(Bridge { stop, shared })
}

fn handle(mut stream: TcpStream, state: &Mutex<Shared>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let req = read_request(&mut stream)?;
    let (status, body) = answer(&req, &mut state.lock().unwrap_or_else(|e| e.into_inner()));
    let text = body.to_string();
    write!(
        stream,
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        if status == 200 { "OK" } else { "Error" },
        text.len()
    )?;
    stream.flush()
}

pub fn domain_matches(domains: &[String], host: &str) -> bool {
    let host = host.trim_start_matches('.').to_lowercase();
    domains.iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

fn answer(req: &MockRequest, s: &mut Shared) -> (u16, Value) {
    let token = req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-putman-token")).map(|(_, v)| v.as_str()).unwrap_or_default();
    // Compared as hashes, so the time taken says nothing about the token.
    if Sha256::digest(token) != Sha256::digest(&s.settings.token) {
        return (403, json!({"error": "wrong token"}));
    }
    s.last_seen = Some(Instant::now());
    match req.path.as_str() {
        "/config" => (200, json!({"domains": s.settings.domains, "cookies": s.settings.cookies, "requests": s.settings.requests})),
        "/cookies" => match serde_json::from_str::<Vec<BrowserCookie>>(&req.body) {
            Ok(new) if s.settings.cookies => {
                s.cookies.extend(new.into_iter().filter(|c| domain_matches(&s.settings.domains, &c.cookie.domain)));
                (200, json!({}))
            }
            Ok(_) => (200, json!({})),
            Err(e) => (400, json!({"error": e.to_string()})),
        },
        "/requests" => match serde_json::from_str::<Vec<CapturedRequest>>(&req.body) {
            Ok(new) => {
                for r in new.into_iter().filter(|r| s.settings.requests && domain_matches(&s.settings.domains, r.host())) {
                    capture_push(CapturedRequest { source: TrafficSource::Interceptor, ..r });
                }
                (200, json!({}))
            }
            Err(e) => (400, json!({"error": e.to_string()})),
        },
        _ => (404, json!({"error": "unknown path"})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(path: &str, token: &str, body: &str, s: &mut Shared) -> u16 {
        let req = MockRequest {
            method: "POST".into(),
            path: path.into(),
            query: String::new(),
            headers: vec![("X-PutMan-Token".into(), token.into())],
            body: body.into(),
        };
        answer(&req, s).0
    }

    #[test]
    fn only_chosen_domains_and_the_right_token_get_in() {
        let mut s = Shared {
            settings: InterceptorSettings { token: "t".into(), domains: vec!["example.com".into()], ..Default::default() },
            ..Default::default()
        };
        let body = r#"[{"domain":".example.com","name":"a","value":"1","path":"/"},{"domain":"other.com","name":"b","value":"1"},
            {"domain":"notexample.com","name":"c","value":"1"},{"domain":"api.example.com","name":"d","value":"","gone":true}]"#;
        assert_eq!(ask("/cookies", "wrong", body, &mut s), 403);
        assert!(s.cookies.is_empty() && s.last_seen.is_none());
        assert_eq!(ask("/cookies", "t", body, &mut s), 200);
        let names: Vec<_> = s.cookies.iter().map(|c| (c.cookie.name.as_str(), c.gone)).collect();
        assert_eq!(names, [("a", false), ("d", true)]);
    }
}
