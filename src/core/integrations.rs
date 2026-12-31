//! Messages to other services when something happens in the workspace.

use std::time::Duration;

use serde_json::{json, Value};

use super::items::Integration;

/// Key and label of the events an integration can send.
pub const EVENTS: [(&str, &str); 5] = [
    ("run_failed", "A collection run fails"),
    ("run_finished", "A collection run finishes"),
    ("monitor_failed", "A monitor starts failing"),
    ("monitor_recovered", "A monitor works again"),
    ("synced", "The workspace is synced"),
];

/// A kind of service, with what its two fields mean.
pub struct Service {
    pub key: &'static str,
    pub label: &'static str,
    pub url_label: &'static str,
    pub url_hint: &'static str,
    /// Empty when the service needs no secret.
    pub secret_label: &'static str,
}

pub const SERVICES: [Service; 6] = [
    Service { key: "slack", label: "Slack", url_label: "Incoming webhook URL", url_hint: "https://hooks.slack.com/services/…", secret_label: "" },
    Service { key: "teams", label: "Microsoft Teams", url_label: "Workflow webhook URL", url_hint: "https://….logic.azure.com/…", secret_label: "" },
    Service { key: "discord", label: "Discord", url_label: "Webhook URL", url_hint: "https://discord.com/api/webhooks/…", secret_label: "" },
    Service { key: "github", label: "GitHub issues", url_label: "Repository", url_hint: "owner/repository", secret_label: "Access token" },
    Service { key: "pagerduty", label: "PagerDuty", url_label: "Component (optional)", url_hint: "checkout-api", secret_label: "Integration key" },
    Service { key: "webhook", label: "Webhook", url_label: "URL", url_hint: "https://example.com/hooks/putman", secret_label: "Bearer token (optional)" },
];

pub fn service(key: &str) -> &'static Service {
    SERVICES.iter().find(|s| s.key == key).unwrap_or(&SERVICES[SERVICES.len() - 1])
}

/// What happened. Holds names and counts only, never request or response content.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub event: &'static str,
    pub title: String,
    pub text: String,
    /// Groups messages about the same thing, so that a recovery closes the alert.
    pub about: String,
}

impl Integration {
    pub fn wants(&self, event: &str) -> bool {
        self.enabled && self.events.contains(event)
    }

    /// Why it cannot send yet.
    pub fn problem(&self) -> Option<&'static str> {
        let url = self.url.trim();
        match self.service.as_str() {
            "github" if url.split('/').filter(|p| !p.is_empty()).count() != 2 => Some("Enter the repository as owner/name."),
            "github" if self.secret.trim().is_empty() => Some("Add an access token."),
            "pagerduty" if self.secret.trim().is_empty() => Some("Add an integration key."),
            "github" | "pagerduty" => None,
            _ if url.is_empty() => Some("Add a URL."),
            _ if !(url.starts_with("https://") || url.starts_with("http://") || url.starts_with("{{")) => Some("The URL must start with https://."),
            _ => None,
        }
    }
}

/// Address, body and bearer token of the call.
fn call_for(i: &Integration, url: &str, secret: &str, m: &Message) -> (String, Value, String) {
    let plain = format!("{}\n{}", m.title, m.text);
    match i.service.as_str() {
        "slack" => (url.into(), json!({ "text": format!("*{}*\n{}", slack_escape(&m.title), slack_escape(&m.text)) }), String::new()),
        "discord" => (url.into(), json!({ "content": plain.chars().take(1900).collect::<String>(), "allowed_mentions": { "parse": [] } }), String::new()),
        "teams" => (
            url.into(),
            json!({
                "type": "message",
                "attachments": [{
                    "contentType": "application/vnd.microsoft.card.adaptive",
                    "content": {
                        "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                        "type": "AdaptiveCard",
                        "version": "1.4",
                        "body": [
                            { "type": "TextBlock", "text": m.title, "weight": "Bolder", "wrap": true },
                            { "type": "TextBlock", "text": m.text, "wrap": true }
                        ]
                    }
                }]
            }),
            String::new(),
        ),
        "github" => (
            format!("https://api.github.com/repos/{}/issues", url.trim_matches('/')),
            json!({ "title": m.title, "body": m.text }),
            secret.into(),
        ),
        "pagerduty" => {
            let source = if url.is_empty() { "PutMan" } else { url };
            let mut body = json!({
                "routing_key": secret,
                "event_action": if m.event.ends_with("_failed") { "trigger" } else { "resolve" },
                "dedup_key": m.about,
            });
            if m.event.ends_with("_failed") {
                body["payload"] = json!({ "summary": m.title, "source": source, "severity": "error", "custom_details": { "text": m.text } });
            }
            ("https://events.pagerduty.com/v2/enqueue".into(), body, String::new())
        }
        _ => (
            url.into(),
            json!({ "event": m.event, "title": m.title, "text": m.text, "about": m.about, "sent_at": chrono::Utc::now().to_rfc3339() }),
            secret.into(),
        ),
    }
}

fn slack_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Sends one message. `url` and `secret` have their variables filled in.
pub async fn send(i: &Integration, url: &str, secret: &str, m: &Message) -> Result<(), String> {
    let (to, body, token) = call_for(i, url.trim(), secret.trim(), m);
    let client = reqwest::Client::builder().timeout(Duration::from_secs(20)).user_agent("PutMan").build().map_err(|e| e.to_string())?;
    let mut call = client.post(&to).json(&body);
    if !token.is_empty() {
        call = call.bearer_auth(token);
    }
    // The address can hold a secret, so it stays out of the error.
    let answer = call.send().await.map_err(|e| e.without_url().to_string())?;
    let status = answer.status();
    if status.is_success() {
        return Ok(());
    }
    Err(match status.as_u16() {
        401 | 403 => "The service refused the credentials. Connect it again with new ones.".into(),
        404 | 410 => "This address no longer exists. Connect it again with a new one.".into(),
        code => {
            let text: String = answer.text().await.unwrap_or_default().chars().take(160).collect();
            format!("The service answered {code}. {text}").trim_end().to_string()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(event: &'static str) -> Message {
        Message { event, title: "Orders <failed>".into(), text: "2 of 5 requests".into(), about: "m1".into() }
    }

    #[test]
    fn each_service_gets_its_own_shape() {
        let of = |s: &str| Integration { service: s.into(), url: "x".into(), secret: "k".into(), enabled: true, ..Default::default() };
        let (_, slack, _) = call_for(&of("slack"), "u", "", &message("run_failed"));
        assert_eq!(slack["text"], "*Orders &lt;failed&gt;*\n2 of 5 requests");
        let (to, _, token) = call_for(&of("github"), "a/b", "t", &message("run_failed"));
        assert_eq!((to.as_str(), token.as_str()), ("https://api.github.com/repos/a/b/issues", "t"));
        let (_, open, _) = call_for(&of("pagerduty"), "", "k", &message("monitor_failed"));
        let (_, close, _) = call_for(&of("pagerduty"), "", "k", &message("monitor_recovered"));
        assert_eq!((open["event_action"].as_str(), close["event_action"].as_str()), (Some("trigger"), Some("resolve")));
        assert_eq!(open["dedup_key"], close["dedup_key"]);
    }

    #[test]
    fn missing_settings_are_named() {
        let mut i = Integration { service: "github".into(), url: "repo".into(), ..Default::default() };
        assert!(i.problem().is_some());
        i.url = "me/repo".into();
        i.secret = "{{token}}".into();
        assert_eq!(i.problem(), None);
        i.service = "webhook".into();
        i.url = "ftp://x".into();
        assert!(i.problem().is_some());
    }
}
