//! Rules every API in the workspace should follow, a quality score, and a scanner for secrets
//! written down where other people can read them.

use std::sync::LazyLock;

use regex::Regex;
use uuid::Uuid;

use super::cloud_sync::looks_like_secret_key;
use super::items::{CustomRule, Governance};
use super::{Collection, CollectionItem, Environment, KeyValue, RequestDraft};

/// A built-in rule.
pub struct Rule {
    pub key: &'static str,
    pub title: &'static str,
    pub why: &'static str,
    /// Counts double and shows in red.
    pub is_error: bool,
    broken: fn(&RequestDraft) -> bool,
}

pub const RULES: [Rule; 11] = [
    Rule { key: "https", title: "Uses HTTPS", why: "Plain HTTP sends everything readable to anyone on the way.", is_error: true, broken: plain_http },
    Rule { key: "secret-in-url", title: "No secret in the address", why: "Addresses end up in logs and browser history.", is_error: true, broken: secret_in_url },
    Rule { key: "host-variable", title: "Host comes from a variable", why: "One variable switches every request to another environment.", is_error: false, broken: fixed_host },
    Rule { key: "description", title: "Request has a description", why: "People can use it without asking.", is_error: false, broken: |r| r.description.trim().is_empty() },
    Rule { key: "example", title: "Request has an example", why: "Examples show the answer and feed mock servers.", is_error: false, broken: |r| r.examples.is_empty() },
    Rule { key: "tests", title: "Request has tests", why: "Runs and monitors only notice what tests check.", is_error: false, broken: |r| r.test_script.trim().is_empty() },
    Rule { key: "get-body", title: "GET has no body", why: "Many servers and caches drop it.", is_error: false, broken: |r| r.method.as_str() == "GET" && !r.body.trim().is_empty() },
    Rule { key: "path-verbs", title: "Path has no verb", why: "The method already says what happens: DELETE /users/1, not /deleteUser.", is_error: false, broken: verb_in_path },
    Rule { key: "path-case", title: "Path is lower case", why: "One style is easier to guess.", is_error: false, broken: |r| segments(&r.url).iter().any(|s| s.chars().any(char::is_uppercase)) },
    Rule { key: "trailing-slash", title: "Path does not end in a slash", why: "/users and /users/ can be two different pages.", is_error: false, broken: |r| path_of(&r.url).len() > 1 && path_of(&r.url).ends_with('/') },
    Rule { key: "name", title: "Request has its own name", why: "“New Request” says nothing in a list.", is_error: false, broken: |r| { let n = r.name.trim().to_lowercase(); n.is_empty() || n.starts_with("new request") || n.starts_with("untitled") } },
];

/// Fields a custom rule can look at.
pub const FIELDS: [(&str, &str); 5] = [("url", "Address"), ("name", "Name"), ("description", "Description"), ("header", "Header names"), ("body", "Body")];

/// Path without scheme, host, query and fragment.
fn path_of(url: &str) -> &str {
    let url = url.split(['?', '#']).next().unwrap_or_default();
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.find('/').map_or("", |i| &rest[i..])
}

/// Fixed parts of the path, without variables.
fn segments(url: &str) -> Vec<&str> {
    path_of(url).split('/').filter(|s| !s.is_empty() && !s.starts_with(':') && !s.contains("{{")).collect()
}

fn plain_http(r: &RequestDraft) -> bool {
    let url = r.url.trim().to_lowercase();
    let local = ["http://localhost", "http://127.", "http://[::1]", "http://0.0.0.0", "http://192.168.", "http://10."];
    (url.starts_with("http://") || url.starts_with("ws://")) && !local.iter().any(|l| url.starts_with(l)) && !url.starts_with("ws://localhost")
}

fn secret_in_url(r: &RequestDraft) -> bool {
    let query = r.url.split_once('?').map_or("", |(_, q)| q);
    let typed = |k: &str, v: &str| looks_like_secret_key(k) && !v.trim().is_empty();
    query.split('&').filter_map(|p| p.split_once('=')).any(|(k, v)| typed(k, v)) || r.params.iter().any(|p| p.enabled && typed(&p.key, &p.value))
}

fn fixed_host(r: &RequestDraft) -> bool {
    let url = r.url.trim();
    !url.is_empty() && !url.split(['?', '#']).next().unwrap_or_default().split_once("://").map_or(url, |(_, h)| h).split('/').next().unwrap_or_default().contains("{{")
}

fn verb_in_path(r: &RequestDraft) -> bool {
    static VERB: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(get|fetch|create|add|update|edit|delete|remove)([A-Z_-]|$)").expect("valid pattern"));
    segments(&r.url).iter().any(|s| VERB.is_match(s))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub rule: String,
    pub title: String,
    pub is_error: bool,
    pub collection: Uuid,
    pub request: Uuid,
    pub request_name: String,
}

/// Requests of a collection, folders included.
pub fn requests(col: &Collection) -> Vec<&RequestDraft> {
    fn walk<'a>(items: &'a [CollectionItem], out: &mut Vec<&'a RequestDraft>) {
        for item in items {
            match item {
                CollectionItem::Request(r) => out.push(r),
                CollectionItem::Folder(f) => walk(&f.items, out),
            }
        }
    }
    let mut out = Vec::new();
    walk(&col.items, &mut out);
    out
}

pub fn is_error(g: &Governance, rule: &Rule) -> bool {
    g.severity.get(rule.key).map_or(rule.is_error, |s| s == "error")
}

fn custom_breaks(rule: &CustomRule, pattern: &Regex, r: &RequestDraft) -> bool {
    let hit = match rule.field.as_str() {
        "name" => pattern.is_match(&r.name),
        "description" => pattern.is_match(&r.description),
        "header" => r.headers.iter().any(|h| h.enabled && pattern.is_match(&h.key)),
        "body" => pattern.is_match(&r.body),
        _ => pattern.is_match(&r.url),
    };
    hit != rule.required
}

pub fn check(col: &Collection, g: &Governance) -> Vec<Finding> {
    let custom: Vec<(&CustomRule, Regex)> = g.custom.iter().filter(|c| !c.pattern.is_empty()).filter_map(|c| Some((c, Regex::new(&c.pattern).ok()?))).collect();
    let mut out = Vec::new();
    for r in requests(col) {
        let mut add = |rule: &str, title: &str, is_error: bool| {
            out.push(Finding { rule: rule.into(), title: title.into(), is_error, collection: col.id, request: r.id, request_name: r.name.clone() });
        };
        for rule in RULES.iter().filter(|rule| !g.off.contains(rule.key) && (rule.broken)(r)) {
            add(rule.key, rule.title, is_error(g, rule));
        }
        for (rule, pattern) in &custom {
            if custom_breaks(rule, pattern, r) {
                add(&rule.name, &rule.name, true);
            }
        }
    }
    out
}

/// 100 when every rule holds for every request. Errors weigh twice. `None` without requests.
pub fn score(col: &Collection, g: &Governance) -> Option<u8> {
    let count = requests(col).len();
    let weight = |is_error: bool| if is_error { 2 } else { 1 };
    let per_request: usize = RULES.iter().filter(|r| !g.off.contains(r.key)).map(|r| weight(is_error(g, r))).sum::<usize>() + 2 * g.custom.iter().filter(|c| Regex::new(&c.pattern).is_ok() && !c.pattern.is_empty()).count();
    if count == 0 || per_request == 0 {
        return None;
    }
    let lost: usize = check(col, g).iter().map(|f| weight(f.is_error)).sum();
    Some((100 - (100 * lost / (count * per_request)).min(100)) as u8)
}

// ------------------------------------------------------------------ Secret scanner

/// Where a secret was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Request { collection: Uuid, id: Uuid },
    Collection(Uuid),
    Environment(Uuid),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Leak {
    /// Names the place, not the value, so it can be stored and shared.
    pub key: String,
    pub kind: String,
    pub place: Place,
    /// Collection and request, or environment.
    pub owner: String,
    pub field: String,
    pub value: String,
}

impl Leak {
    pub fn masked(&self) -> String {
        let chars: Vec<char> = self.value.chars().collect();
        if chars.len() < 12 {
            return "••••••".into();
        }
        let ends: String = chars[chars.len() - 2..].iter().collect();
        format!("{}••••••{ends}", chars[..4].iter().collect::<String>())
    }
}

static KNOWN: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    [
        ("Private key", r"-----BEGIN [A-Z ]*PRIVATE KEY-----"),
        ("AWS access key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
        ("GitHub token", r"\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{50,})\b"),
        ("GitLab token", r"\bglpat-[A-Za-z0-9_-]{20,}"),
        ("Slack token", r"\bxox[abprs]-[A-Za-z0-9-]{10,}"),
        ("Slack webhook", r"https://hooks\.slack\.com/services/[A-Za-z0-9/]{20,}"),
        ("Stripe key", r"\b[sr]k_live_[A-Za-z0-9]{16,}"),
        ("Google API key", r"\bAIza[0-9A-Za-z_-]{35}"),
        ("Anthropic key", r"\bsk-ant-[A-Za-z0-9_-]{20,}"),
        ("OpenAI key", r"\bsk-(?:proj-)?[A-Za-z0-9_-]{32,}"),
        ("npm token", r"\bnpm_[A-Za-z0-9]{36}\b"),
        ("SendGrid key", r"\bSG\.[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{20,}"),
        ("Postman key", r"\bPMAK-[a-f0-9]{24}-[a-f0-9]{34}\b"),
        ("PutMan Server key", r"\bputman_key_[A-Za-z0-9_-]{16,}"),
        ("JSON Web Token", r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}"),
    ]
    .into_iter()
    .map(|(name, p)| (name, Regex::new(p).expect("valid pattern")))
    .collect()
});

struct Scan<'a> {
    extra: Vec<(String, Regex)>,
    g: &'a Governance,
    out: Vec<Leak>,
}

impl Scan<'_> {
    fn text(&mut self, place: Place, owner: &str, field: &str, text: &str) {
        if text.len() < 8 {
            return;
        }
        let mut hits: Vec<(String, String)> = Vec::new();
        let known = KNOWN.iter().map(|(n, r)| (n.to_string(), r));
        for (kind, pattern) in known.chain(self.extra.iter().map(|(n, r)| (n.clone(), r))) {
            for m in pattern.find_iter(text) {
                // "sk-ant-…" also looks like an OpenAI key.
                if !hits.iter().any(|(_, v)| v.contains(m.as_str())) {
                    hits.push((kind.clone(), m.as_str().to_string()));
                }
            }
        }
        for (kind, value) in hits {
            self.add(place, owner, field, kind, value);
        }
    }

    fn add(&mut self, place: Place, owner: &str, field: &str, kind: String, value: String) {
        let id = match place {
            Place::Request { id, .. } | Place::Collection(id) | Place::Environment(id) => id,
        };
        let key = format!("{id}/{field}/{kind}");
        if !self.g.ignored.contains(&key) && !self.out.iter().any(|l| l.key == key && l.value == value) {
            self.out.push(Leak { key, kind, place, owner: owner.into(), field: field.into(), value });
        }
    }

    /// A value whose name says that it is a secret, or that holds a known kind of secret.
    fn pair(&mut self, place: Place, owner: &str, group: &str, key: &str, value: &str) {
        let field = format!("{group} “{key}”");
        let before = self.out.len();
        self.text(place, owner, &field, value);
        let bare = value.trim().trim_start_matches("Bearer ").trim_start_matches("Basic ").trim();
        let named = looks_like_secret_key(key) || key.eq_ignore_ascii_case("authorization");
        // "token_url" and "true" are no secrets, and a variable gives nothing away.
        let public = key.to_lowercase().ends_with("url") || key.to_lowercase().ends_with("_type");
        if self.out.len() == before && named && !public && bare.len() >= 6 && !bare.contains("{{") && !bare.contains("http") {
            self.add(place, owner, &field, "Password or token".into(), bare.to_string());
        }
    }

    fn pairs(&mut self, place: Place, owner: &str, group: &str, list: &[KeyValue]) {
        for kv in list {
            self.pair(place, owner, group, &kv.key, &kv.value);
        }
    }

    fn auth(&mut self, place: Place, owner: &str, auth: &super::AuthConfig) {
        for name in ["token", "password", "accessToken", "clientSecret", "secretKey", "authKey", "consumerSecret", "tokenSecret", "secret", "value"] {
            let value = super::auth_fields::get(auth, name);
            if value.trim().len() >= 6 && !value.contains("{{") {
                let kind = KNOWN.iter().find(|(_, r)| r.is_match(&value)).map_or("Password or token", |(n, _)| n);
                self.add(place, owner, "Authorization", kind.into(), value.trim().to_string());
            }
        }
    }

    fn request(&mut self, col: &Collection, r: &RequestDraft) {
        let place = Place::Request { collection: col.id, id: r.id };
        let owner = format!("{} / {}", col.name, r.name);
        self.text(place, &owner, "Address", &r.url);
        self.pairs(place, &owner, "Header", &r.headers);
        self.pairs(place, &owner, "Parameter", &r.params);
        self.pairs(place, &owner, "Form field", &r.body_urlencoded);
        for f in r.body_formdata.iter().filter(|f| !f.is_file) {
            self.pair(place, &owner, "Form field", &f.key, &f.value);
        }
        self.text(place, &owner, "Body", &r.body);
        self.text(place, &owner, "Pre-request script", &r.pre_request_script);
        self.text(place, &owner, "Test script", &r.test_script);
        self.text(place, &owner, "Description", &r.description);
        self.auth(place, &owner, &r.auth);
        for e in &r.examples {
            self.text(place, &owner, &format!("Example “{}”", e.name), &e.body);
        }
    }
}

/// Secrets written in clear text. The current value of an environment variable never leaves this
/// computer, so only the shared one counts.
pub fn scan(collections: &[Collection], environments: &[Environment], g: &Governance) -> Vec<Leak> {
    let extra = g.secret_patterns.iter().filter(|c| !c.pattern.is_empty()).filter_map(|c| Some((c.name.clone(), Regex::new(&c.pattern).ok()?))).collect();
    let mut s = Scan { extra, g, out: Vec::new() };
    for col in collections {
        let place = Place::Collection(col.id);
        s.pairs(place, &col.name, "Variable", &col.variables);
        s.auth(place, &col.name, &col.auth);
        s.text(place, &col.name, "Pre-request script", &col.pre_request_script);
        s.text(place, &col.name, "Test script", &col.test_script);
        s.text(place, &col.name, "Description", &col.description);
        for r in requests(col) {
            s.request(col, r);
        }
    }
    for env in environments {
        for v in &env.values {
            s.pair(Place::Environment(env.id), &env.name, "Variable", &v.key, &v.initial_value);
        }
    }
    s.out
}

/// Replaces a text everywhere in a value: used to put `{{vault:…}}` in place of a secret.
pub fn replace_everywhere<T: serde::Serialize + serde::de::DeserializeOwned>(value: &T, from: &str, to: &str) -> Option<T> {
    fn walk(v: &mut serde_json::Value, from: &str, to: &str) {
        match v {
            serde_json::Value::String(s) if s.contains(from) => *s = s.replace(from, to),
            serde_json::Value::Array(a) => a.iter_mut().for_each(|x| walk(x, from, to)),
            serde_json::Value::Object(o) => o.values_mut().for_each(|x| walk(x, from, to)),
            _ => {}
        }
    }
    let mut json = serde_json::to_value(value).ok()?;
    walk(&mut json, from, to);
    serde_json::from_value(json).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(url: &str) -> Collection {
        let mut c = Collection::new("Shop");
        c.items.push(CollectionItem::Request(RequestDraft { name: "Orders".into(), url: url.into(), ..Default::default() }));
        c
    }

    fn broken(url: &str) -> Vec<String> {
        check(&with(url), &Governance::default()).into_iter().map(|f| f.rule).collect()
    }

    #[test]
    fn rules_look_at_the_address() {
        let bad = broken("http://api.shop.com/getOrders/?api_key=1");
        for rule in ["https", "secret-in-url", "host-variable", "path-verbs", "path-case", "trailing-slash"] {
            assert!(bad.contains(&rule.to_string()), "{rule}");
        }
        let good = broken("{{host}}/orders/:id/{{Part}}?limit=1");
        for rule in ["https", "secret-in-url", "host-variable", "path-verbs", "path-case", "trailing-slash"] {
            assert!(!good.contains(&rule.to_string()), "{rule}");
        }
        assert!(!broken("https://x.com/addresses").contains(&"path-verbs".to_string()));
    }

    #[test]
    fn switched_off_rules_and_custom_ones_change_the_score() {
        let col = with("{{host}}/orders");
        let mut g = Governance::default();
        let before = score(&col, &g).unwrap();
        g.off.extend(["description", "example", "tests"].map(String::from));
        assert_eq!(score(&col, &g), Some(100));
        assert!(before < 100);
        g.custom.push(CustomRule { name: "Version".into(), field: "url".into(), pattern: "/v[0-9]+/".into(), required: true });
        assert_eq!(check(&col, &g).len(), 1);
        assert_eq!(score(&Collection::new("Empty"), &g), None);
    }

    #[test]
    fn secrets_are_found_and_variables_are_not() {
        let mut col = with("{{host}}/orders");
        if let CollectionItem::Request(r) = &mut col.items[0] {
            r.headers = vec![KeyValue::new("Authorization", "Bearer {{token}}"), KeyValue::new("X-Api-Key", "{{key}}")];
            r.body = "{\"k\":\"AKIAABCDEFGHIJKLMNOP\"}".into();
        }
        col.variables = vec![KeyValue::new("db_password", "hunter2hunter2"), KeyValue::new("token_url", "https://x.com")];
        let g = Governance::default();
        let found = scan(&[col.clone()], &[], &g);
        let kinds: Vec<&str> = found.iter().map(|l| l.kind.as_str()).collect();
        assert_eq!(kinds, ["Password or token", "AWS access key"]);
        assert!(!found[1].masked().contains("EFGHIJ"));
        let g = Governance { ignored: found.iter().map(|l| l.key.clone()).collect(), ..g };
        assert!(scan(&[col.clone()], &[], &g).is_empty());
        let fixed = replace_everywhere(&col, "hunter2hunter2", "{{vault:db}}").unwrap();
        assert_eq!(fixed.variables[0].value, "{{vault:db}}");
    }
}
