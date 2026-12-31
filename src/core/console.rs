//! Footer console log lines (request URL, status, script messages).

use std::sync::{Arc, LazyLock};

use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{ResponseView, TimingBreakdown};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConsoleLevel {
    #[default]
    Info,
    Warn,
    Error,
    Script,
    Network,
    Cloud,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleLine {
    pub at: DateTime<Utc>,
    pub level: ConsoleLevel,
    pub message: String,
    /// The call this line is about. Kept in memory only.
    #[serde(skip)]
    pub record: Option<Arc<NetRecord>>,
}

/// One request and its answer, to open in the console.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetRecord {
    pub request: Uuid,
    pub method: String,
    pub url: String,
    pub status: u16,
    pub status_text: String,
    pub error: Option<String>,
    pub timing: TimingBreakdown,
    pub sent_headers: Vec<(String, String)>,
    pub sent_body: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// Size of the whole body, which may be cut above.
    pub body_bytes: usize,
    /// Values to hide wherever they appear.
    secrets: Vec<String>,
}

/// Longest body kept for the console.
const BODY_MAX: usize = 100_000;

fn cut(text: &str) -> String {
    if text.len() <= BODY_MAX {
        return text.to_string();
    }
    let end = (0..=BODY_MAX).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
    format!("{}\n… cut, open the response to see all of it", &text[..end])
}

pub fn is_secret_header(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    matches!(n.as_str(), "authorization" | "proxy-authorization" | "cookie" | "set-cookie") || ["token", "secret", "api-key", "apikey", "password"].iter().any(|w| n.contains(w))
}

pub const HIDDEN: &str = "••••••";

impl NetRecord {
    /// `with_content` keeps headers and bodies too.
    pub fn new(request: Uuid, method: &str, url: &str, view: &ResponseView, with_content: bool, secrets: Vec<String>) -> Self {
        let keep = |h: &Vec<(String, String)>| if with_content { h.clone() } else { Vec::new() };
        Self {
            request,
            method: method.into(),
            url: url.into(),
            status: view.status,
            status_text: view.status_text.clone(),
            error: view.error.clone(),
            timing: view.timing.clone(),
            sent_headers: keep(&view.sent_headers),
            sent_body: view.sent_body.as_deref().filter(|_| with_content).map(cut).unwrap_or_default(),
            headers: keep(&view.headers),
            body: if with_content { cut(&view.body) } else { String::new() },
            body_bytes: view.body.len(),
            // Short values would hide half of the text.
            secrets: secrets.into_iter().filter(|s| s.trim().len() >= 4).collect(),
        }
    }

    pub fn header(&self, name: &str, value: &str) -> String {
        if is_secret_header(name) {
            // The scheme helps to find mistakes and is no secret.
            return match value.split_once(' ') {
                Some((scheme, _)) if name.to_ascii_lowercase().ends_with("authorization") && scheme.chars().all(|c| c.is_ascii_alphabetic()) => format!("{scheme} {HIDDEN}"),
                _ => HIDDEN.into(),
            };
        }
        self.hide(value)
    }

    /// Text without passwords and tokens.
    pub fn hide(&self, text: &str) -> String {
        static NAMED: LazyLock<Regex> = LazyLock::new(|| {
            let name = r"[\w-]*(?:password|passwd|secret|token|api_?-?key)[\w-]*";
            Regex::new(&format!(r#"(?i)("{name}"\s*:\s*")((?:[^"\\]|\\.)*)(")|((?:^|[?&\s]){name}=)([^&\s]+)"#)).expect("a valid pattern")
        });
        let mut out = text.to_string();
        for s in &self.secrets {
            out = out.replace(s.as_str(), HIDDEN);
        }
        NAMED.replace_all(&out, |c: &regex::Captures| match c.get(1) {
            Some(before) => format!("{}{HIDDEN}{}", before.as_str(), &c[3]),
            None => format!("{}{HIDDEN}", &c[4]),
        }).into_owned()
    }
}

impl ConsoleLine {
    pub fn info(msg: impl Into<String>) -> Self {
        Self {
            at: Utc::now(),
            level: ConsoleLevel::Info,
            message: msg.into(),
            record: None,
        }
    }

    pub fn warn(msg: impl Into<String>) -> Self {
        Self {
            at: Utc::now(),
            level: ConsoleLevel::Warn,
            message: msg.into(),
            record: None,
        }
    }

    pub fn error(msg: impl Into<String>) -> Self {
        Self {
            at: Utc::now(),
            level: ConsoleLevel::Error,
            message: msg.into(),
            record: None,
        }
    }

    pub fn script(msg: impl Into<String>) -> Self {
        Self {
            at: Utc::now(),
            level: ConsoleLevel::Script,
            message: msg.into(),
            record: None,
        }
    }

    pub fn network(msg: impl Into<String>) -> Self {
        Self {
            at: Utc::now(),
            level: ConsoleLevel::Network,
            message: msg.into(),
            record: None,
        }
    }

    pub fn cloud(msg: impl Into<String>) -> Self {
        Self {
            at: Utc::now(),
            level: ConsoleLevel::Cloud,
            message: msg.into(),
            record: None,
        }
    }
}

impl ConsoleLine {
    pub fn about(mut self, record: Arc<NetRecord>) -> Self {
        self.message = record.hide(&self.message);
        self.record = Some(record);
        self
    }
}

pub const CONSOLE_MAX: usize = 500;

pub fn push_console(lines: &mut Vec<ConsoleLine>, line: ConsoleLine) {
    lines.push(line);
    if lines.len() > CONSOLE_MAX {
        let drain = lines.len() - CONSOLE_MAX;
        lines.drain(0..drain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_hide_secrets() {
        let view = ResponseView { sent_headers: vec![("Authorization".into(), "Bearer abc".into())], body: r#"{"access_token":"xy\"z","id":7}"#.into(), ..ResponseView::error("x", vec![]) };
        let r = NetRecord::new(Uuid::new_v4(), "GET", "https://a.dev/?api_key=99&b=1", &view, true, vec!["hunter22".into(), "a".into()]);
        assert_eq!(r.header("Authorization", "Bearer abc"), format!("Bearer {HIDDEN}"));
        assert_eq!(r.header("X-Note", "is hunter22 ok"), format!("is {HIDDEN} ok"));
        assert_eq!(r.hide(&r.url), format!("https://a.dev/?api_key={HIDDEN}&b=1"));
        assert_eq!(r.hide(&r.body), format!(r#"{{"access_token":"{HIDDEN}","id":7}}"#));
        assert!(NetRecord::new(r.request, "GET", "", &view, false, vec![]).body.is_empty());
    }

    #[test]
    fn test_console_levels_and_constructors() {
        let info = ConsoleLine::info("info test");
        assert_eq!(info.level, ConsoleLevel::Info);
        assert_eq!(info.message, "info test");

        let warn = ConsoleLine::warn("warn test");
        assert_eq!(warn.level, ConsoleLevel::Warn);

        let err = ConsoleLine::error("err test");
        assert_eq!(err.level, ConsoleLevel::Error);

        let script = ConsoleLine::script("script test");
        assert_eq!(script.level, ConsoleLevel::Script);

        let net = ConsoleLine::network("GET https://example.com");
        assert_eq!(net.level, ConsoleLevel::Network);

        let cloud = ConsoleLine::cloud("switched to branch putman-env-prod");
        assert_eq!(cloud.level, ConsoleLevel::Cloud);
    }

    #[test]
    fn test_push_console_max_limit() {
        let mut lines = Vec::new();
        for i in 0..(CONSOLE_MAX + 50) {
            push_console(&mut lines, ConsoleLine::info(format!("msg {i}")));
        }
        assert_eq!(lines.len(), CONSOLE_MAX);
        assert_eq!(lines.first().unwrap().message, "msg 50");
        assert_eq!(lines.last().unwrap().message, format!("msg {}", CONSOLE_MAX + 49));
    }

    #[test]
    fn test_console_level_serde_roundtrip() {
        for level in [
            ConsoleLevel::Info,
            ConsoleLevel::Warn,
            ConsoleLevel::Error,
            ConsoleLevel::Script,
            ConsoleLevel::Network,
            ConsoleLevel::Cloud,
        ] {
            let json = serde_json::to_string(&level).unwrap();
            let de: ConsoleLevel = serde_json::from_str(&json).unwrap();
            assert_eq!(de, level);
        }
    }
}
