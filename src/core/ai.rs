//! Talks to AI models: Claude over its Messages API, and anything that speaks the chat completions
//! format of OpenAI (OpenAI, Ollama and most gateways).

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const ANTHROPIC_VERSION: &str = "2026-10-21";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
/// Tries after a busy or overloaded answer.
const RETRIES: u32 = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Provider {
    #[default]
    Anthropic,
    OpenAi,
    Ollama,
    Custom,
}

impl Provider {
    pub const ALL: [Self; 4] = [Self::Anthropic, Self::OpenAi, Self::Ollama, Self::Custom];

    pub fn key(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAi => "openai",
            Self::Ollama => "ollama",
            Self::Custom => "custom",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL.into_iter().find(|p| p.key() == key).unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Anthropic => "Anthropic (Claude)",
            Self::OpenAi => "OpenAI",
            Self::Ollama => "Ollama, on this computer",
            Self::Custom => "Other, OpenAI-compatible",
        }
    }

    pub fn default_url(self) -> &'static str {
        match self {
            Self::Anthropic => "https://api.anthropic.com/v1",
            Self::OpenAi => "https://api.openai.com/v1",
            Self::Ollama => "http://localhost:11434/v1",
            Self::Custom => "",
        }
    }

    /// Name of its key in the vault.
    pub fn vault_name(self) -> String {
        format!("ai-{}-key", self.key())
    }

    /// Variable other programs keep the key in.
    pub fn env_name(self) -> Option<&'static str> {
        match self {
            Self::Anthropic => Some("ANTHROPIC_API_KEY"),
            Self::OpenAi => Some("OPENAI_API_KEY"),
            _ => None,
        }
    }

    pub fn needs_key(self) -> bool {
        matches!(self, Self::Anthropic | Self::OpenAi)
    }

    /// Models offered before the list of the provider was loaded.
    pub fn known_models(self) -> &'static [&'static str] {
        match self {
            Self::Anthropic => &["claude-opus-5-6", "claude-sonnet-5-6", "claude-haiku-5-5", "claude-fable-5-2"],
            _ => &[],
        }
    }
}

/// How much Agent Mode may do before it asks.
pub const APPROVALS: [(&str, &str); 3] = [
    ("all", "Ask before sending requests and before changes"),
    ("changes", "Ask before changes only"),
    ("none", "Never ask"),
];

pub const EFFORTS: [(&str, &str); 6] =
    [("", "Model default"), ("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Very high"), ("max", "Maximum")];

/// A local MCP server whose tools Agent Mode may use.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolServer {
    pub name: String,
    pub command: String,
    pub on: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub provider: String,
    /// Model per provider.
    pub models: std::collections::BTreeMap<String, String>,
    /// Address per provider, where it differs from the usual one.
    pub urls: std::collections::BTreeMap<String, String>,
    pub approve: String,
    pub effort: String,
    /// Agent Mode may send requests.
    pub may_send: bool,
    /// Agent Mode may change collections and environments.
    pub may_change: bool,
    pub instructions: String,
    pub servers: Vec<ToolServer>,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            provider: Provider::Anthropic.key().into(),
            models: Default::default(),
            urls: Default::default(),
            approve: "all".into(),
            effort: String::new(),
            may_send: true,
            may_change: true,
            instructions: String::new(),
            servers: Vec::new(),
        }
    }
}

impl AiSettings {
    pub fn provider(&self) -> Provider {
        Provider::from_key(&self.provider)
    }

    pub fn model(&self, p: Provider) -> String {
        let set = self.models.get(p.key()).filter(|m| !m.trim().is_empty()).cloned();
        set.unwrap_or_else(|| p.known_models().first().copied().unwrap_or_default().to_string())
    }

    pub fn url(&self, p: Provider) -> String {
        let set = self.urls.get(p.key()).map(|u| u.trim().trim_end_matches('/').to_string()).filter(|u| !u.is_empty());
        set.unwrap_or_else(|| p.default_url().to_string())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolDef {
    pub name: String,
    pub about: String,
    pub schema: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(String),
    Use { id: String, name: String, input: Value },
    Result { id: String, text: String, error: bool },
}

/// One message of the conversation.
#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    pub user: bool,
    pub parts: Vec<Part>,
    /// Exactly what Claude answered, to be sent back unchanged. Empty for others.
    pub raw: Vec<Value>,
}

impl Turn {
    pub fn text(user: bool, text: impl Into<String>) -> Self {
        Self { user, parts: vec![Part::Text(text.into())], raw: Vec::new() }
    }

    pub fn uses(&self) -> Vec<(String, String, Value)> {
        self.parts
            .iter()
            .filter_map(|p| match p {
                Part::Use { id, name, input } => Some((id.clone(), name.clone(), input.clone())),
                _ => None,
            })
            .collect()
    }

    pub fn words(&self) -> String {
        let all: Vec<&str> = self.parts.iter().filter_map(|p| if let Part::Text(t) = p { Some(t.as_str()) } else { None }).collect();
        all.join("\n\n")
    }
}

#[derive(Clone, Debug, Default)]
pub struct Call {
    pub provider: Provider,
    pub url: String,
    pub key: String,
    pub model: String,
    pub system: String,
    pub turns: Vec<Turn>,
    pub tools: Vec<ToolDef>,
    pub max_tokens: u32,
    /// Not sent to Claude, which does not take it.
    pub temperature: Option<f64>,
    pub effort: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Delta {
    Text(String),
    Thinking(String),
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Stop {
    #[default]
    Done,
    Tools,
    Length,
    Refused(String),
    Other(String),
}

impl Stop {
    /// What to tell the user, if the answer is not complete.
    pub fn note(&self) -> Option<String> {
        match self {
            Self::Done | Self::Tools => None,
            Self::Length => Some("The answer was cut off. Raise the maximum length to get all of it.".into()),
            Self::Refused(why) if why.is_empty() => Some("The model declined to answer.".into()),
            Self::Refused(why) => Some(format!("The model declined to answer: {why}")),
            Self::Other(why) => Some(format!("The model stopped early: {why}")),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub turn: Turn,
    pub stop: Stop,
    pub model: String,
    pub tokens_in: u64,
    pub tokens_out: u64,
}

// ------------------------------------------------------------------ Requests

/// Models that always think and take an effort.
fn thinks(model: &str) -> bool {
    ["claude-opus-5", "claude-sonnet-5", "claude-haiku-5", "claude-fable-5", "claude-mythos-5"].iter().any(|m| model.starts_with(m))
}

/// Models that can hand a declined request to another one.
fn has_fallback(call: &Call) -> bool {
    call.url == Provider::Anthropic.default_url()
        && ["claude-opus-5", "claude-sonnet-5-5", "claude-sonnet-5-6", "claude-fable-5"].iter().any(|m| call.model.starts_with(m))
}

fn anthropic_body(call: &Call) -> Value {
    let messages: Vec<Value> = call
        .turns
        .iter()
        .map(|t| {
            let content: Vec<Value> = if !t.raw.is_empty() {
                t.raw.clone()
            } else {
                t.parts
                    .iter()
                    .filter_map(|p| match p {
                        Part::Text(t) if t.trim().is_empty() => None,
                        Part::Text(t) => Some(json!({"type": "text", "text": t})),
                        Part::Use { id, name, input } => Some(json!({"type": "tool_use", "id": id, "name": name, "input": input})),
                        Part::Result { id, text, error } => Some(json!({"type": "tool_result", "tool_use_id": id, "content": text, "is_error": error})),
                    })
                    .collect()
            };
            json!({"role": if t.user { "user" } else { "assistant" }, "content": content})
        })
        .collect();
    let mut body = json!({
        "model": call.model,
        "max_tokens": call.max_tokens,
        "stream": true,
        "messages": messages,
        "cache_control": {"type": "ephemeral"},
    });
    if !call.system.trim().is_empty() {
        body["system"] = json!(call.system);
    }
    if !call.tools.is_empty() {
        body["tools"] = call.tools.iter().map(|t| json!({"name": t.name, "description": t.about, "input_schema": t.schema})).collect();
    }
    if thinks(&call.model) {
        body["thinking"] = json!({"type": "adaptive", "display": "summarized"});
        if !call.effort.is_empty() {
            body["output_config"] = json!({"effort": call.effort});
        }
    }
    if has_fallback(call) {
        body["fallbacks"] = json!("default");
    }
    body
}

fn openai_body(call: &Call) -> Value {
    let mut messages = Vec::new();
    if !call.system.trim().is_empty() {
        messages.push(json!({"role": "system", "content": call.system}));
    }
    for t in &call.turns {
        for p in &t.parts {
            if let Part::Result { id, text, .. } = p {
                messages.push(json!({"role": "tool", "tool_call_id": id, "content": text}));
            }
        }
        let words = t.words();
        let uses: Vec<Value> = t
            .uses()
            .into_iter()
            .map(|(id, name, input)| json!({"id": id, "type": "function", "function": {"name": name, "arguments": input.to_string()}}))
            .collect();
        if words.is_empty() && uses.is_empty() {
            continue;
        }
        let mut m = json!({"role": if t.user { "user" } else { "assistant" }, "content": words});
        if !uses.is_empty() {
            m["tool_calls"] = Value::Array(uses);
        }
        messages.push(m);
    }
    let mut body = json!({"model": call.model, "stream": true, "stream_options": {"include_usage": true}, "messages": messages});
    let limit = if call.provider == Provider::OpenAi { "max_completion_tokens" } else { "max_tokens" };
    body[limit] = json!(call.max_tokens);
    if let Some(t) = call.temperature {
        body["temperature"] = json!(t);
    }
    if !call.effort.is_empty() && call.provider == Provider::OpenAi {
        body["reasoning_effort"] = json!(call.effort);
    }
    if !call.tools.is_empty() {
        body["tools"] = call
            .tools
            .iter()
            .map(|t| json!({"type": "function", "function": {"name": t.name, "description": t.about, "parameters": t.schema}}))
            .collect();
    }
    body
}

/// What the call looks like on the wire, without the key. For the code view.
pub fn preview(call: &Call) -> (String, Value) {
    match call.provider {
        Provider::Anthropic => (format!("{}/messages", call.url), anthropic_body(call)),
        _ => (format!("{}/chat/completions", call.url), openai_body(call)),
    }
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder().connect_timeout(Duration::from_secs(15)).read_timeout(Duration::from_secs(300)).build().map_err(|e| e.to_string())
}

fn signed(req: reqwest::RequestBuilder, provider: Provider, key: &str) -> reqwest::RequestBuilder {
    match provider {
        Provider::Anthropic => req.header("x-api-key", key).header("anthropic-version", ANTHROPIC_VERSION),
        _ if key.is_empty() => req,
        _ => req.bearer_auth(key),
    }
}

/// The error of a provider in one line.
fn explain(status: u16, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    let said = v["error"]["message"].as_str().or(v["error"].as_str()).or(v["message"].as_str()).unwrap_or("").to_string();
    let hint = match status {
        401 | 403 => "The key was not accepted",
        404 => "The model or address was not found",
        429 => "Too many requests, or the account has no credit left",
        529 | 503 => "The provider is overloaded, try again soon",
        _ => "The provider answered with an error",
    };
    if said.is_empty() { format!("{hint} ({status}).") } else { format!("{hint} ({status}): {said}") }
}

fn unreachable(provider: Provider, url: &str, e: &reqwest::Error) -> String {
    if provider == Provider::Ollama && e.is_connect() {
        return format!("Ollama does not answer at {url}. Is it running?");
    }
    format!("Could not reach {url}: {}", e.without_url_text())
}

trait WithoutUrl {
    fn without_url_text(&self) -> String;
}

impl WithoutUrl for reqwest::Error {
    fn without_url_text(&self) -> String {
        if self.is_timeout() {
            "it took too long".into()
        } else if self.is_connect() {
            "no connection".into()
        } else {
            self.to_string()
        }
    }
}

/// Names of the models an account can use.
pub async fn models(provider: Provider, url: &str, key: &str) -> Result<Vec<String>, String> {
    if url.is_empty() {
        return Err("Enter the address of the provider first.".into());
    }
    let at = if provider == Provider::Anthropic { format!("{url}/models?limit=1000") } else { format!("{url}/models") };
    let res = signed(client()?.get(at), provider, key).timeout(Duration::from_secs(20)).send().await.map_err(|e| unreachable(provider, url, &e))?;
    let status = res.status().as_u16();
    let body = res.text().await.map_err(|e| e.to_string())?;
    if status >= 400 {
        return Err(explain(status, &body));
    }
    let v: Value = serde_json::from_str(&body).map_err(|_| "The address does not answer like an AI provider.".to_string())?;
    let mut names: Vec<String> = v["data"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(String::from)).collect();
    if provider != Provider::Anthropic {
        names.sort();
    }
    Ok(names)
}

/// Sends the conversation and reads the answer as it is written. Drop the future to stop it.
pub async fn run(call: &Call, mut on: impl FnMut(Delta)) -> Result<Reply, String> {
    if call.model.trim().is_empty() {
        return Err("Choose a model first.".into());
    }
    if call.provider.needs_key() && call.key.is_empty() {
        return Err(format!("Add a key for {} in Settings, AI.", call.provider.label()));
    }
    if call.url.is_empty() {
        return Err("Enter the address of the provider in Settings, AI.".into());
    }
    let (url, body) = preview(call);
    let client = client()?;
    let mut tried = 0;
    let mut res = loop {
        let mut req = signed(client.post(&url), call.provider, &call.key).json(&body);
        if call.provider == Provider::Anthropic && has_fallback(call) {
            req = req.header("anthropic-beta", FALLBACK_BETA);
        }
        let res = req.send().await.map_err(|e| unreachable(call.provider, &call.url, &e))?;
        let status = res.status().as_u16();
        if status < 400 {
            break res;
        }
        let wait = res.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
        let text = res.text().await.unwrap_or_default();
        if tried == RETRIES || !matches!(status, 429 | 500 | 502 | 503 | 529) || wait.is_some_and(|w| w > 30) {
            return Err(explain(status, &text));
        }
        tried += 1;
        tokio::time::sleep(Duration::from_secs(wait.unwrap_or(u64::from(tried) * 2))).await;
    };
    let mut reader: Box<dyn Reader + Send> = match call.provider {
        Provider::Anthropic => Box::<Claude>::default(),
        _ => Box::<Chat>::default(),
    };
    let mut waiting: Vec<u8> = Vec::new();
    while let Some(part) = res.chunk().await.map_err(|e| format!("The answer broke off: {}", e.without_url_text()))? {
        waiting.extend_from_slice(&part);
        while let Some(end) = waiting.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = waiting.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.trim().strip_prefix("data:").map(str::trim) else { continue };
            if let Ok(v) = serde_json::from_str::<Value>(data) {
                reader.event(&v, &mut on)?;
            }
        }
    }
    reader.finish(&call.model)
}

// ------------------------------------------------------------------ Answers

trait Reader {
    fn event(&mut self, v: &Value, on: &mut dyn FnMut(Delta)) -> Result<(), String>;
    fn finish(self: Box<Self>, model: &str) -> Result<Reply, String>;
}

fn said(v: &Value) -> String {
    v["error"]["message"].as_str().or(v["error"].as_str()).unwrap_or("unknown error").to_string()
}

#[derive(Default)]
struct Claude {
    blocks: Vec<Value>,
    /// Input of the tool call being written.
    input: String,
    stop: Option<String>,
    why: String,
    model: String,
    tokens_in: u64,
    tokens_out: u64,
    ended: bool,
}

impl Claude {
    fn usage(&mut self, u: &Value) {
        let n = |k: &str| u[k].as_u64();
        let read = [n("input_tokens"), n("cache_read_input_tokens"), n("cache_creation_input_tokens")];
        if read[0].is_some() {
            self.tokens_in = read.into_iter().flatten().sum();
        }
        self.tokens_out = n("output_tokens").unwrap_or(self.tokens_out);
    }
}

fn append(block: &mut Value, field: &str, more: &str) {
    let mut text = block[field].as_str().unwrap_or_default().to_string();
    text.push_str(more);
    block[field] = Value::String(text);
}

impl Reader for Claude {
    fn event(&mut self, v: &Value, on: &mut dyn FnMut(Delta)) -> Result<(), String> {
        match v["type"].as_str().unwrap_or_default() {
            "message_start" => {
                self.model = v["message"]["model"].as_str().unwrap_or_default().into();
                self.usage(&v["message"]["usage"]);
            }
            "content_block_start" => {
                self.input.clear();
                self.blocks.push(v["content_block"].clone());
            }
            "content_block_delta" => {
                let d = &v["delta"];
                let Some(block) = self.blocks.last_mut() else { return Ok(()) };
                let s = |k: &str| d[k].as_str().unwrap_or_default();
                match d["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        append(block, "text", s("text"));
                        on(Delta::Text(s("text").into()));
                    }
                    "thinking_delta" => {
                        append(block, "thinking", s("thinking"));
                        on(Delta::Thinking(s("thinking").into()));
                    }
                    "signature_delta" => append(block, "signature", s("signature")),
                    "input_json_delta" => self.input.push_str(s("partial_json")),
                    _ => {}
                }
            }
            "content_block_stop" => {
                if let Some(block) = self.blocks.last_mut().filter(|b| b["type"] == "tool_use") {
                    if !self.input.trim().is_empty() {
                        // Kept out of the conversation when it is cut off, see `finish`.
                        block["input"] = serde_json::from_str(&self.input).unwrap_or(Value::Null);
                    }
                }
            }
            "message_delta" => {
                self.stop = v["delta"]["stop_reason"].as_str().map(String::from).or(self.stop.take());
                self.why = v["delta"]["stop_details"]["explanation"].as_str().unwrap_or_default().into();
                self.usage(&v["usage"]);
            }
            "message_stop" => self.ended = true,
            "error" => return Err(format!("The provider stopped with an error: {}", said(v))),
            _ => {}
        }
        Ok(())
    }

    fn finish(mut self: Box<Self>, model: &str) -> Result<Reply, String> {
        if !self.ended {
            return Err("The answer broke off before its end.".into());
        }
        let stop = match self.stop.as_deref() {
            Some("tool_use") => Stop::Tools,
            None | Some("end_turn" | "stop_sequence") => Stop::Done,
            Some("max_tokens") => Stop::Length,
            Some("refusal") => Stop::Refused(std::mem::take(&mut self.why)),
            Some(other) => Stop::Other(other.replace('_', " ")),
        };
        // What the model that declined thought or wanted to call is not part of the conversation.
        if let Some(last) = self.blocks.iter().rposition(|b| b["type"] == "fallback") {
            let mut at = 0;
            self.blocks.retain(|b| {
                at += 1;
                at > last || matches!(b["type"].as_str(), Some("text" | "fallback"))
            });
        }
        if stop != Stop::Tools {
            self.blocks.retain(|b| b["type"] != "tool_use");
        }
        self.blocks.retain(|b| b["type"] != "text" || !b["text"].as_str().unwrap_or_default().trim().is_empty());
        let parts: Vec<Part> = self
            .blocks
            .iter()
            .filter_map(|b| {
                let s = |k: &str| b[k].as_str().unwrap_or_default().to_string();
                match b["type"].as_str()? {
                    "text" => Some(Part::Text(s("text"))),
                    "tool_use" => Some(Part::Use { id: s("id"), name: s("name"), input: b["input"].clone() }),
                    _ => None,
                }
            })
            .collect();
        let model = if self.model.is_empty() { model.to_string() } else { self.model.clone() };
        Ok(Reply { turn: Turn { user: false, parts, raw: self.blocks }, stop, model, tokens_in: self.tokens_in, tokens_out: self.tokens_out })
    }
}

#[derive(Default)]
struct Chat {
    text: String,
    /// Id, name, input as text.
    calls: Vec<(String, String, String)>,
    stop: Option<String>,
    model: String,
    tokens_in: u64,
    tokens_out: u64,
}

impl Reader for Chat {
    fn event(&mut self, v: &Value, on: &mut dyn FnMut(Delta)) -> Result<(), String> {
        if !v["error"].is_null() {
            return Err(format!("The provider stopped with an error: {}", said(v)));
        }
        if let Some(m) = v["model"].as_str().filter(|_| self.model.is_empty()) {
            self.model = m.into();
        }
        if v["usage"].is_object() {
            self.tokens_in = v["usage"]["prompt_tokens"].as_u64().unwrap_or_default();
            self.tokens_out = v["usage"]["completion_tokens"].as_u64().unwrap_or_default();
        }
        let choice = &v["choices"][0];
        let d = &choice["delta"];
        if let Some(t) = d["content"].as_str().filter(|t| !t.is_empty()) {
            self.text.push_str(t);
            on(Delta::Text(t.into()));
        }
        if let Some(t) = d["reasoning_content"].as_str().or(d["reasoning"].as_str()).filter(|t| !t.is_empty()) {
            on(Delta::Thinking(t.into()));
        }
        for c in d["tool_calls"].as_array().into_iter().flatten() {
            let new_id = c["id"].as_str().filter(|i| !i.is_empty());
            // Some servers leave out the index and send each call whole.
            let at = match c["index"].as_u64() {
                Some(i) => i as usize,
                None if new_id.is_some() || self.calls.is_empty() => self.calls.len(),
                None => self.calls.len() - 1,
            };
            if at > 128 {
                return Err("The model asked for too many tools at once.".into());
            }
            while self.calls.len() <= at {
                self.calls.push(Default::default());
            }
            let slot = &mut self.calls[at];
            if let Some(id) = new_id {
                slot.0 = id.into();
            }
            slot.1.push_str(c["function"]["name"].as_str().unwrap_or_default());
            match &c["function"]["arguments"] {
                Value::String(s) => slot.2.push_str(s),
                Value::Null => {}
                whole => slot.2 = whole.to_string(),
            }
        }
        if let Some(r) = choice["finish_reason"].as_str() {
            self.stop = Some(r.into());
        }
        Ok(())
    }

    fn finish(self: Box<Self>, model: &str) -> Result<Reply, String> {
        let stop = match self.stop.as_deref() {
            None => return Err("The answer broke off before its end.".into()),
            Some("length") => Stop::Length,
            Some("content_filter") => Stop::Refused(String::new()),
            Some(_) if !self.calls.is_empty() => Stop::Tools,
            Some(_) => Stop::Done,
        };
        let mut parts = Vec::new();
        if !self.text.trim().is_empty() {
            parts.push(Part::Text(self.text));
        }
        if stop == Stop::Tools {
            parts.extend(self.calls.into_iter().enumerate().map(|(i, (id, name, input))| {
                let id = if id.is_empty() { format!("call_{i}") } else { id };
                let input = if input.trim().is_empty() { json!({}) } else { serde_json::from_str(&input).unwrap_or(Value::Null) };
                Part::Use { id, name, input }
            }));
        }
        let model = if self.model.is_empty() { model.to_string() } else { self.model };
        Ok(Reply { turn: Turn { user: false, parts, raw: Vec::new() }, stop, model, tokens_in: self.tokens_in, tokens_out: self.tokens_out })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(mut r: Box<dyn Reader + Send>, events: &[Value]) -> (Reply, Vec<Delta>) {
        let mut seen = Vec::new();
        for e in events {
            r.event(e, &mut |d| seen.push(d)).unwrap();
        }
        (r.finish("m").unwrap(), seen)
    }

    #[test]
    fn a_claude_answer_with_a_tool_call_is_kept_as_it_came() {
        let events = [
            json!({"type": "message_start", "message": {"model": "claude-opus-5-6", "usage": {"input_tokens": 10, "cache_read_input_tokens": 5, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "Hm"}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "abc"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "t1", "name": "find", "input": {}}}),
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "{\"q\":"}}),
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "\"a\"}"}}),
            json!({"type": "content_block_stop", "index": 1}),
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 9}}),
            json!({"type": "message_stop"}),
        ];
        let (reply, seen) = read(Box::<Claude>::default(), &events);
        assert_eq!(reply.stop, Stop::Tools);
        assert_eq!((reply.tokens_in, reply.tokens_out), (15, 9));
        assert_eq!(reply.turn.uses(), [("t1".to_string(), "find".to_string(), json!({"q": "a"}))]);
        assert_eq!(reply.turn.raw[0], json!({"type": "thinking", "thinking": "Hm", "signature": "abc"}));
        assert_eq!(seen, [Delta::Thinking("Hm".into())]);
        let call = Call { model: "claude-opus-5-6".into(), url: Provider::Anthropic.default_url().into(), temperature: Some(0.5), turns: vec![reply.turn], ..Default::default() };
        let body = anthropic_body(&call);
        assert_eq!(body["messages"][0]["content"][0]["signature"], "abc");
        assert!(body.get("temperature").is_none());
        assert_eq!(body["fallbacks"], "default");
    }

    #[test]
    fn what_a_declining_model_wanted_to_do_is_dropped() {
        let start = |b: Value| json!({"type": "content_block_start", "content_block": b});
        let events = [
            start(json!({"type": "thinking", "thinking": "x", "signature": "s"})),
            start(json!({"type": "text", "text": "Part"})),
            start(json!({"type": "tool_use", "id": "a", "name": "n", "input": {}})),
            start(json!({"type": "fallback"})),
            start(json!({"type": "text", "text": "Rest"})),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 1}}),
            json!({"type": "message_stop"}),
        ];
        let (reply, _) = read(Box::<Claude>::default(), &events);
        let kinds: Vec<&str> = reply.turn.raw.iter().filter_map(|b| b["type"].as_str()).collect();
        assert_eq!(kinds, ["text", "fallback", "text"]);
    }

    #[test]
    fn a_chat_answer_joins_the_pieces_of_a_tool_call() {
        let d = |d: Value| json!({"model": "x", "choices": [{"delta": d}]});
        let events = [
            d(json!({"content": "Look"})),
            d(json!({"tool_calls": [{"index": 0, "id": "c1", "function": {"name": "find", "arguments": ""}}]})),
            d(json!({"tool_calls": [{"index": 0, "function": {"arguments": "{\"q\":1}"}}]})),
            json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
            json!({"choices": [], "usage": {"prompt_tokens": 3, "completion_tokens": 4}}),
        ];
        let (reply, _) = read(Box::<Chat>::default(), &events);
        assert_eq!(reply.stop, Stop::Tools);
        assert_eq!(reply.tokens_out, 4);
        assert_eq!(reply.turn.uses(), [("c1".to_string(), "find".to_string(), json!({"q": 1}))]);
        let result = Turn { user: true, parts: vec![Part::Result { id: "c1".into(), text: "ok".into(), error: false }], raw: vec![] };
        let body = openai_body(&Call { provider: Provider::Ollama, turns: vec![reply.turn, result], ..Default::default() });
        assert_eq!(body["messages"][0]["tool_calls"][0]["function"]["arguments"], "{\"q\":1}");
        assert_eq!(body["messages"][1]["role"], "tool");
    }

    #[test]
    fn an_answer_without_an_end_is_an_error() {
        assert!(Box::<Claude>::default().finish("m").is_err());
        assert!(Box::<Chat>::default().finish("m").is_err());
    }
}
