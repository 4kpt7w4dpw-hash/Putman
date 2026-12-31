//! MCP client over a local program (STDIO) or streamable HTTP, and the steps of its OAuth login.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use super::{Ask, LiveCmd, LiveState, Log, Pairs, Way};

const PROTOCOL: &str = "2025-06-18";

#[derive(Debug, Clone, Default)]
pub struct McpLink {
    /// Empty when the server is reached over HTTP.
    pub command: String,
    pub args: Vec<String>,
    pub env: Pairs,
    pub url: String,
    pub headers: Pairs,
    pub skip_verify: bool,
}

/// Messages of the server, or why it is gone.
type Inbox = UnboundedSender<Result<Value, String>>;

fn program(log: &Log, link: &McpLink, inbox: Inbox) -> Result<UnboundedSender<Value>, String> {
    let mut parts = link.args.clone();
    let mut command = link.command.trim().to_string();
    if parts.is_empty() && command.contains(' ') && !std::path::Path::new(&command).exists() {
        parts = crate::core::split_mcp_args(&command);
        command = if parts.is_empty() { command } else { parts.remove(0) };
    }
    if command.is_empty() {
        return Err("Enter the command that starts the server, such as npx".into());
    }
    let mut cmd = tokio::process::Command::from(crate::core::background_command(&command));
    cmd.args(&parts).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    cmd.env("PATH", crate::core::user_path());
    cmd.envs(link.env.iter().map(|(k, v)| (k, v)));
    let mut child = cmd.spawn().map_err(|e| format!("Could not start {command}: {e}"))?;
    let (mut stdin, stdout, stderr) = (child.stdin.take().ok_or("no input")?, child.stdout.take().ok_or("no output")?, child.stderr.take().ok_or("no output")?);
    let (tx, mut rx) = unbounded_channel::<Value>();
    let l = *log;
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            l.push(Way::Info, "stderr", line, Vec::new());
        }
    });
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        loop {
            tokio::select! {
                line = lines.next_line() => match line {
                    Ok(Some(line)) => if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                        let _ = inbox.send(Ok(v));
                    },
                    _ => {
                        let code = tokio::time::timeout(Duration::from_secs(1), child.wait()).await.ok().and_then(Result::ok);
                        let _ = inbox.send(Err(code.map_or("The program closed its output".to_string(), |c| format!("The program ended with {c}"))));
                        break;
                    }
                },
                out = rx.recv() => {
                    // The connection is closed: ends the program too.
                    let Some(v) = out else { break };
                    if stdin.write_all(format!("{v}\n").as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                        let _ = inbox.send(Err("The program does not read its input any more".into()));
                        break;
                    }
                }
            }
        }
    });
    Ok(tx)
}

fn client(skip: bool) -> Result<reqwest::Client, String> {
    reqwest::Client::builder().danger_accept_invalid_certs(skip).connect_timeout(Duration::from_secs(15)).build().map_err(|e| e.to_string())
}

/// JSON messages of an event stream.
async fn events(mut res: reqwest::Response, inbox: &Inbox) {
    let mut text = Vec::new();
    while let Ok(Some(part)) = res.chunk().await {
        text.extend_from_slice(&part);
        text.retain(|b| *b != b'\r');
        while let Some(end) = text.windows(2).position(|w| w == b"\n\n") {
            let event: Vec<u8> = text.drain(..end + 2).collect();
            let event = String::from_utf8_lossy(&event);
            let data: Vec<&str> = event.lines().filter_map(|l| l.strip_prefix("data:")).map(str::trim_start).collect();
            for v in serde_json::from_str::<Value>(&data.join("\n")).ok().into_iter().flat_map(listed) {
                let _ = inbox.send(Ok(v));
            }
        }
    }
}

/// Old servers answer several messages as one list.
fn listed(v: Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a,
        other => vec![other],
    }
}

fn http(link: &McpLink, inbox: Inbox) -> Result<UnboundedSender<Value>, String> {
    if link.url.trim().is_empty() {
        return Err("Enter the address of the MCP server".into());
    }
    let client = client(link.skip_verify)?;
    let link = link.clone();
    let session: Arc<Mutex<Option<String>>> = Arc::default();
    let (tx, mut rx) = unbounded_channel::<Value>();
    let all = inbox.clone();
    let with = move |method: reqwest::Method, session: &Option<String>| {
        let mut r = client.request(method, link.url.trim()).header("Accept", "application/json, text/event-stream").header("MCP-Protocol-Version", PROTOCOL);
        for (k, v) in &link.headers {
            if !["accept", "content-type", "content-length", "host"].contains(&k.to_ascii_lowercase().as_str()) {
                r = r.header(k, v);
            }
        }
        match session {
            Some(s) => r.header("Mcp-Session-Id", s),
            None => r,
        }
    };
    tokio::spawn(async move {
        while let Some(v) = rx.recv().await {
            let id = session.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let ready = v["method"] == "notifications/initialized";
            let request = with(reqwest::Method::POST, &id).json(&v);
            let (inbox, session) = (inbox.clone(), session.clone());
            let first = v["method"] == "initialize";
            let work = async move {
                let res = match request.send().await {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = inbox.send(Err(format!("Could not reach the server: {e}")));
                        return;
                    }
                };
                if let Some(s) = res.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
                    *session.lock().unwrap_or_else(|e| e.into_inner()) = Some(s.to_string());
                }
                let status = res.status();
                if !status.is_success() {
                    let text = res.text().await.unwrap_or_default();
                    let short: String = text.chars().take(400).collect();
                    let _ = inbox.send(if status == 401 {
                        Err("The server asks for a login (401). Open the OAuth debugger or set the token in Authorization".into())
                    } else if let (false, Ok(v)) = (first, serde_json::from_str::<Value>(&text)) {
                        Ok(v)
                    } else {
                        Err(format!("The server answered {status}. {short}"))
                    });
                    return;
                }
                let stream = res.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with("text/event-stream"));
                if stream {
                    events(res, &inbox).await;
                } else if let Ok(v) = res.json::<Value>().await {
                    for v in listed(v) {
                        let _ = inbox.send(Ok(v));
                    }
                }
            };
            if first {
                // The session number of this answer goes with all that follows.
                work.await;
            } else {
                tokio::spawn(work);
            }
            if ready {
                // Messages the server sends on its own; servers without them answer 405.
                let listen = with(reqwest::Method::GET, &id).send();
                let inbox = all.clone();
                tokio::spawn(async move {
                    if let Ok(res) = listen.await {
                        if res.status().is_success() {
                            events(res, &inbox).await;
                        }
                    }
                });
            }
        }
    });
    Ok(tx)
}

/// Lists of the server and the method that reads each.
const LISTS: [(&str, &str, &str); 4] = [
    ("tools", "tools/list", "tools"),
    ("resources", "resources/list", "resources"),
    ("templates", "resources/templates/list", "resourceTemplates"),
    ("prompts", "prompts/list", "prompts"),
];

enum Wait {
    Start,
    /// A list, by its place in `LISTS`; `true` adds to what is there.
    List(usize, bool),
    Asked(String, Instant),
}

pub(super) async fn run(log: &Log, link: McpLink, mut rx: UnboundedReceiver<LiveCmd>) -> Result<(), String> {
    let (inbox, mut from) = unbounded_channel();
    let to = if link.command.trim().is_empty() { http(&link, inbox)? } else { program(log, &link, inbox)? };
    let mut number = 0u64;
    let mut waiting: HashMap<u64, Wait> = HashMap::new();
    let mut ask = |waiting: &mut HashMap<u64, Wait>, method: &str, params: Value, wait: Wait| {
        number += 1;
        waiting.insert(number, wait);
        let _ = to.send(json!({ "jsonrpc": "2.0", "id": number, "method": method, "params": params }));
    };
    ask(
        &mut waiting,
        "initialize",
        json!({
            "protocolVersion": PROTOCOL,
            "capabilities": { "elicitation": {}, "sampling": {}, "roots": { "listChanged": false } },
            "clientInfo": { "name": "PutMan", "version": env!("CARGO_PKG_VERSION") }
        }),
        Wait::Start,
    );
    let start = tokio::time::sleep(Duration::from_secs(60));
    tokio::pin!(start);
    let mut started = false;
    let pretty = |v: &Value| serde_json::to_string_pretty(v).unwrap_or_default();
    loop {
        tokio::select! {
            _ = &mut start, if !started => return Err("The server did not answer within 60 seconds".into()),
            msg = from.recv() => {
                let msg = match msg {
                    Some(Ok(m)) => m,
                    Some(Err(e)) => return Err(e),
                    None => return Err("The connection is closed".into()),
                };
                let method = msg["method"].as_str().map(str::to_string);
                match (method, msg.get("id").filter(|i| !i.is_null())) {
                    // A question of the server.
                    (Some(method), Some(id)) => {
                        let answer = |v: Value| { let _ = to.send(json!({ "jsonrpc": "2.0", "id": id, "result": v })); };
                        match method.as_str() {
                            "ping" => answer(json!({})),
                            "roots/list" => answer(json!({ "roots": [] })),
                            "elicitation/create" | "sampling/createMessage" => {
                                log.push(Way::In, &method, pretty(&msg["params"]), Vec::new());
                                let one = Ask { id: id.clone(), method, params: msg["params"].clone() };
                                log.change(|v| v.asks.push(one));
                            }
                            other => {
                                let _ = to.send(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("{other} is not supported") } }));
                            }
                        }
                    }
                    (Some(method), None) => {
                        log.push(Way::Info, &method, pretty(&msg["params"]), Vec::new());
                        for (i, l) in LISTS.iter().enumerate() {
                            if method == format!("notifications/{}/list_changed", l.0) {
                                ask(&mut waiting, l.1, json!({}), Wait::List(i, false));
                            }
                        }
                    }
                    (None, Some(id)) => {
                        let Some(wait) = id.as_u64().and_then(|i| waiting.remove(&i)) else { continue };
                        let error = msg.get("error").map(|e| format!("{} (code {})", e["message"].as_str().unwrap_or("The server reported an error"), e["code"]));
                        match wait {
                            Wait::Start => {
                                if let Some(e) = error {
                                    return Err(e);
                                }
                                started = true;
                                let r = msg["result"].clone();
                                let _ = to.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
                                let name = r["serverInfo"]["title"].as_str().or(r["serverInfo"]["name"].as_str()).unwrap_or("the server");
                                log.push(Way::Info, "initialize", format!("Connected to {name} {}", r["serverInfo"]["version"].as_str().unwrap_or_default()), vec![("protocol".into(), r["protocolVersion"].as_str().unwrap_or_default().into())]);
                                for (i, l) in LISTS.iter().enumerate() {
                                    let part = if l.0 == "templates" { "resources" } else { l.0 };
                                    if r["capabilities"].get(part).is_some() {
                                        ask(&mut waiting, l.1, json!({}), Wait::List(i, false));
                                    }
                                }
                                log.change(|v| v.catalog = json!({ "server": r }));
                                log.state(LiveState::Open);
                            }
                            Wait::List(i, more) => {
                                let (name, method, field) = LISTS[i];
                                if let Some(e) = error {
                                    // Many servers have no templates and say so with an error.
                                    if name != "templates" {
                                        log.push(Way::Fault, method, e, Vec::new());
                                    }
                                    continue;
                                }
                                let mut found = msg["result"][field].as_array().cloned().unwrap_or_default();
                                log.change(|v| {
                                    if more {
                                        let mut all = v.catalog[name].as_array().cloned().unwrap_or_default();
                                        all.append(&mut found);
                                        found = all;
                                    }
                                    v.catalog[name] = Value::Array(found);
                                });
                                if let Some(next) = msg["result"]["nextCursor"].as_str() {
                                    ask(&mut waiting, method, json!({ "cursor": next }), Wait::List(i, true));
                                }
                            }
                            Wait::Asked(method, at) => {
                                let more = vec![("time".to_string(), format!("{} ms", at.elapsed().as_millis()))];
                                match error {
                                    Some(e) => log.push(Way::Fault, &method, format!("{e}\n{}", pretty(&msg["error"]["data"])), more),
                                    None if msg["result"]["isError"] == true => log.push(Way::Fault, &method, pretty(&msg["result"]), more),
                                    None => log.push(Way::In, &method, pretty(&msg["result"]), more),
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            cmd = rx.recv() => match cmd {
                Some(LiveCmd::Call { method, params }) => {
                    log.push(Way::Out, &method, pretty(&params), Vec::new());
                    ask(&mut waiting, &method, params, Wait::Asked(method.clone(), Instant::now()));
                }
                Some(LiveCmd::Answer { id, result }) => {
                    log.change(|v| v.asks.retain(|a| a.id != id));
                    let _ = to.send(match result {
                        Ok(v) => {
                            log.push(Way::Out, "answer", pretty(&v), Vec::new());
                            json!({ "jsonrpc": "2.0", "id": id, "result": v })
                        }
                        Err(e) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -1, "message": e } }),
                    });
                }
                Some(LiveCmd::Close) | None => {
                    log.info("Disconnected");
                    return Ok(());
                }
                _ => {}
            },
        }
    }
}

// ---------------------------------------------------------------------- OAuth

/// What the login of a server needs, and how it was found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Discovery {
    /// Title, worked, details.
    pub steps: Vec<(String, bool, String)>,
    pub auth_url: String,
    pub token_url: String,
    pub registration_url: String,
    pub scope: String,
}

/// Follows the login steps of the MCP specification up to the point where the person signs in.
pub async fn discover(url: String, skip_verify: bool) -> Result<Discovery, String> {
    let client = client(skip_verify)?;
    let base = reqwest::Url::parse(url.trim()).map_err(|_| "Enter the address of the MCP server first")?;
    let origin = base.origin().ascii_serialization();
    let path = base.path().trim_end_matches('/').to_string();
    let mut d = Discovery::default();
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": { "name": "PutMan", "version": "1" } } });
    let res = client.post(base).header("Accept", "application/json, text/event-stream").json(&body).send().await.map_err(|e| format!("Could not reach the server: {e}"))?;
    let challenge = res.headers().get("www-authenticate").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let asks = res.status() == 401;
    d.steps.push(("Call without a token".into(), asks, if asks { format!("401. {challenge}") } else { format!("{}. The server does not ask for a login here", res.status()) }));
    let named = challenge.split("resource_metadata=").nth(1).map(|r| r.trim_start_matches('"').split(['"', ',', ' ']).next().unwrap_or_default().to_string());
    let fetch = |urls: Vec<String>| {
        let client = client.clone();
        async move {
            let mut last = String::new();
            for u in urls {
                match client.get(&u).header("Accept", "application/json").send().await {
                    Ok(r) if r.status().is_success() => match r.json::<Value>().await {
                        Ok(v) => return Ok((u, v)),
                        Err(e) => last = format!("{u}: {e}"),
                    },
                    Ok(r) => last = format!("{u}: {}", r.status()),
                    Err(e) => last = format!("{u}: {e}"),
                }
            }
            Err(last)
        }
    };
    let well = |origin: &str, name: &str, path: &str| {
        let mut all = Vec::new();
        if !path.is_empty() && path != "/" {
            all.push(format!("{origin}/.well-known/{name}{path}"));
        }
        all.push(format!("{origin}/.well-known/{name}"));
        all
    };
    let mut places = named.filter(|n| !n.is_empty()).into_iter().collect::<Vec<_>>();
    places.extend(well(&origin, "oauth-protected-resource", &path));
    let mut issuer = origin.clone();
    match fetch(places).await {
        Ok((u, v)) => {
            if let Some(i) = v["authorization_servers"][0].as_str() {
                issuer = i.trim_end_matches('/').to_string();
            }
            d.scope = v["scopes_supported"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(" ");
            d.steps.push(("Protected resource metadata".into(), true, format!("{u}\n{}", serde_json::to_string_pretty(&v).unwrap_or_default())));
        }
        Err(e) => d.steps.push(("Protected resource metadata".into(), false, format!("{e}. The server itself is used as login server"))),
    }
    let at = reqwest::Url::parse(&issuer).map_err(|_| format!("“{issuer}” is not an address"))?;
    let (host, path) = (at.origin().ascii_serialization(), at.path().trim_end_matches('/').to_string());
    let mut places = well(&host, "oauth-authorization-server", &path);
    places.extend(well(&host, "openid-configuration", &path));
    if !path.is_empty() {
        places.push(format!("{issuer}/.well-known/openid-configuration"));
    }
    match fetch(places).await {
        Ok((u, v)) => {
            let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            d.auth_url = text("authorization_endpoint");
            d.token_url = text("token_endpoint");
            d.registration_url = text("registration_endpoint");
            let pkce = v["code_challenge_methods_supported"].as_array().is_some_and(|m| m.iter().any(|x| x == "S256"));
            d.steps.push(("Login server metadata".into(), !d.auth_url.is_empty(), format!("{u}\n{}", serde_json::to_string_pretty(&v).unwrap_or_default())));
            d.steps.push(("PKCE with S256".into(), pkce, if pkce { "Supported" } else { "The server does not list it. MCP clients must use it" }.into()));
        }
        Err(e) => {
            // The default places of the older specification.
            d.auth_url = format!("{host}/authorize");
            d.token_url = format!("{host}/token");
            d.registration_url = format!("{host}/register");
            d.steps.push(("Login server metadata".into(), false, format!("{e}. The default places /authorize, /token and /register are used")));
        }
    }
    Ok(d)
}

/// Registers PutMan with a login server. Gives the client id and secret.
pub async fn register(url: String, redirect: String, scope: String, skip_verify: bool) -> Result<(String, String), String> {
    let mut body = json!({
        "client_name": "PutMan",
        "redirect_uris": [redirect],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none"
    });
    if !scope.is_empty() {
        body["scope"] = scope.into();
    }
    let res = client(skip_verify)?.post(&url).json(&body).send().await.map_err(|e| e.to_string())?;
    let status = res.status();
    let v: Value = res.json().await.unwrap_or(Value::Null);
    match v["client_id"].as_str() {
        Some(id) if status.is_success() => Ok((id.to_string(), v["client_secret"].as_str().unwrap_or_default().to_string())),
        _ => Err(format!("{status}: {}", v["error_description"].as_str().or(v["error"].as_str()).unwrap_or("the server gave no client id"))),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::tests::until;
    use super::super::{close, open, send, LiveTarget};
    use super::*;
    use uuid::Uuid;

    /// A server as a shell script: answers by number and asks one question.
    const SERVER: &str = r#"while read -r l; do case "$l" in
      *'"initialize"'*) echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"x","capabilities":{"tools":{}},"serverInfo":{"name":"demo","version":"'$KIND'"}}}';;
      *'"tools/list"'*) echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"add"}]}}';;
      *'"tools/call"'*) echo '{"jsonrpc":"2.0","id":"q","method":"elicitation/create","params":{"message":"Sure?"}}';;
      *'"action"'*) echo '{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"done"}]}}';;
    esac; done"#;

    #[test]
    fn a_program_is_a_server() {
        let id = Uuid::new_v4();
        let link = McpLink { command: "sh".into(), args: vec!["-c".into(), SERVER.into()], env: vec![("KIND".into(), "7".into())], ..Default::default() };
        open(id, LiveTarget::Mcp(link));
        let v = until(id, |v| v.catalog["tools"].is_array());
        assert_eq!(v.catalog["tools"][0]["name"], "add");
        assert!(v.frames.iter().any(|f| f.text == "Connected to demo 7"));
        send(id, LiveCmd::Call { method: "tools/call".into(), params: json!({ "name": "add" }) }).unwrap();
        let v = until(id, |v| !v.asks.is_empty());
        send(id, LiveCmd::Answer { id: v.asks[0].id.clone(), result: Ok(json!({ "action": "accept" })) }).unwrap();
        let v = until(id, |v| v.frames.iter().any(|f| f.way == Way::In && f.label == "tools/call"));
        assert!(v.asks.is_empty() && v.frames.last().unwrap().text.contains("done"));
        close(id);
    }
}
