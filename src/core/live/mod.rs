//! Open connections of WebSocket, Socket.IO, MQTT, GraphQL subscription, gRPC stream and MCP
//! requests. Each request has at most one; it stays open while other tabs are used.

mod mcp;
mod mqtt;
mod sockets;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::task::AbortHandle;
use uuid::Uuid;

pub use mcp::{discover, register, Discovery, McpLink};

use super::protocols::grpc::{self, GrpcEvent, GrpcTarget};

/// Frames kept per connection.
const KEEP: usize = 2_000;

type Pairs = Vec<(String, String)>;

/// Settings of a request that keeps a connection. Saved with the request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveSettings {
    /// `text`, `json`, `xml`, `html`, `base64` or `hex`; the last two are sent as binary.
    pub format: String,
    pub subprotocols: String,
    pub reconnect_attempts: u32,
    pub reconnect_ms: u64,
    pub max_message_mb: u32,
    /// Socket.IO: `4` (also version 3) or `2`.
    pub sio_version: String,
    pub sio_path: String,
    pub sio_ack: bool,
    /// Events to show. None shows all.
    pub sio_events: Vec<Watch>,
    /// More arguments of the event, after the first.
    pub sio_args: Vec<String>,
    /// `3.1.1` or `5`.
    pub mqtt_version: String,
    pub mqtt_clean: bool,
    pub mqtt_keep_alive: u16,
    pub mqtt_expiry: u32,
    pub mqtt_topics: Vec<Watch>,
    pub mqtt_qos: u8,
    pub mqtt_retain: bool,
    pub mqtt_will_topic: String,
    pub mqtt_will_message: String,
    pub mqtt_will_qos: u8,
    pub mqtt_will_retain: bool,
    /// gRPC files on this computer. Empty uses server reflection.
    pub protos: Vec<String>,
    pub proto_folders: Vec<String>,
    /// MCP: `stdio` or `http`.
    pub mcp_transport: String,
    /// Environment of the MCP program, one `NAME=value` per line.
    pub mcp_env: String,
    /// What to call: `tools`, `resources` or `prompts`.
    pub mcp_part: String,
}

/// An event or topic to listen to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Watch {
    pub name: String,
    pub on: bool,
    pub qos: u8,
    pub description: String,
}

impl Default for LiveSettings {
    fn default() -> Self {
        Self {
            format: "text".into(),
            subprotocols: String::new(),
            reconnect_attempts: 0,
            reconnect_ms: 5_000,
            max_message_mb: 5,
            sio_version: "4".into(),
            sio_path: "/socket.io".into(),
            sio_ack: false,
            sio_events: Vec::new(),
            sio_args: Vec::new(),
            mqtt_version: "5".into(),
            mqtt_clean: true,
            mqtt_keep_alive: 60,
            mqtt_expiry: 0,
            mqtt_topics: Vec::new(),
            mqtt_qos: 0,
            mqtt_retain: false,
            mqtt_will_topic: String::new(),
            mqtt_will_message: String::new(),
            mqtt_will_qos: 0,
            mqtt_will_retain: false,
            protos: Vec::new(),
            proto_folders: Vec::new(),
            mcp_transport: "stdio".into(),
            mcp_env: String::new(),
            mcp_part: "tools".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Out,
    In,
    Info,
    Fault,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveFrame {
    pub id: u64,
    pub at: DateTime<Utc>,
    pub way: Way,
    /// Event, topic or method.
    pub label: String,
    pub text: String,
    pub bytes: usize,
    /// `text` is Base64.
    pub binary: bool,
    /// Headers, QoS and the like.
    pub more: Pairs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LiveState {
    #[default]
    Closed,
    Connecting,
    Open,
}

/// A question of the server that waits for the person: MCP elicitation or sampling.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub id: Value,
    pub method: String,
    pub params: Value,
}

/// What the page shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LiveView {
    pub state: LiveState,
    pub frames: Vec<LiveFrame>,
    /// MQTT topics: name and QoS, when the broker has accepted them.
    pub topics: Vec<(String, u8)>,
    /// MCP: `server`, `tools`, `resources`, `templates`, `prompts`.
    pub catalog: Value,
    pub asks: Vec<Ask>,
    pub opened: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub enum LiveCmd {
    Send(String),
    SendBinary(Vec<u8>),
    Ping,
    Emit { event: String, args: Vec<Value>, ack: bool },
    /// Socket.IO events to show; none shows all.
    Listen(Vec<String>),
    Publish { topic: String, payload: Vec<u8>, qos: u8, retain: bool },
    Subscribe { topic: String, qos: u8 },
    Unsubscribe(String),
    /// gRPC: no more messages from this side.
    End,
    /// MCP request.
    Call { method: String, params: Value },
    Answer { id: Value, result: Result<Value, String> },
    Close,
}

#[derive(Debug, Clone)]
pub struct Socket {
    pub url: String,
    pub headers: Pairs,
    pub settings: LiveSettings,
    pub skip_verify: bool,
    /// Time to connect, 0 for no limit.
    pub timeout_ms: u64,
}

#[derive(Debug, Clone)]
pub enum LiveTarget {
    WebSocket(Socket),
    SocketIo(Socket),
    Mqtt { socket: Socket, client_id: String, login: Option<(String, String)> },
    GraphQl { socket: Socket, query: String, variables: Value, operation: String },
    Grpc { target: GrpcTarget, messages: Vec<String>, more: bool },
    Mcp(McpLink),
}

struct Session {
    number: u64,
    next: u64,
    view: LiveView,
    tx: UnboundedSender<LiveCmd>,
    task: Option<AbortHandle>,
}

static SESSIONS: Mutex<Option<HashMap<Uuid, Session>>> = Mutex::new(None);
static VERSION: AtomicU64 = AtomicU64::new(0);
static NUMBER: AtomicU64 = AtomicU64::new(0);

/// Network work of the live protocols runs here, apart from the window.
pub fn runtime() -> &'static Runtime {
    static RT: LazyLock<Runtime> = LazyLock::new(|| {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("putman-live").enable_all().build().expect("a runtime for connections")
    });
    &RT
}

fn sessions() -> MutexGuard<'static, Option<HashMap<Uuid, Session>>> {
    SESSIONS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Grows with every change.
pub fn version() -> u64 {
    VERSION.load(Ordering::Relaxed)
}

pub fn view(id: Uuid) -> LiveView {
    sessions().as_ref().and_then(|s| s.get(&id)).map(|s| s.view.clone()).unwrap_or_default()
}

pub fn state(id: Uuid) -> LiveState {
    sessions().as_ref().and_then(|s| s.get(&id)).map(|s| s.view.state).unwrap_or_default()
}

pub fn send(id: Uuid, cmd: LiveCmd) -> Result<(), String> {
    let all = sessions();
    let s = all.as_ref().and_then(|s| s.get(&id)).filter(|s| s.view.state != LiveState::Closed);
    s.ok_or("Connect first")?.tx.send(cmd).map_err(|_| "The connection is closed".to_string())
}

/// Ends the connection. The messages stay.
pub fn close(id: Uuid) {
    let mut all = sessions();
    let Some(s) = all.as_mut().and_then(|s| s.get_mut(&id)) else { return };
    if s.view.state == LiveState::Open {
        let _ = s.tx.send(LiveCmd::Close);
        // A server that does not answer the goodbye must not keep the connection.
        if let Some(task) = s.task.take() {
            runtime().spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                task.abort();
            });
        }
        let number = s.number;
        drop(all);
        Log { id, number }.state(LiveState::Closed);
    } else if let Some(task) = s.task.take() {
        task.abort();
        let number = s.number;
        drop(all);
        let log = Log { id, number };
        log.info("Cancelled");
        log.state(LiveState::Closed);
    }
}

pub fn clear(id: Uuid) {
    if let Some(s) = sessions().as_mut().and_then(|s| s.get_mut(&id)) {
        s.view.frames.clear();
        VERSION.fetch_add(1, Ordering::Relaxed);
    }
}

/// Closes connections whose request is no longer open in a tab.
pub fn keep_only(open: &[Uuid]) {
    let gone: Vec<Uuid> = sessions().as_ref().map(|s| s.keys().filter(|id| !open.contains(id)).copied().collect()).unwrap_or_default();
    for id in gone {
        close(id);
        if let Some(all) = sessions().as_mut() {
            all.remove(&id);
        }
    }
}

/// Connects. Messages of the connection before stay in the list.
pub fn open(id: Uuid, target: LiveTarget) {
    close(id);
    let (tx, rx) = unbounded_channel();
    let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
    {
        let mut all = sessions();
        let all = all.get_or_insert_default();
        let old = all.remove(&id);
        let (next, frames) = old.map(|o| (o.next, o.view.frames)).unwrap_or_default();
        let view = LiveView { state: LiveState::Connecting, frames, ..Default::default() };
        all.insert(id, Session { number, next, view, tx, task: None });
    }
    VERSION.fetch_add(1, Ordering::Relaxed);
    let log = Log { id, number };
    let task = runtime().spawn(async move {
        let done = match target {
            LiveTarget::WebSocket(s) => sockets::websocket(&log, s, rx).await,
            LiveTarget::SocketIo(s) => sockets::socket_io(&log, s, rx).await,
            LiveTarget::GraphQl { socket, query, variables, operation } => sockets::graphql(&log, socket, &query, variables, &operation, rx).await,
            LiveTarget::Mqtt { socket, client_id, login } => mqtt::run(&log, socket, &client_id, login, rx).await,
            LiveTarget::Grpc { target, messages, more } => stream(&log, target, messages, more, rx).await,
            LiveTarget::Mcp(link) => mcp::run(&log, link, rx).await,
        };
        if let Err(e) = done {
            log.fault(e);
        }
        log.state(LiveState::Closed);
    });
    if let Some(s) = sessions().as_mut().and_then(|s| s.get_mut(&id)).filter(|s| s.number == number) {
        s.task = Some(task.abort_handle());
    }
}

/// Writes into the session it was made for; a newer connection of the same request is left alone.
#[derive(Clone, Copy)]
pub(super) struct Log {
    id: Uuid,
    number: u64,
}

impl Log {
    fn with<R>(&self, change: impl FnOnce(&mut Session) -> R) -> Option<R> {
        let mut all = sessions();
        let s = all.as_mut()?.get_mut(&self.id).filter(|s| s.number == self.number)?;
        let out = change(s);
        VERSION.fetch_add(1, Ordering::Relaxed);
        Some(out)
    }

    fn push(&self, way: Way, label: &str, text: impl Into<String>, more: Pairs) {
        let text = text.into();
        self.frame(way, label, text.len(), text, false, more);
    }

    fn binary(&self, way: Way, label: &str, bytes: &[u8], more: Pairs) {
        use base64::Engine as _;
        self.frame(way, label, bytes.len(), base64::engine::general_purpose::STANDARD.encode(bytes), true, more);
    }

    fn frame(&self, way: Way, label: &str, bytes: usize, text: String, binary: bool, more: Pairs) {
        self.with(|s| {
            s.next += 1;
            s.view.frames.push(LiveFrame { id: s.next, at: Utc::now(), way, label: label.to_string(), text, bytes, binary, more });
            let over = s.view.frames.len().saturating_sub(KEEP);
            s.view.frames.drain(..over);
        });
    }

    fn info(&self, text: impl Into<String>) {
        self.push(Way::Info, "", text, Vec::new());
    }

    fn fault(&self, text: impl Into<String>) {
        self.push(Way::Fault, "", text, Vec::new());
    }

    fn state(&self, state: LiveState) {
        self.with(|s| {
            if state == LiveState::Open && s.view.state != state {
                s.view.opened = Some(Utc::now());
            }
            if state == LiveState::Closed {
                s.view.topics.clear();
                s.view.asks.clear();
            }
            s.view.state = state;
        });
    }

    fn change(&self, change: impl FnOnce(&mut LiveView)) {
        self.with(|s| change(&mut s.view));
    }
}

/// Messages a client stream starts with: each item of a list, or nothing so that they are sent by hand.
pub fn opening(body: &str) -> Vec<String> {
    match serde_json::from_str(body) {
        Ok(Value::Array(a)) => a.iter().map(Value::to_string).collect(),
        _ => Vec::new(),
    }
}

/// A gRPC call whose messages come and go one by one.
async fn stream(log: &Log, t: GrpcTarget, messages: Vec<String>, more: bool, mut rx: UnboundedReceiver<LiveCmd>) -> Result<(), String> {
    let schema = grpc::schema_of(&t, false).await?;
    let (_, m) = schema.method(&t.method).ok_or_else(|| format!("The schema has no method “{}”", t.method))?;
    let output = m.output.clone();
    let (tx, raw) = unbounded_channel::<Vec<u8>>();
    for text in messages {
        let _ = tx.send(encode(&t, &text)?);
        log.push(Way::Out, "", text, Vec::new());
    }
    // Without more messages the request ends here.
    let mut raw_tx = more.then_some(tx);
    let l = *log;
    let call = grpc::call(&t, &t.method, raw, move |e| match e {
        GrpcEvent::Headers(h) => {
            l.state(LiveState::Open);
            l.push(Way::Info, "", "Response started", h);
        }
        GrpcEvent::Message(m) => match schema.decode(&output, &m) {
            Ok(v) => l.push(Way::In, "", serde_json::to_string_pretty(&v).unwrap_or_default(), Vec::new()),
            Err(e) => l.binary(Way::In, &e, &m, Vec::new()),
        },
        GrpcEvent::End { status, message, trailers } => {
            let text = format!("{status} {}{}{message}", grpc::status_name(status), if message.is_empty() { "" } else { ": " });
            l.push(if status == 0 { Way::Info } else { Way::Fault }, "", text, trailers);
        }
    });
    tokio::pin!(call);
    log.state(LiveState::Open);
    loop {
        tokio::select! {
            r = &mut call => return r,
            cmd = rx.recv() => match cmd {
                Some(LiveCmd::Send(text)) => match (&raw_tx, encode(&t, &text)) {
                    (Some(to), Ok(m)) => {
                        let _ = to.send(m);
                        log.push(Way::Out, "", text, Vec::new());
                    }
                    (Some(_), Err(e)) => log.fault(e),
                    (None, _) => log.fault("Streaming has ended on this side"),
                },
                Some(LiveCmd::End) if raw_tx.take().is_some() => log.info("No more messages from this side"),
                Some(LiveCmd::Close) | None => {
                    log.info("Cancelled");
                    return Ok(());
                }
                _ => {}
            },
        }
    }
}

fn encode(t: &GrpcTarget, text: &str) -> Result<Vec<u8>, String> {
    let schema = grpc::known_schema(t).ok_or("The schema was replaced. Connect again")?;
    let (_, m) = schema.method(&t.method).ok_or("The method is gone from the schema")?;
    let v: Value = if text.trim().is_empty() { serde_json::json!({}) } else { serde_json::from_str(text).map_err(|e| format!("The message is not valid JSON: {e}"))? };
    schema.encode(&m.input, &v)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Waits until the connection shows what the test looks for.
    pub fn until(id: Uuid, what: impl Fn(&LiveView) -> bool) -> LiveView {
        for _ in 0..300 {
            let v = view(id);
            if what(&v) {
                return v;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("not reached: {:#?}", view(id));
    }

    #[test]
    fn settings_are_small_when_unset() {
        let s: LiveSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, LiveSettings::default());
    }
}
