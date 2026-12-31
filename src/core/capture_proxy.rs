//! Captured traffic, and the local HTTP proxy that is one of its sources.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{BodyMode, HttpMethod, KeyValue, RequestDraft};

/// Requests kept in memory.
const KEEP: usize = 1_000;
/// Bytes of a body kept for display.
const BODY: usize = 256 * 1024;
const MAX_REQUEST: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrafficSource {
    #[default]
    Proxy,
    Browser,
    Interceptor,
}

impl TrafficSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Proxy => "Proxy",
            Self::Browser => "Browser",
            Self::Interceptor => "Interceptor",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CapturedRequest {
    pub id: Uuid,
    pub source: TrafficSource,
    pub at: DateTime<Utc>,
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub elapsed_ms: Option<u64>,
    pub request_headers: Vec<(String, String)>,
    pub request_body: String,
    pub response_headers: Vec<(String, String)>,
    pub response_body: String,
    pub error: Option<String>,
}

impl Default for CapturedRequest {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            source: TrafficSource::Proxy,
            at: Utc::now(),
            method: "GET".into(),
            url: String::new(),
            status: None,
            elapsed_ms: None,
            request_headers: Vec::new(),
            request_body: String::new(),
            response_headers: Vec::new(),
            response_body: String::new(),
            error: None,
        }
    }
}

impl CapturedRequest {
    pub fn host(&self) -> &str {
        let rest = self.url.split_once("://").map_or(self.url.as_str(), |(_, r)| r);
        rest.split(['/', '?', '#']).next().unwrap_or_default().split(':').next().unwrap_or_default()
    }

    /// Images, styles, fonts and the like.
    pub fn is_asset(&self) -> bool {
        let path = self.url.split(['?', '#']).next().unwrap_or_default().to_lowercase();
        let ends = [".png", ".jpg", ".jpeg", ".gif", ".svg", ".webp", ".ico", ".css", ".js", ".mjs", ".map", ".woff", ".woff2", ".ttf", ".mp4"];
        ends.iter().any(|e| path.ends_with(e))
    }

    /// The same request, ready to send. Headers that belong to the connection are left out.
    pub fn to_draft(&self) -> RequestDraft {
        let skip = ["host", "content-length", "connection", "proxy-connection", "transfer-encoding", "accept-encoding"];
        let path = self.url.split(['?', '#']).next().unwrap_or_default();
        let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or(path);
        let mut d = RequestDraft {
            name: format!("{} {last}", self.method),
            method: HttpMethod::from_name(&self.method),
            url: self.url.clone(),
            ..Default::default()
        };
        if !self.request_headers.is_empty() {
            d.headers = self
                .request_headers
                .iter()
                .filter(|(k, _)| !skip.contains(&k.to_lowercase().as_str()) && !k.starts_with(':'))
                .map(|(k, v)| KeyValue::new(k.clone(), v.clone()))
                .collect();
        }
        if !self.request_body.is_empty() {
            d.body_mode = BodyMode::Raw;
            d.body = self.request_body.clone();
        }
        let params = crate::core::extract_url_query_params(&d.url).1;
        if !params.is_empty() {
            d.params = params;
        }
        d
    }
}

static CAPTURED: Mutex<Vec<CapturedRequest>> = Mutex::new(Vec::new());
/// Counts changes, so the page only copies the list when there is something new.
static VERSION: AtomicU64 = AtomicU64::new(0);
static PAUSED: AtomicBool = AtomicBool::new(false);

pub fn capture_push(mut entry: CapturedRequest) {
    if PAUSED.load(Ordering::SeqCst) {
        return;
    }
    for body in [&mut entry.request_body, &mut entry.response_body] {
        if body.len() > BODY {
            let end = (0..=BODY).rev().find(|i| body.is_char_boundary(*i)).unwrap_or(0);
            body.truncate(end);
            body.push('…');
        }
    }
    let mut all = CAPTURED.lock().unwrap_or_else(|e| e.into_inner());
    all.push(entry);
    let extra = all.len().saturating_sub(KEEP);
    all.drain(..extra);
    VERSION.fetch_add(1, Ordering::SeqCst);
}

pub fn captured() -> Vec<CapturedRequest> {
    CAPTURED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn capture_version() -> u64 {
    VERSION.load(Ordering::SeqCst)
}

pub fn capture_clear() {
    CAPTURED.lock().unwrap_or_else(|e| e.into_inner()).clear();
    VERSION.fetch_add(1, Ordering::SeqCst);
}

pub fn set_capture_paused(paused: bool) {
    PAUSED.store(paused, Ordering::SeqCst);
}

pub struct CaptureProxyHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    pub port: u16,
}

impl CaptureProxyHandle {
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Limits of the proxy, shown on its page.
pub fn interceptor_limits_blurb() -> &'static str {
    "Set this address as the HTTP proxy of a browser or a device. Plain HTTP is recorded in full. \
     HTTPS passes through encrypted, so only the host is known; use the browser or the Interceptor for those."
}

/// Bind `127.0.0.1:port` (0 = any free port).
pub fn start_capture_proxy(port: u16) -> Result<CaptureProxyHandle, String> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let stop = Arc::new(AtomicBool::new(false));
    let done = stop.clone();
    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        // This proxy must not send its own traffic through itself.
        .no_proxy()
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;
    let join = thread::Builder::new()
        .name("capture-proxy".into())
        .spawn(move || {
            while !done.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let client = client.clone();
                        thread::spawn(move || {
                            let _ = stream.set_nonblocking(false);
                            let _ = handle_client(stream, &client);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(25)),
                    Err(_) => break,
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(CaptureProxyHandle { stop, join: Some(join), port })
}

/// Reads one request: its head and exactly the body it announces.
fn read_raw(client: &mut TcpStream) -> Result<(Vec<u8>, usize), String> {
    client.set_read_timeout(Some(Duration::from_secs(30))).map_err(|e| e.to_string())?;
    let (mut data, mut buf) = (Vec::new(), [0u8; 16 * 1024]);
    loop {
        let head = data.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
        if let Some(head) = head {
            let text = String::from_utf8_lossy(&data[..head]).to_lowercase();
            let find = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)).map(str::trim).unwrap_or_default().to_string();
            let done = if find("transfer-encoding:").contains("chunked") {
                data.ends_with(b"0\r\n\r\n")
            } else {
                data.len() >= head + find("content-length:").parse::<usize>().unwrap_or(0)
            };
            if done {
                return Ok((data, head));
            }
        }
        match client.read(&mut buf).map_err(|e| e.to_string())? {
            0 => return Err("the client closed the connection".into()),
            n => data.extend_from_slice(&buf[..n]),
        }
        if data.len() > MAX_REQUEST {
            return Err("the request is too large".into());
        }
    }
}

fn unchunk(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(line) = data.windows(2).position(|w| w == b"\r\n") {
        let size = String::from_utf8_lossy(&data[..line]);
        let size = usize::from_str_radix(size.split(';').next().unwrap_or_default().trim(), 16).unwrap_or(0);
        let start = line + 2;
        if size == 0 || data.len() < start + size + 2 {
            break;
        }
        out.extend_from_slice(&data[start..start + size]);
        data = &data[start + size + 2..];
    }
    out
}

fn handle_client(mut client: TcpStream, http: &reqwest::blocking::Client) -> Result<(), String> {
    let (raw, head) = read_raw(&mut client)?;
    let text = String::from_utf8_lossy(&raw[..head]).into_owned();
    let mut lines = text.lines();
    let mut first = lines.next().unwrap_or_default().split_whitespace();
    let (Some(method), Some(target)) = (first.next(), first.next()) else { return Ok(()) };
    let headers: Vec<(String, String)> =
        lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
    let header = |name: &str| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str());
    let started = Instant::now();
    let mut entry = CapturedRequest { method: method.to_uppercase(), ..Default::default() };

    if method.eq_ignore_ascii_case("CONNECT") {
        entry.url = format!("https://{target}");
        let upstream = connect(target);
        entry.elapsed_ms = Some(started.elapsed().as_millis() as u64);
        entry.error = Some(upstream.as_ref().err().map_or_else(|| "Encrypted, passed through unread".into(), String::clone));
        entry.status = Some(if upstream.is_ok() { 200 } else { 502 });
        capture_push(entry);
        return match upstream {
            Ok(up) => tunnel(client, up),
            Err(_) => client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n").map_err(|e| e.to_string()),
        };
    }

    entry.url = if target.contains("://") { target.to_string() } else { format!("http://{}{target}", header("host").unwrap_or("localhost")) };
    let body = &raw[head..];
    let body = if header("transfer-encoding").is_some_and(|v| v.to_lowercase().contains("chunked")) { unchunk(body) } else { body.to_vec() };
    entry.request_body = String::from_utf8_lossy(&body).into_owned();
    entry.request_headers.clone_from(&headers);
    match forward(http, method, &entry.url, &headers, body) {
        Ok((status, answer_headers, bytes)) => {
            let mut head = format!("HTTP/1.1 {status} {}\r\n", reqwest::StatusCode::from_u16(status).ok().and_then(|s| s.canonical_reason()).unwrap_or_default());
            for (k, v) in &answer_headers {
                head.push_str(&format!("{k}: {v}\r\n"));
            }
            head.push_str(&format!("Connection: close\r\nContent-Length: {}\r\n\r\n", bytes.len()));
            let _ = client.write_all(head.as_bytes()).and_then(|()| client.write_all(&bytes));
            entry.status = Some(status);
            entry.response_headers = answer_headers;
            entry.response_body = String::from_utf8(bytes).unwrap_or_else(|e| format!("({} bytes of binary data)", e.as_bytes().len()));
        }
        Err(e) => {
            let text = format!("PutMan could not reach the server: {e}");
            let _ = client.write_all(
                format!("HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/plain\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{text}", text.len()).as_bytes(),
            );
            entry.status = Some(502);
            entry.error = Some(e);
        }
    }
    entry.elapsed_ms = Some(started.elapsed().as_millis() as u64);
    capture_push(entry);
    let _ = client.shutdown(Shutdown::Both);
    Ok(())
}

type Answer = (u16, Vec<(String, String)>, Vec<u8>);

fn forward(http: &reqwest::blocking::Client, method: &str, url: &str, headers: &[(String, String)], body: Vec<u8>) -> Result<Answer, String> {
    let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
    let mut req = http.request(method, url);
    // The client fills these in for the new connection.
    let own = ["host", "connection", "proxy-connection", "proxy-authorization", "content-length", "transfer-encoding", "accept-encoding"];
    for (k, v) in headers.iter().filter(|(k, _)| !own.contains(&k.to_lowercase().as_str())) {
        req = req.header(k, v);
    }
    if !body.is_empty() {
        req = req.body(body);
    }
    let answer = req.send().map_err(|e| e.to_string())?;
    let status = answer.status().as_u16();
    let gone = ["content-length", "transfer-encoding", "content-encoding", "connection"];
    let headers = answer
        .headers()
        .iter()
        .filter(|(k, _)| !gone.contains(&k.as_str()))
        .filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.to_string())))
        .collect();
    Ok((status, headers, answer.bytes().map_err(|e| e.to_string())?.to_vec()))
}

fn connect(target: &str) -> Result<TcpStream, String> {
    let mut problem = "unknown host".to_string();
    for addr in target.to_socket_addrs().map_err(|e| e.to_string())? {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(10)) {
            Ok(s) => return Ok(s),
            Err(e) => problem = e.to_string(),
        }
    }
    Err(problem)
}

/// Copies both ways until both sides are done.
fn tunnel(mut client: TcpStream, mut upstream: TcpStream) -> Result<(), String> {
    client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").map_err(|e| e.to_string())?;
    let _ = client.set_read_timeout(None);
    let (mut c, mut u) = (client.try_clone().map_err(|e| e.to_string())?, upstream.try_clone().map_err(|e| e.to_string())?);
    let up = thread::spawn(move || {
        let _ = std::io::copy(&mut c, &mut u);
        let _ = u.shutdown(Shutdown::Write);
    });
    let _ = std::io::copy(&mut upstream, &mut client);
    let _ = client.shutdown(Shutdown::Both);
    let _ = up.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_passes_through_with_headers_and_body() {
        use crate::core::items::{Mock, MockAnswer};
        let path = format!("/{}", Uuid::new_v4());
        let mock = Mock {
            routes: vec![MockAnswer {
                method: "POST".into(),
                path: path.clone(),
                status: 201,
                when: vec![("header:x-a".into(), "1".into())],
                body: "made".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let server = crate::core::start_mock(crate::core::mock_server::routes_of_mock(&mock, None, &[]), 0).unwrap();
        let proxy = start_capture_proxy(0).unwrap();
        let client = reqwest::blocking::Client::builder()
            .proxy(reqwest::Proxy::http(format!("http://127.0.0.1:{}", proxy.port)).unwrap())
            .build()
            .unwrap();
        let answer = client.post(format!("http://127.0.0.1:{}{path}?q=1", server.port)).header("x-a", "1").body("hi").send().unwrap();
        assert_eq!((answer.status().as_u16(), answer.text().unwrap().as_str()), (201, "made"));
        let seen = captured().into_iter().find(|c| c.url.contains(&path)).unwrap();
        assert_eq!((seen.status, seen.request_body.as_str(), seen.response_body.as_str()), (Some(201), "hi", "made"));
        let draft = seen.to_draft();
        assert_eq!((draft.method, draft.body.as_str()), (HttpMethod::Post, "hi"));
        assert!(draft.params.iter().any(|p| p.key == "q"));
        proxy.stop();
        server.stop();
    }

    #[test]
    fn chunks_are_joined() {
        assert_eq!(unchunk(b"3\r\nabc\r\n2;x=1\r\nde\r\n0\r\n\r\n"), b"abcde");
    }
}
