//! Local mock HTTP server matching method + path to saved examples.
//! Matching inspired by mock-server-runtime literals (reports/11).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use uuid::Uuid;

use super::collection::Collection;
use super::request::{HttpMethod, SavedExample};

#[derive(Debug, Clone, Default)]
pub struct MockRoute {
    pub method: HttpMethod,
    pub path: String,
    pub example: SavedExample,
    /// Optional: require request header `name: value` substring match.
    pub match_header: Option<(String, String)>,
    /// All must hold: `("header:X-Plan", "pro")`, `("query:page", "2")` or `("body", "text")`.
    /// An empty value only asks for the header or parameter to be there.
    pub when: Vec<(String, String)>,
    pub delay_ms: u64,
    /// Share of requests answered with 503, in percent.
    pub fail_percent: u8,
}

/// One request a mock answered.
#[derive(Debug, Clone, PartialEq)]
pub struct MockCall {
    pub at: chrono::DateTime<chrono::Utc>,
    pub method: String,
    pub path: String,
    pub status: u16,
    /// Name of the answer used; empty when nothing matched.
    pub answer: String,
    pub ms: u64,
    pub request_body: String,
}

/// Calls kept per mock.
const LOG_MAX: usize = 500;

/// What a mock item answers: its active scenario first, then its own answers, then the examples
/// of its collection.
pub fn routes_of_mock(mock: &super::items::Mock, scenario: Option<Uuid>, collections: &[Collection]) -> Vec<MockRoute> {
    let own = |a: &super::items::MockAnswer, from: &str| MockRoute {
        method: HttpMethod::from_name(&a.method),
        path: path_only(&a.path),
        example: SavedExample {
            id: a.id,
            name: format!("{from}: {} {}", a.method, a.path),
            status: a.status,
            status_text: String::new(),
            headers: a.headers.clone(),
            body: a.body.clone(),
            request: None,
            description: String::new(),
        },
        match_header: None,
        when: a.when.clone(),
        delay_ms: a.delay_ms,
        fail_percent: a.fail_percent,
    };
    let mut out: Vec<MockRoute> = Vec::new();
    if let Some(s) = mock.scenarios.iter().find(|s| Some(s.id) == scenario) {
        out.extend(s.answers.iter().map(|a| own(a, &s.name)));
    }
    out.extend(mock.routes.iter().map(|a| own(a, "Default")));
    if let Some(col) = collections.iter().find(|c| Some(c.id) == mock.collection_id) {
        walk_items(&col.items, &mut out);
    }
    out
}

/// Optional fault-injection settings for the local mock server.
#[derive(Debug, Clone, Default)]
pub struct MockFaultConfig {
    /// Artificial latency in milliseconds added to every response.
    pub delay_ms: u64,
    /// Probability (0.0..=1.0) of injecting an error response instead of the matched example.
    pub error_rate: f64,
    /// HTTP status code returned on injected faults (defaults to 503).
    pub error_status: u16,
    /// Optional body returned on injected faults.
    pub error_body: Option<String>,
}

/// Build routes from all requests that have examples.
/// When `mock_match_name` / examples named, each example becomes a scenario route.
pub fn routes_from_collections(collections: &[Collection]) -> Vec<MockRoute> {
    let mut out = Vec::new();
    for col in collections {
        walk_items(&col.items, &mut out);
    }
    out
}

fn walk_items(items: &[super::collection::CollectionItem], out: &mut Vec<MockRoute>) {
    use super::collection::CollectionItem;
    for item in items {
        match item {
            CollectionItem::Request(r) => {
                let header_match = if !r.mock_match_header.is_empty() {
                    let (name, val) = r
                        .mock_match_header
                        .split_once(':')
                        .map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))
                        .unwrap_or((r.mock_match_header.clone(), String::new()));
                    Some((name, val))
                } else {
                    None
                };
                let name_filter = if r.mock_match_name.is_empty() {
                    None
                } else {
                    Some(r.mock_match_name.clone())
                };
                for ex in &r.examples {
                    if let Some(ref nf) = name_filter {
                        if !ex.name.to_ascii_lowercase().contains(&nf.to_ascii_lowercase()) {
                            continue;
                        }
                    }
                    out.push(MockRoute {
                        method: r.method,
                        path: path_only(&r.url),
                        example: ex.clone(),
                        match_header: header_match.clone(),
                        ..Default::default()
                    });
                }
            }
            CollectionItem::Folder(f) => walk_items(&f.items, out),
        }
    }
}

pub fn path_only(url: &str) -> String {
    // Strip scheme/host (or leading {{var}} base URL) and query; keep path.
    let (has_scheme, rest) = match url.split_once("://") {
        Some((_, r)) => (true, r),
        None => (false, url),
    };
    let path = if rest.contains('/') {
        rest.split_once('/')
            .map(|(_, p)| format!("/{p}"))
            .unwrap_or_else(|| "/".into())
    } else if has_scheme {
        "/".into()
    } else if url.starts_with('/') {
        url.to_string()
    } else {
        format!("/{url}")
    };
    path.split('?').next().unwrap_or(&path).to_string()
}

pub struct MockHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    pub port: u16,
    routes: Arc<Mutex<Vec<MockRoute>>>,
    log: Arc<Mutex<Vec<MockCall>>>,
}

impl MockHandle {
    /// Answers with other routes from the next request on.
    pub fn set_routes(&self, routes: Vec<MockRoute>) {
        *self.routes.lock().unwrap_or_else(|e| e.into_inner()) = routes;
    }

    /// Requests answered so far, oldest first.
    pub fn log(&self) -> Vec<MockCall> {
        self.log.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn clear_log(&self) {
        self.log.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake listener
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Start mock on `127.0.0.1:port` (port 0 = ephemeral). Returns bound port.
pub fn start_mock(routes: Vec<MockRoute>, port: u16) -> Result<MockHandle, String> {
    start_mock_with_options(routes, port, MockFaultConfig::default())
}

/// Start mock on `127.0.0.1:port` with optional fault injection (latency / error rate).
pub fn start_mock_with_options(
    routes: Vec<MockRoute>,
    port: u16,
    faults: MockFaultConfig,
) -> Result<MockHandle, String> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let addr: SocketAddr = listener.local_addr().map_err(|e| e.to_string())?;
    let bound = addr.port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_t = stop.clone();
    let routes = Arc::new(Mutex::new(routes));
    let counter = Arc::new(AtomicU64::new(0));
    let log = Arc::new(Mutex::new(Vec::new()));
    let (shared, calls) = (routes.clone(), log.clone());
    let faults = Arc::new(faults);

    let join = thread::spawn(move || {
        while !stop_t.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // macOS/BSD accept() inherits O_NONBLOCK from listener; ensure blocking read/write.
                    let _ = stream.set_nonblocking(false);
                    let seq = counter.fetch_add(1, Ordering::Relaxed);
                    let (routes, faults, log) = (shared.clone(), faults.clone(), calls.clone());
                    // A slow answer must not hold up the others.
                    thread::spawn(move || {
                        let _ = handle_conn(&mut stream, &routes, &faults, seq, &log);
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(_) => break,
            }
        }
    });

    Ok(MockHandle {
        stop,
        join: Some(join),
        port: bound,
        routes,
        log,
    })
}

fn should_inject_fault(error_rate: f64, seq: u64) -> bool {
    let rate = error_rate.clamp(0.0, 1.0);
    if rate <= 0.0 {
        return false;
    }
    if rate >= 1.0 {
        return true;
    }
    // SplitMix64 mixing on request sequence for deterministic, dependency-free sampling.
    let mut x = seq.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    let unit = (x as f64) / (u64::MAX as f64);
    unit < rate
}

pub struct MockRequest {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

pub fn read_request(stream: &mut TcpStream) -> std::io::Result<MockRequest> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let target = parts.next().unwrap_or("/");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (path, query) = (path.to_string(), query.to_string());
    let mut headers: Vec<(String, String)> = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let get = |name: &str| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str());
    let mut body = Vec::new();
    if let Some(n) = get("content-length").and_then(|v| v.parse::<u64>().ok()) {
        reader.take(n.min(MAX_BODY)).read_to_end(&mut body)?;
    } else if get("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        loop {
            let mut size = String::new();
            reader.read_line(&mut size)?;
            let n = u64::from_str_radix(size.trim().split(';').next().unwrap_or("0"), 16).unwrap_or(0);
            if n == 0 || body.len() as u64 + n > MAX_BODY {
                break;
            }
            reader.by_ref().take(n).read_to_end(&mut body)?;
            reader.read_line(&mut size)?;
        }
    }
    let body = String::from_utf8_lossy(&body).into_owned();
    Ok(MockRequest { method, path, query, headers, body })
}

/// Largest request body a mock reads.
const MAX_BODY: u64 = 20 * 1024 * 1024;

impl MockRoute {
    fn answers(&self, req: &MockRequest) -> bool {
        let has = |text: &str, want: &str| want.is_empty() || text.to_lowercase().contains(&want.to_lowercase());
        let header = |name: &str, want: &str| {
            req.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case(name) && has(v, want))
        };
        self.method.as_str().eq_ignore_ascii_case(&req.method)
            && paths_match(&self.path, &req.path)
            && self.match_header.as_ref().is_none_or(|(k, v)| header(k, v))
            && self.when.iter().filter(|(k, _)| !k.trim().is_empty()).all(|(key, want)| {
                match key.split_once(':').map(|(a, b)| (a.trim(), b.trim())) {
                    Some(("header", name)) => header(name, want),
                    Some(("query", name)) => req.query.split('&').any(|p| {
                        let (k, v) = p.split_once('=').unwrap_or((p, ""));
                        let plain = |s: &str| {
                            urlencoding::decode(&s.replace('+', " ")).map(|c| c.into_owned()).unwrap_or_default()
                        };
                        plain(k) == name && (want.is_empty() || plain(v) == *want)
                    }),
                    _ => has(&req.body, want),
                }
            })
    }
}

fn handle_conn(
    stream: &mut TcpStream,
    routes: &Mutex<Vec<MockRoute>>,
    faults: &MockFaultConfig,
    seq: u64,
    log: &Mutex<Vec<MockCall>>,
) -> std::io::Result<()> {
    let started = std::time::Instant::now();
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let req = read_request(stream)?;
    let found = {
        let routes = routes.lock().unwrap_or_else(|e| e.into_inner());
        // An answer with conditions is more specific than one without.
        let best = routes.iter().find(|r| !r.when.is_empty() && r.answers(&req));
        best.or_else(|| routes.iter().find(|r| r.when.is_empty() && r.answers(&req))).cloned()
    };
    let delay = faults.delay_ms + found.as_ref().map_or(0, |r| r.delay_ms);
    if delay > 0 {
        thread::sleep(std::time::Duration::from_millis(delay));
    }
    let own_rate = found.as_ref().map_or(0.0, |r| f64::from(r.fail_percent) / 100.0);
    let (status, reason, headers, body, answer) = if should_inject_fault(faults.error_rate, seq) || should_inject_fault(own_rate, seq) {
        let status = if faults.error_status == 0 { 503 } else { faults.error_status };
        let body = faults.error_body.clone().unwrap_or_else(|| "{\"error\":\"injected fault\"}".into());
        let headers = vec![("Content-Type".to_string(), "application/json".to_string())];
        (status, "Injected Fault".to_string(), headers, body, "Injected error".to_string())
    } else if let Some(r) = found {
        let reason = match r.example.status_text.as_str() {
            "" => http::StatusCode::from_u16(r.example.status).ok().and_then(|s| s.canonical_reason()).unwrap_or("OK").to_string(),
            text => text.to_string(),
        };
        (r.example.status, reason, r.example.headers, r.example.body, r.example.name)
    } else {
        (404, "Not Found".to_string(), Vec::new(), "not found".to_string(), String::new())
    };
    let mut text = format!("HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (k, v) in &headers {
        let ours = ["content-length", "transfer-encoding", "content-encoding", "connection"];
        if !k.trim().is_empty() && !ours.iter().any(|o| k.eq_ignore_ascii_case(o)) {
            text.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    text.push_str("\r\n");
    if !req.method.eq_ignore_ascii_case("HEAD") {
        text.push_str(&body);
    }
    {
        let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
        if log.len() >= LOG_MAX {
            log.remove(0);
        }
        let path = if req.query.is_empty() { req.path } else { format!("{}?{}", req.path, req.query) };
        log.push(MockCall {
            at: chrono::Utc::now(),
            method: req.method,
            path,
            status,
            answer,
            ms: started.elapsed().as_millis() as u64,
            request_body: req.body.chars().take(20_000).collect(),
        });
    }
    stream.write_all(text.as_bytes())?;
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Write);
    Ok(())
}

fn paths_match(template: &str, actual: &str) -> bool {
    // Exact or ignore trailing slash; simple `:id` segment or `{{var}}` template wildcard.
    if template == actual {
        return true;
    }
    let t: Vec<_> = template.trim_matches('/').split('/').collect();
    let a: Vec<_> = actual.trim_matches('/').split('/').collect();
    if t.len() != a.len() {
        return false;
    }
    t.iter().zip(a.iter()).all(|(tp, ap)| {
        tp.starts_with(':')
            || (tp.starts_with("{{") && tp.ends_with("}}"))
            || *tp == "*"
            || tp == ap
    })
}

/// Attach example to a request by id across collections.
pub fn save_example_to_request(
    collections: &mut [Collection],
    request_id: Uuid,
    example: SavedExample,
) -> bool {
    for col in collections.iter_mut() {
        if let Some(req) = col.find_request_mut(request_id) {
            req.examples.push(example);
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_only_strips_host() {
        assert_eq!(path_only("https://api.example.com/v1/users"), "/v1/users");
        assert_eq!(path_only("/local"), "/local");
    }

    #[test]
    fn wildcard_match() {
        assert!(paths_match("/users/:id", "/users/42"));
        assert!(!paths_match("/users/:id", "/users/42/extra"));
    }

    #[test]
    fn fault_injection_returns_error_status() {
        let route = MockRoute {
            method: HttpMethod::Get,
            path: "/ping".to_string(),
            example: SavedExample {
                id: Uuid::new_v4(),
                name: "ok".to_string(),
                status: 200,
                status_text: "OK".to_string(),
                headers: vec![],
                body: "{\"ok\":true}".to_string(),
                request: None,
                description: String::new(),
            },
            ..Default::default()
        };
        let handle = start_mock_with_options(
            vec![route],
            0,
            MockFaultConfig {
                delay_ms: 10,
                error_rate: 1.0,
                error_status: 503,
                error_body: Some("{\"fault\":true}".to_string()),
            },
        )
        .expect("start mock");

        let mut stream = TcpStream::connect(("127.0.0.1", handle.port)).expect("connect");
        stream
            .write_all(b"GET /ping HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .expect("write");
        let mut resp = String::new();
        stream.read_to_string(&mut resp).expect("read");
        handle.stop();

        assert!(resp.starts_with("HTTP/1.1 503"));
        assert!(resp.contains("{\"fault\":true}"));
    }

    fn call(port: u16, text: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(text.as_bytes()).unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn scenario_and_conditions_pick_the_answer() {
        use super::super::items::{Mock, MockAnswer, Scenario};
        let answer = |body: &str, when: &[(&str, &str)]| MockAnswer {
            method: "POST".into(),
            path: "/orders/:id".into(),
            body: body.into(),
            when: when.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            ..Default::default()
        };
        let down = Scenario { name: "Down".into(), answers: vec![MockAnswer { status: 500, ..answer("down", &[]) }], ..Default::default() };
        let mock = Mock {
            routes: vec![answer("plain", &[]), answer("vip", &[("header:X-Plan", "vip"), ("query:page", "2")]), answer("big", &[("body", "\"size\": 9")])],
            scenarios: vec![down.clone()],
            ..Default::default()
        };
        let handle = start_mock(routes_of_mock(&mock, None, &[]), 0).unwrap();
        let send = |target: &str, header: &str, body: &str| {
            call(handle.port, &format!("POST {target} HTTP/1.1\r\nHost: x\r\n{header}Content-Length: {}\r\n\r\n{body}", body.len()))
        };
        assert!(send("/orders/1", "", "").ends_with("plain"));
        assert!(send("/orders/1?page=2", "X-Plan: VIP\r\n", "").ends_with("vip"));
        assert!(send("/orders/1", "", "{\"size\": 9}").ends_with("big"));
        assert!(send("/nothing", "", "").starts_with("HTTP/1.1 404"));
        handle.set_routes(routes_of_mock(&mock, Some(down.id), &[]));
        assert!(send("/orders/1", "", "").starts_with("HTTP/1.1 500"));
        let log = handle.log();
        assert_eq!(log.iter().map(|c| c.status).collect::<Vec<_>>(), [200, 200, 200, 404, 500]);
        assert_eq!(log[4].answer, "Down: POST /orders/:id");
        handle.stop();
    }
}
