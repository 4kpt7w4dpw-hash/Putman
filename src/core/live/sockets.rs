//! WebSocket, and what runs over it: Socket.IO and GraphQL subscriptions.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async_tls_with_config, Connector, MaybeTlsStream, WebSocketStream};

use super::{LiveCmd, LiveState, Log, Pairs, Socket, Way};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn connect(s: &Socket, protocols: &str) -> Result<(Ws, Pairs), String> {
    let mut req = s.url.trim().into_client_request().map_err(|e| format!("“{}” is not a WebSocket address: {e}", s.url))?;
    for (k, v) in &s.headers {
        // The handshake sets its own.
        let own = ["host", "connection", "upgrade", "sec-websocket-key", "sec-websocket-version", "sec-websocket-extensions"];
        if own.iter().any(|o| k.eq_ignore_ascii_case(o)) {
            continue;
        }
        if let (Ok(k), Ok(v)) = (HeaderName::from_bytes(k.trim().as_bytes()), HeaderValue::from_str(v.trim())) {
            req.headers_mut().append(k, v);
        }
    }
    if !protocols.trim().is_empty() {
        let v = HeaderValue::from_str(protocols.trim()).map_err(|_| "The subprotocols contain characters that cannot be sent")?;
        req.headers_mut().insert("sec-websocket-protocol", v);
    }
    let limit = (s.settings.max_message_mb > 0).then_some(s.settings.max_message_mb as usize * 1024 * 1024);
    let config = WebSocketConfig::default().max_message_size(limit).max_frame_size(limit);
    let tls = Connector::Rustls(crate::core::protocols::grpc::tls_config(s.skip_verify, false)?);
    let work = connect_async_tls_with_config(req, Some(config), true, Some(tls));
    let done = if s.timeout_ms > 0 {
        tokio::time::timeout(Duration::from_millis(s.timeout_ms), work).await.map_err(|_| format!("No answer after {} ms", s.timeout_ms))?
    } else {
        work.await
    };
    let (ws, res) = done.map_err(|e| match e {
        tokio_tungstenite::tungstenite::Error::Http(r) => {
            let body = r.body().as_ref().map(|b| String::from_utf8_lossy(b).chars().take(400).collect::<String>()).unwrap_or_default();
            format!("The server answered {} instead of opening a WebSocket. {body}", r.status())
        }
        other => format!("Could not connect: {other}"),
    })?;
    let more = res.headers().iter().map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect();
    Ok((ws, more))
}

/// Why a connection ended.
enum End {
    Asked,
    /// The other side or the network; worth another try.
    Lost(String),
}

fn goodbye(m: Option<tokio_tungstenite::tungstenite::protocol::CloseFrame>) -> String {
    match m {
        Some(c) if c.reason.is_empty() => format!("Disconnected by the server with code {}", u16::from(c.code)),
        Some(c) => format!("Disconnected by the server with code {}: {}", u16::from(c.code), c.reason),
        None => "Disconnected by the server".into(),
    }
}

/// Waits before the next try. False when there is none left, or the person stopped it.
async fn again(log: &Log, s: &Socket, tried: &mut u32, why: &str, rx: &mut UnboundedReceiver<LiveCmd>) -> bool {
    if *tried >= s.settings.reconnect_attempts {
        log.fault(why);
        return false;
    }
    *tried += 1;
    log.state(LiveState::Connecting);
    log.info(format!("{why}. Try {tried} of {} in {} ms", s.settings.reconnect_attempts, s.settings.reconnect_ms));
    let wait = tokio::time::sleep(Duration::from_millis(s.settings.reconnect_ms));
    tokio::pin!(wait);
    loop {
        tokio::select! {
            _ = &mut wait => return true,
            cmd = rx.recv() => if matches!(cmd, None | Some(LiveCmd::Close)) {
                return false;
            },
        }
    }
}

pub(super) async fn websocket(log: &Log, s: Socket, mut rx: UnboundedReceiver<LiveCmd>) -> Result<(), String> {
    let mut tried = 0;
    loop {
        let end = match connect(&s, &s.settings.subprotocols).await {
            Ok((ws, more)) => {
                tried = 0;
                log.state(LiveState::Open);
                log.push(Way::Info, "", format!("Connected to {}", s.url), more);
                messages(log, ws, &mut rx).await
            }
            Err(e) => End::Lost(e),
        };
        match end {
            End::Asked => {
                log.info(format!("Disconnected from {}", s.url));
                return Ok(());
            }
            End::Lost(why) => {
                if !again(log, &s, &mut tried, &why, &mut rx).await {
                    return Ok(());
                }
            }
        }
    }
}

async fn messages(log: &Log, mut ws: Ws, rx: &mut UnboundedReceiver<LiveCmd>) -> End {
    loop {
        tokio::select! {
            cmd = rx.recv() => {
                let sent = match cmd {
                    Some(LiveCmd::Send(t)) => {
                        log.push(Way::Out, "", t.clone(), Vec::new());
                        ws.send(Message::Text(t.into())).await
                    }
                    Some(LiveCmd::SendBinary(b)) => {
                        log.binary(Way::Out, "", &b, Vec::new());
                        ws.send(Message::Binary(b.into())).await
                    }
                    Some(LiveCmd::Ping) => {
                        log.push(Way::Out, "ping", "", Vec::new());
                        ws.send(Message::Ping(Vec::new().into())).await
                    }
                    Some(LiveCmd::Close) | None => {
                        let _ = tokio::time::timeout(Duration::from_secs(1), ws.close(None)).await;
                        return End::Asked;
                    }
                    _ => Ok(()),
                };
                if let Err(e) = sent {
                    return End::Lost(format!("Sending failed: {e}"));
                }
            }
            msg = ws.next() => match msg {
                Some(Ok(Message::Text(t))) => log.push(Way::In, "", t.to_string(), Vec::new()),
                Some(Ok(Message::Binary(b))) => log.binary(Way::In, "", &b, Vec::new()),
                Some(Ok(Message::Pong(_))) => log.push(Way::In, "pong", "", Vec::new()),
                Some(Ok(Message::Close(c))) => return End::Lost(goodbye(c)),
                Some(Ok(_)) => {}
                Some(Err(e)) => return End::Lost(format!("The connection broke: {e}")),
                None => return End::Lost("Disconnected by the server".into()),
            },
        }
    }
}

// ---------------------------------------------------------------------- Socket.IO

/// The WebSocket address and the namespace of a Socket.IO address.
fn socket_io_address(s: &Socket) -> Result<(String, String), String> {
    let url = s.url.trim();
    let url = if url.contains("://") { url.to_string() } else { format!("http://{url}") };
    let (scheme, rest) = url.split_once("://").unwrap_or(("http", &url));
    let scheme = if matches!(scheme, "https" | "wss") { "wss" } else { "ws" };
    let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (host, namespace) = rest.split_once('/').unwrap_or((rest, ""));
    if host.is_empty() {
        return Err("Enter the address of the server".into());
    }
    let path = s.settings.sio_path.trim().trim_matches('/');
    let path = if path.is_empty() { "socket.io" } else { path };
    let engine = if s.settings.sio_version == "2" { 3 } else { 4 };
    let query = if query.is_empty() { String::new() } else { format!("&{query}") };
    let namespace = namespace.trim_end_matches('/');
    Ok((format!("{scheme}://{host}/{path}/?EIO={engine}&transport=websocket{query}"), if namespace.is_empty() { String::new() } else { format!("/{namespace}") }))
}

/// Type, namespace, number and content of a Socket.IO packet, without the leading 4.
fn packet(text: &str) -> Option<(char, String, Option<u64>, Value)> {
    let kind = text.chars().next()?;
    let mut rest = &text[kind.len_utf8()..];
    if matches!(kind, '5' | '6') {
        // Number of attachments that follow.
        rest = rest.split_once('-').map_or(rest, |r| r.1);
    }
    let mut namespace = String::new();
    if rest.starts_with('/') {
        let (ns, after) = rest.split_once(',').unwrap_or((rest, ""));
        namespace = ns.to_string();
        rest = after;
    }
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let number = rest[..digits].parse().ok();
    let content = &rest[digits..];
    Some((kind, namespace, number, serde_json::from_str(content).unwrap_or(Value::Null)))
}

fn shown(args: &[Value]) -> String {
    match args {
        [one] => one.as_str().map_or_else(|| serde_json::to_string_pretty(one).unwrap_or_default(), str::to_string),
        [] => String::new(),
        many => serde_json::to_string_pretty(many).unwrap_or_default(),
    }
}

pub(super) async fn socket_io(log: &Log, s: Socket, mut rx: UnboundedReceiver<LiveCmd>) -> Result<(), String> {
    let (url, namespace) = socket_io_address(&s)?;
    let socket = Socket { url: url.clone(), ..s.clone() };
    let mut listen: Vec<String> = s.settings.sio_events.iter().filter(|e| e.on && !e.name.trim().is_empty()).map(|e| e.name.trim().to_string()).collect();
    let mut tried = 0;
    loop {
        let end = match connect(&socket, "").await {
            Ok((ws, more)) => {
                log.push(Way::Info, "", format!("Reached {url}"), more);
                tried = 0;
                socket_io_messages(log, ws, &s, &namespace, &mut listen, &mut rx).await
            }
            Err(e) => End::Lost(e),
        };
        match end {
            End::Asked => {
                log.info("Disconnected");
                return Ok(());
            }
            End::Lost(why) => {
                if !again(log, &s, &mut tried, &why, &mut rx).await {
                    return Ok(());
                }
            }
        }
    }
}

async fn socket_io_messages(log: &Log, mut ws: Ws, s: &Socket, namespace: &str, listen: &mut Vec<String>, rx: &mut UnboundedReceiver<LiveCmd>) -> End {
    let old = s.settings.sio_version == "2";
    let at = if namespace.is_empty() { String::new() } else { format!("{namespace},") };
    let mut every = tokio::time::interval(Duration::from_secs(25));
    every.tick().await;
    let mut asked = 0u64;
    macro_rules! put {
        ($text:expr) => {
            if let Err(e) = ws.send(Message::Text($text.into())).await {
                return End::Lost(format!("Sending failed: {e}"));
            }
        };
    }
    loop {
        tokio::select! {
            // Version 2 clients ping; later ones answer the pings of the server.
            _ = every.tick(), if old => put!("2"),
            cmd = rx.recv() => match cmd {
                Some(LiveCmd::Emit { event, args, ack }) => {
                    let mut all = vec![Value::String(event.clone())];
                    all.extend(args.iter().cloned());
                    let number = if ack {
                        asked += 1;
                        asked.to_string()
                    } else {
                        String::new()
                    };
                    put!(format!("42{at}{number}{}", Value::Array(all)));
                    let more = if ack { vec![("ack".to_string(), number)] } else { Vec::new() };
                    log.push(Way::Out, &event, shown(&args), more);
                }
                Some(LiveCmd::Listen(names)) => *listen = names,
                Some(LiveCmd::Close) | None => {
                    let _ = ws.send(Message::Text(format!("41{at}").into())).await;
                    let _ = tokio::time::timeout(Duration::from_secs(1), ws.close(None)).await;
                    return End::Asked;
                }
                _ => {}
            },
            msg = ws.next() => {
                let text = match msg {
                    Some(Ok(Message::Text(t))) => t.to_string(),
                    Some(Ok(Message::Binary(b))) => {
                        log.binary(Way::In, "attachment", &b, Vec::new());
                        continue;
                    }
                    Some(Ok(Message::Close(c))) => return End::Lost(goodbye(c)),
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return End::Lost(format!("The connection broke: {e}")),
                    None => return End::Lost("Disconnected by the server".into()),
                };
                match text.chars().next() {
                    Some('0') => {
                        if let Some(ms) = serde_json::from_str::<Value>(&text[1..]).ok().and_then(|v| v["pingInterval"].as_u64()).filter(|_| old) {
                            every = tokio::time::interval(Duration::from_millis(ms.max(1_000)));
                            every.tick().await;
                        }
                        // Version 2 joins the main namespace by itself.
                        if !old || !namespace.is_empty() {
                            put!(format!("40{at}"));
                        }
                    }
                    Some('1') => return End::Lost("Disconnected by the server".into()),
                    Some('2') => put!(format!("3{}", &text[1..])),
                    Some('4') => {
                        let Some((kind, _, number, v)) = packet(&text[1..]) else { continue };
                        match kind {
                            '0' => {
                                log.state(LiveState::Open);
                                let sid = v["sid"].as_str().map(|s| vec![("sid".to_string(), s.to_string())]).unwrap_or_default();
                                log.push(Way::Info, "", if namespace.is_empty() { "Connected".to_string() } else { format!("Connected to {namespace}") }, sid);
                            }
                            '1' => return End::Lost("Disconnected by the server".into()),
                            '2' | '5' => {
                                let all = v.as_array().cloned().unwrap_or_default();
                                let event = all.first().and_then(Value::as_str).unwrap_or("message").to_string();
                                if listen.is_empty() || listen.contains(&event) {
                                    let more = number.map(|n| vec![("asks for ack".to_string(), n.to_string())]).unwrap_or_default();
                                    log.push(Way::In, &event, shown(all.get(1..).unwrap_or_default()), more);
                                }
                            }
                            '3' | '6' => {
                                let more = number.map(|n| vec![("ack".to_string(), n.to_string())]).unwrap_or_default();
                                log.push(Way::In, "ack", shown(v.as_array().map(Vec::as_slice).unwrap_or_default()), more);
                            }
                            '4' => {
                                let why = v["message"].as_str().or(v.as_str()).unwrap_or("no reason given").to_string();
                                log.fault(format!("The server refused the connection: {why}"));
                                return End::Asked;
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

// ---------------------------------------------------------------------- GraphQL subscriptions

pub(super) async fn graphql(log: &Log, s: Socket, query: &str, variables: Value, operation: &str, mut rx: UnboundedReceiver<LiveCmd>) -> Result<(), String> {
    let url = match s.url.trim().split_once("://") {
        Some(("https", r)) => format!("wss://{r}"),
        Some(("http", r)) => format!("ws://{r}"),
        _ => s.url.trim().to_string(),
    };
    let protocols = if s.settings.subprotocols.trim().is_empty() { "graphql-transport-ws, graphql-ws" } else { s.settings.subprotocols.as_str() };
    let headers = s.headers.iter().filter(|h| !h.0.eq_ignore_ascii_case("sec-websocket-protocol")).cloned().collect();
    let (mut ws, more) = connect(&Socket { url: url.clone(), headers, ..s.clone() }, protocols).await?;
    let old = more.iter().any(|(k, v)| k.eq_ignore_ascii_case("sec-websocket-protocol") && v == "graphql-ws");
    log.push(Way::Info, "", format!("Connected to {url}"), more);
    // Servers read the login from here when they cannot see the headers.
    let login: serde_json::Map<String, Value> = s.headers.iter().filter(|h| h.0.eq_ignore_ascii_case("authorization")).map(|h| (h.0.clone(), h.1.clone().into())).collect();
    let mut payload = json!({ "query": query, "variables": variables });
    if !operation.is_empty() {
        payload["operationName"] = operation.into();
    }
    let fail = |e: tokio_tungstenite::tungstenite::Error| format!("The connection broke: {e}");
    ws.send(Message::Text(json!({ "type": "connection_init", "payload": login }).to_string().into())).await.map_err(fail)?;
    loop {
        tokio::select! {
            cmd = rx.recv() => if matches!(cmd, None | Some(LiveCmd::Close)) {
                let stop = if old { "stop" } else { "complete" };
                let _ = ws.send(Message::Text(json!({ "id": "1", "type": stop }).to_string().into())).await;
                let _ = tokio::time::timeout(Duration::from_secs(1), ws.close(None)).await;
                log.info("Unsubscribed");
                return Ok(());
            },
            msg = ws.next() => {
                let text = match msg {
                    Some(Ok(Message::Text(t))) => t.to_string(),
                    Some(Ok(Message::Close(c))) => return Err(goodbye(c)),
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Err(fail(e)),
                    None => return Err("Disconnected by the server".into()),
                };
                let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                let content = || serde_json::to_string_pretty(&v["payload"]).unwrap_or_default();
                match v["type"].as_str().unwrap_or_default() {
                    "connection_ack" => {
                        log.state(LiveState::Open);
                        let start = if old { "start" } else { "subscribe" };
                        ws.send(Message::Text(json!({ "id": "1", "type": start, "payload": payload }).to_string().into())).await.map_err(fail)?;
                        log.push(Way::Out, "subscribe", query, Vec::new());
                    }
                    "next" | "data" => {
                        let way = if v["payload"]["errors"].is_array() { Way::Fault } else { Way::In };
                        log.push(way, "next", content(), Vec::new());
                    }
                    "error" | "connection_error" => {
                        log.push(Way::Fault, "error", content(), Vec::new());
                        return Ok(());
                    }
                    "complete" => {
                        log.info("The server ended the subscription");
                        return Ok(());
                    }
                    "ping" => ws.send(Message::Text(json!({ "type": "pong" }).to_string().into())).await.map_err(fail)?,
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::until;
    use super::super::{close, open, send, LiveSettings, LiveTarget};
    use super::*;
    use uuid::Uuid;

    fn socket(url: String) -> Socket {
        Socket { url, headers: Vec::new(), settings: LiveSettings::default(), skip_verify: false, timeout_ms: 3_000 }
    }

    #[test]
    fn packets_are_read() {
        assert_eq!(packet(r#"2/chat,12["hi",{"a":1}]"#), Some(('2', "/chat".into(), Some(12), json!(["hi", { "a": 1 }]))));
        assert_eq!(packet(r#"51-["file",{"_placeholder":true,"num":0}]"#).unwrap().3[0], "file");
        assert_eq!(packet("0").unwrap().0, '0');
        let mut s = socket("https://x.dev/chat?room=1".into());
        assert_eq!(socket_io_address(&s).unwrap(), ("wss://x.dev/socket.io/?EIO=4&transport=websocket&room=1".into(), "/chat".into()));
        s.settings.sio_version = "2".into();
        s.url = "localhost:3000".into();
        assert_eq!(socket_io_address(&s).unwrap(), ("ws://localhost:3000/socket.io/?EIO=3&transport=websocket".into(), String::new()));
    }

    /// A server that echoes; for Socket.IO it answers an event with an ack and an event.
    fn server(sio: bool) -> u16 {
        let rt = super::super::runtime();
        let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        rt.spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                if sio {
                    ws.send(Message::Text(r#"0{"sid":"a","pingInterval":25000}"#.into())).await.unwrap();
                }
                while let Some(Ok(m)) = ws.next().await {
                    let Message::Text(t) = &m else {
                        if m.is_binary() {
                            let _ = ws.send(m).await;
                        }
                        continue;
                    };
                    let answers = match (sio, t.as_str()) {
                        (false, t) => vec![t.to_string()],
                        (true, "40") => vec![r#"40{"sid":"b"}"#.to_string()],
                        (true, "421[\"hi\",5]") => vec!["431[\"ok\"]".to_string(), r#"42["news",{"n":1}]"#.to_string(), r#"42["noise"]"#.to_string()],
                        _ => vec![],
                    };
                    for a in answers {
                        let _ = ws.send(Message::Text(a.into())).await;
                    }
                }
            }
        });
        port
    }

    #[test]
    fn a_websocket_sends_and_receives() {
        let id = Uuid::new_v4();
        open(id, LiveTarget::WebSocket(socket(format!("ws://127.0.0.1:{}", server(false)))));
        until(id, |v| v.state == LiveState::Open);
        send(id, LiveCmd::Send("one".into())).unwrap();
        send(id, LiveCmd::SendBinary(vec![1, 2])).unwrap();
        let v = until(id, |v| v.frames.iter().filter(|f| f.way == Way::In).count() == 2);
        assert_eq!(v.frames.iter().filter(|f| f.way == Way::In).map(|f| (f.text.as_str(), f.binary)).collect::<Vec<_>>(), [("one", false), ("AQI=", true)]);
        close(id);
        until(id, |v| v.state == LiveState::Closed && v.frames.last().is_some_and(|f| f.text.starts_with("Disconnected")));
        assert!(send(id, LiveCmd::Ping).is_err());
    }

    #[test]
    fn socket_io_shows_the_events_asked_for() {
        let id = Uuid::new_v4();
        let mut s = socket(format!("http://127.0.0.1:{}", server(true)));
        s.settings.sio_events = vec![super::super::Watch { name: "news".into(), on: true, ..Default::default() }];
        open(id, LiveTarget::SocketIo(s));
        until(id, |v| v.state == LiveState::Open);
        send(id, LiveCmd::Emit { event: "hi".into(), args: vec![json!(5)], ack: true }).unwrap();
        let v = until(id, |v| v.frames.iter().filter(|f| f.way == Way::In).count() == 2);
        assert_eq!(v.frames.iter().filter(|f| f.way == Way::In).map(|f| f.label.as_str()).collect::<Vec<_>>(), ["ack", "news"]);
    }
}
