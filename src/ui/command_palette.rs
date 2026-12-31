use std::collections::{HashMap, HashSet};

use dioxus::prelude::*;
use uuid::Uuid;

use crate::core::{
    Collection, CollectionItem, HttpMethod, RequestDraft, RequestProtocol,
    ThemeSelection, UiTheme,
};
use crate::ui::workbench::cloud::switch_to_env;
use crate::ui::workbench::method_class;
use crate::ui::workbench::state::WorkbenchState;
use crate::ui::ModalShell;

#[derive(Clone, Debug, PartialEq)]
pub enum PaletteAction {
    SendRequest,
    SaveRequest,
    NewTab,
    OpenRunner,
    OpenSchedules,
    ToggleConsole,
    ToggleZenMode,
    ToggleLayout,
    OpenVariables,
    OpenVariablesDiff,
    OpenSettings,
    OpenWhatsNew,
    OpenCookies,
    OpenPerformance,
    OpenTrash,
    OpenSnippets,
    SwitchTheme(UiTheme),
    SwitchCustomTheme(String),
    ImportVsCodeTheme,
    SelectEnvironment(Option<Uuid>),
    OpenRequest {
        collection_id: Uuid,
        request_id: Uuid,
    },
    /// Collection, example, environment or workspace item.
    OpenPage(Uuid),
    OpenTool(crate::ui::workbench::items::Tool),
    OpenHistory(Uuid),
    /// Switches the workspace, then opens the request or page.
    Elsewhere { workspace: String, open: Option<(Uuid, bool)> },
}

/// What the results are limited to.
const SCOPES: [(&str, &str); 9] = [
    ("", "All"),
    ("Request", "Requests"),
    ("Collection", "Collections"),
    ("Example", "Examples"),
    ("Environment", "Environments"),
    ("Item", "Items"),
    ("History", "History"),
    ("Workspace", "Workspaces"),
    ("Action", "Commands"),
];

/// Part of the results an entry belongs to.
fn scope_of(category: &str) -> &str {
    match category {
        "Folder" => "Collection",
        "Variable" => "Environment",
        "Theme" => "Action",
        "Request" | "Collection" | "Example" | "Environment" | "History" | "Workspace" | "Action" => category,
        _ => "Item",
    }
}

/// Results of each kind shown before "Show all".
const FEW: usize = 6;

/// Best kind first; inside each, the order they came in. Gives the count of each kind.
fn grouped(all: Vec<PaletteEntry>, few: bool) -> (Vec<PaletteEntry>, Vec<(&'static str, usize)>) {
    let mut groups: Vec<(&'static str, Vec<PaletteEntry>)> = Vec::new();
    for e in all {
        let scope = SCOPES.iter().find(|s| s.0 == scope_of(e.category)).map_or("Item", |s| s.0);
        match groups.iter_mut().find(|g| g.0 == scope) {
            Some(g) => g.1.push(e),
            None => groups.push((scope, vec![e])),
        }
    }
    let counts = groups.iter().map(|g| (g.0, g.1.len())).collect();
    let list = groups.into_iter().flat_map(|(_, g)| g.into_iter().take(if few { FEW } else { 100 })).collect();
    (list, counts)
}

/// Collections, folders and examples, with where each is.
fn collect_places(cols: &[Collection], out: &mut Vec<PaletteEntry>) {
    fn walk(items: &[CollectionItem], path: &str, col: Uuid, out: &mut Vec<PaletteEntry>) {
        for item in items {
            match item {
                CollectionItem::Folder(f) => {
                    out.push(entry("Folder", &f.name, path.to_string(), PaletteAction::OpenPage(col)));
                    walk(&f.items, &format!("{path} / {}", f.name), col, out);
                }
                CollectionItem::Request(r) => out.extend(r.examples.iter().map(|e| entry("Example", &e.name, format!("{path} / {}", r.name), PaletteAction::OpenPage(e.id)))),
            }
        }
    }
    for c in cols {
        out.push(entry("Collection", &c.name, format!("{} requests", c.request_count()), PaletteAction::OpenPage(c.id)));
        walk(&c.items, &c.name, c.id, out);
    }
}

fn entry(category: &'static str, title: &str, subtitle: String, action: PaletteAction) -> PaletteEntry {
    PaletteEntry { category, title: title.to_string(), subtitle, shortcut: None, badge: None, action }
}

/// Workspaces besides the open one: id (empty for the local one), name and folder.
fn other_workspaces(st: &WorkbenchState) -> Vec<(String, String, std::path::PathBuf)> {
    let settings = st.app_settings.peek();
    let cs = &settings.cloud_sync;
    let mut all = Vec::new();
    if cs.is_server_workspace() {
        all.push((String::new(), "Local workspace".to_string(), std::path::PathBuf::from(&cs.local_root)));
    }
    let base = crate::storage::JsonStore::open_default().map(|s| s.root().join("workspaces")).unwrap_or_default();
    for w in st.server_account.peek().iter().flat_map(|a| &a.workspaces).filter(|w| !cs.is_server_workspace() || w.id != cs.server_id) {
        all.push((w.id.clone(), w.name.clone(), base.join(&w.id)));
    }
    all
}

/// Requests and collections of workspaces that are on this computer.
fn read_elsewhere(places: Vec<(String, String, std::path::PathBuf)>) -> Vec<PaletteEntry> {
    let mut out = Vec::new();
    for (id, name, root) in places.into_iter().filter(|p| p.2.join("snapshot.json").is_file()) {
        let Some(snap) = crate::storage::JsonStore::open(&root).ok().and_then(|s| s.load().ok()) else { continue };
        let go = |open| PaletteAction::Elsewhere { workspace: id.clone(), open: Some(open) };
        out.extend(snap.collections.iter().map(|c| entry("Collection", &c.name, name.clone(), go((c.id, false)))));
        for (_, path, rid, title, url, method, proto, _) in collect_requests(&snap.collections) {
            let badge = if proto == RequestProtocol::Http { (method.as_str(), method_class(method)) } else { (proto.badge_label(), proto.badge_class()) };
            out.push(PaletteEntry { badge: Some(badge), ..entry("Request", &title, format!("{name} / {path} · {url}"), go((rid, true))) });
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaletteEntry {
    pub category: &'static str,
    pub title: String,
    pub subtitle: String,
    pub shortcut: Option<&'static str>,
    pub badge: Option<(&'static str, &'static str)>,
    pub action: PaletteAction,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RequestSearchMeta {
    pub method: &'static str,
    pub protocol: &'static str,
    pub description: String,
    pub fields: String,
}

fn extract_request_fields(r: &RequestDraft) -> String {
    let mut keys: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push_key = |k: &str| {
        let trimmed = k.trim();
        if trimmed.is_empty() || keys.len() >= 48 {
            return;
        }
        let lower = trimmed.to_lowercase();
        if seen.insert(lower.clone()) {
            keys.push(lower);
        }
    };

    for kv in r.params.iter().chain(r.path_params.iter()).chain(r.headers.iter()) {
        push_key(&kv.key);
    }

    let body_trimmed = r.body.trim();
    if body_trimmed.len() <= 32_768
        && (body_trimmed.starts_with('{') || body_trimmed.starts_with('['))
    {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(body_trimmed) {
            fn walk_json(v: &serde_json::Value, depth: usize, push: &mut impl FnMut(&str)) {
                if depth > 4 {
                    return;
                }
                match v {
                    serde_json::Value::Object(map) => {
                        for (k, child) in map {
                            push(k);
                            walk_json(child, depth + 1, push);
                        }
                    }
                    serde_json::Value::Array(arr) => {
                        for item in arr.iter().take(4) {
                            walk_json(item, depth + 1, push);
                        }
                    }
                    _ => {}
                }
            }
            walk_json(&val, 0, &mut push_key);
        }
    }

    keys.join(" ")
}

fn is_nl_stop_word(w: &str) -> bool {
    matches!(
        w,
        "a" | "an"
            | "the"
            | "me"
            | "my"
            | "to"
            | "for"
            | "of"
            | "in"
            | "on"
            | "at"
            | "by"
            | "with"
            | "from"
            | "that"
            | "which"
            | "who"
            | "where"
            | "what"
            | "how"
            | "find"
            | "show"
            | "give"
            | "open"
            | "endpoint"
            | "endpoints"
            | "request"
            | "requests"
            | "api"
            | "apis"
            | "route"
            | "routes"
            | "url"
            | "call"
            | "calls"
            | "sends"
            | "send"
            | "does"
            | "is"
            | "are"
            | "do"
            | "please"
            | "all"
            | "any"
    )
}

fn synonyms_for(tok: &str) -> &'static [&'static str] {
    match tok {
        "auth" | "authn" | "authz" => &["login", "signin", "token", "oauth", "jwt", "session", "bearer"],
        "login" | "signin" => &["auth", "token", "session", "password", "otp"],
        "otp" | "2fa" | "mfa" => &["verify", "code", "sms", "pin", "token", "auth"],
        "user" | "users" | "account" => &["profile", "member", "me", "auth"],
        "pay" | "payment" | "billing" => &["checkout", "invoice", "charge", "card", "stripe", "subscription"],
        "msg" | "message" | "chat" => &["sms", "notify", "notification", "mail", "email", "room"],
        "pwd" | "password" => &["reset", "forgot", "change", "auth", "login"],
        "health" | "ping" | "status" => &["ready", "live", "version", "heartbeat"],
        "err" | "error" => &["fail", "blocked", "invalid", "report"],
        "file" | "upload" => &["media", "attachment", "image", "doc", "multipart"],
        "page" | "pagination" => &["limit", "offset", "cursor", "next"],
        _ => &[],
    }
}

fn intent_boost(raw_tokens: &[&str], meta: &RequestSearchMeta) -> i32 {
    let mut boost = 0;
    for &t in raw_tokens {
        match t {
            "create" | "add" | "new" | "send" | "sends" | "submit" | "post" | "register"
            | "signup" | "login" | "signin" | "verify" | "upload"
                if meta.method == "post" =>
            {
                boost = boost.max(35);
            }
            "get" | "fetch" | "list" | "read" | "show" | "find" | "search" | "check"
            | "view" | "all"
                if meta.method == "get" =>
            {
                boost = boost.max(30);
            }
            "update" | "edit" | "modify" | "replace" | "put" if meta.method == "put" => {
                boost = boost.max(35);
            }
            "patch" | "partial" if meta.method == "patch" => {
                boost = boost.max(35);
            }
            "delete" | "remove" | "destroy" | "revoke" | "cancel" | "drop"
                if meta.method == "delete" =>
            {
                boost = boost.max(35);
            }
            "websocket" | "ws" | "socket" | "realtime" | "frame"
                if meta.protocol == "ws" || meta.protocol == "socket.io" =>
            {
                boost = boost.max(45);
            }
            "graphql" | "gql" | "query" | "mutation" | "subscription"
                if meta.protocol == "graphql" || meta.protocol == "graphql-ws" =>
            {
                boost = boost.max(45);
            }
            "grpc" | "proto" | "protobuf" if meta.protocol == "grpc" => {
                boost = boost.max(45);
            }
            "sse" | "eventsource" | "stream" if meta.protocol == "sse" => {
                boost = boost.max(45);
            }
            "mqtt" | "broker" | "topic" | "publish" | "subscribe" if meta.protocol == "mqtt" => {
                boost = boost.max(45);
            }
            _ => {}
        }
    }
    boost
}

fn score_token_in_text(
    tok: &str,
    hay_lower: &str,
    base_weight: i32,
    allow_fuzzy: bool,
) -> Option<i32> {
    if hay_lower.is_empty() {
        return None;
    }
    if hay_lower.split(|c: char| !c.is_alphanumeric()).any(|w| w == tok) {
        return Some(base_weight + 35);
    }
    if hay_lower.contains(tok) {
        return Some(base_weight + 15);
    }
    if allow_fuzzy && tok.len() >= 4 {
        if let Some(fs) = fuzzy_score(tok, hay_lower) {
            return Some(base_weight + (fs / 6).min(15));
        }
    }
    None
}

/// Pure-Rust local natural-language & multi-field search for `Request` entries.
/// Strips stop words, applies verb->method/protocol boosts, expands common API synonyms,
/// and scores across title, URL, folder path, query/path/header/JSON-body keys, and description.
pub fn score_natural_request_query(
    query: &str,
    title: &str,
    folder_path: &str,
    url: &str,
    meta: &RequestSearchMeta,
) -> Option<i32> {
    let q_lower = query.to_lowercase();
    let raw_tokens: Vec<&str> = q_lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    if raw_tokens.is_empty() {
        return None;
    }

    let mut core: Vec<&str> = raw_tokens
        .iter()
        .copied()
        .filter(|t| !is_nl_stop_word(t))
        .collect();
    if core.is_empty() {
        core = raw_tokens.clone();
    }

    let title_l = title.to_lowercase();
    let url_l = url.to_lowercase();
    let folder_l = folder_path.to_lowercase();

    let score_single = |tok: &str, allow_fuzzy: bool| -> Option<i32> {
        let mut best: Option<i32> = None;
        let mut consider = |s: Option<i32>| {
            if let Some(v) = s {
                best = Some(best.map_or(v, |b| b.max(v)));
            }
        };
        consider(score_token_in_text(tok, &title_l, 60, allow_fuzzy));
        consider(score_token_in_text(tok, &url_l, 45, allow_fuzzy));
        consider(score_token_in_text(tok, &folder_l, 35, allow_fuzzy));
        consider(score_token_in_text(tok, &meta.fields, 30, false));
        consider(score_token_in_text(tok, &meta.description, 22, false));
        consider(score_token_in_text(tok, meta.method, 25, false));
        consider(score_token_in_text(tok, meta.protocol, 25, false));
        best
    };

    let mut total = 0i32;
    for &tok in &core {
        if let Some(s) = score_single(tok, true) {
            total += s;
        } else {
            let mut syn_best: Option<i32> = None;
            for &syn in synonyms_for(tok) {
                if let Some(ss) = score_single(syn, false) {
                    let discounted = (ss * 2) / 3;
                    syn_best = Some(syn_best.map_or(discounted, |b| b.max(discounted)));
                }
            }
            total += syn_best?;
        }
    }

    Some(total + intent_boost(&raw_tokens, meta))
}

/// Score a `Request` entry against a slash-separated path query (e.g. `hakki/admin/login`).
/// Matches query segments in order against `collection / folder / ... / request_name`,
/// preferring exact/prefix segment matches, matching the final segment to `req_name`,
/// and fewer skipped intermediate folders. Falls back to URL matching.
pub fn score_request_path(
    query: &str,
    folder_path: &str,
    req_name: &str,
    req_url: &str,
) -> Option<i32> {
    let q_segs: Vec<&str> = query
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if q_segs.is_empty() {
        return Some(0);
    }

    let mut p_segs: Vec<&str> = folder_path
        .split(" / ")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let req_trimmed = req_name.trim();
    if !req_trimmed.is_empty() {
        p_segs.push(req_trimmed);
    }

    fn seg_score(q: &str, p: &str) -> Option<i32> {
        let base = fuzzy_score(q, p)?;
        let ql = q.to_lowercase();
        let pl = p.to_lowercase();
        let bonus = if ql == pl {
            60
        } else if pl.starts_with(&ql) {
            30
        } else {
            0
        };
        Some(base + bonus)
    }

    fn best_subseq(
        qi: usize,
        pi: usize,
        q_segs: &[&str],
        p_segs: &[&str],
    ) -> Option<i32> {
        if qi == q_segs.len() {
            return Some(0);
        }
        if pi == p_segs.len() || q_segs.len() - qi > p_segs.len() - pi {
            return None;
        }
        let mut best: Option<i32> = None;
        for j in pi..=(p_segs.len() - (q_segs.len() - qi)) {
            if let Some(s) = seg_score(q_segs[qi], p_segs[j]) {
                if let Some(rest) = best_subseq(qi + 1, j + 1, q_segs, p_segs) {
                    let skipped = if qi == 0 { 0 } else { ((j - pi) as i32) * 6 };
                    let req_bonus = if qi + 1 == q_segs.len() && j + 1 == p_segs.len() {
                        120
                    } else {
                        0
                    };
                    let total = s + rest + req_bonus - skipped;
                    best = Some(best.map_or(total, |b| b.max(total)));
                }
            }
        }
        best
    }

    if let Some(path_score) = best_subseq(0, 0, &q_segs, &p_segs) {
        return Some(path_score + 100);
    }

    if !req_url.is_empty() {
        if let Some(us) = fuzzy_score(query.trim(), req_url) {
            return Some(us - 40);
        }
    }
    None
}

/// Fast subsequence fuzzy matcher with zero-allocation ASCII fast path.
/// Returns `Some(score)` when every char of `query` appears in `hay` in order (case-insensitive).
/// Higher scores indicate tighter, earlier, or word-boundary matches.
pub fn fuzzy_score(query: &str, hay: &str) -> Option<i32> {
    let q_trimmed = query.trim();
    if q_trimmed.is_empty() {
        return Some(0);
    }

    // Zero-allocation fast path for ASCII (majority of commands & requests)
    if q_trimmed.is_ascii() && hay.is_ascii() {
        return fuzzy_score_ascii(q_trimmed.as_bytes(), hay.as_bytes());
    }

    fuzzy_score_unicode(q_trimmed, hay)
}

fn fuzzy_score_ascii(q: &[u8], h: &[u8]) -> Option<i32> {
    if q.is_empty() {
        return Some(0);
    }
    if h.len() < q.len() {
        return None;
    }

    let mut score = 0i32;
    let mut qi = 0usize;
    let mut prev_match_idx: Option<usize> = None;

    for (hi, &hb) in h.iter().enumerate() {
        let hc = hb.to_ascii_lowercase();
        let qc = q[qi].to_ascii_lowercase();
        if hc == qc {
            let mut char_score = 10;
            if hi == 0 {
                char_score += 25;
            } else {
                let prev = h[hi - 1];
                if !prev.is_ascii_alphanumeric() {
                    char_score += 18;
                } else if prev.is_ascii_lowercase() && hb.is_ascii_uppercase() {
                    char_score += 14;
                }
            }

            if let Some(prev_idx) = prev_match_idx {
                if hi == prev_idx + 1 {
                    char_score += 20;
                } else {
                    let gap = (hi - prev_idx - 1) as i32;
                    char_score -= gap.min(8);
                }
            } else {
                char_score -= (hi as i32).min(15);
            }

            score += char_score;
            prev_match_idx = Some(hi);
            qi += 1;
            if qi == q.len() {
                return Some(score);
            }
        }
    }

    None
}

fn fuzzy_score_unicode(query: &str, hay: &str) -> Option<i32> {
    let q_chars: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
    let h_chars: Vec<char> = hay.chars().collect();
    let h_lower: Vec<char> = hay.chars().flat_map(|c| c.to_lowercase()).collect();

    if q_chars.is_empty() {
        return Some(0);
    }
    if h_lower.len() < q_chars.len() {
        return None;
    }

    let mut score: i32 = 0;
    let mut qi = 0usize;
    let mut prev_match_idx: Option<usize> = None;

    for (hi, &hc) in h_lower.iter().enumerate() {
        if qi < q_chars.len() && hc == q_chars[qi] {
            let mut char_score = 10;

            if hi == 0 {
                char_score += 25;
            } else {
                let prev = h_chars.get(hi - 1).copied().unwrap_or(' ');
                if !prev.is_alphanumeric() {
                    char_score += 18;
                } else if prev.is_lowercase()
                    && h_chars.get(hi).map(|c| c.is_uppercase()).unwrap_or(false)
                {
                    char_score += 14;
                }
            }

            if let Some(prev_idx) = prev_match_idx {
                if hi == prev_idx + 1 {
                    char_score += 20;
                } else {
                    let gap = (hi - prev_idx - 1) as i32;
                    char_score -= gap.min(8);
                }
            } else {
                char_score -= (hi as i32).min(15);
            }

            score += char_score;
            prev_match_idx = Some(hi);
            qi += 1;
        }
    }

    if qi == q_chars.len() {
        Some(score)
    } else {
        None
    }
}

/// O(N) single-pass request collection without cloning RequestDraft bodies.
type CollectedRequest = (
    Uuid,
    String,
    Uuid,
    String,
    String,
    HttpMethod,
    RequestProtocol,
    RequestSearchMeta,
);

fn collect_requests(cols: &[Collection]) -> Vec<CollectedRequest> {
    fn walk_items(
        col_id: Uuid,
        col_name: &str,
        items: &[CollectionItem],
        cur_folder: &str,
        out: &mut Vec<CollectedRequest>,
    ) {
        for item in items {
            match item {
                CollectionItem::Request(r) => {
                    let path = if cur_folder.is_empty() {
                        col_name.to_string()
                    } else {
                        format!("{col_name} / {cur_folder}")
                    };
                    let method_str: &'static str = match r.method {
                        HttpMethod::Get => "get",
                        HttpMethod::Post => "post",
                        HttpMethod::Put => "put",
                        HttpMethod::Patch => "patch",
                        HttpMethod::Delete => "delete",
                        HttpMethod::Head => "head",
                        HttpMethod::Options => "options",
                    };
                    let proto_str: &'static str = match r.protocol {
                        RequestProtocol::Http => "http",
                        RequestProtocol::WebSocket => "ws",
                        RequestProtocol::GraphqlWs => "graphql-ws",
                        RequestProtocol::Grpc => "grpc",
                        RequestProtocol::Sse => "sse",
                        RequestProtocol::Mqtt => "mqtt",
                        RequestProtocol::SocketIo => "socket.io",
                        RequestProtocol::Mcp => "mcp",
                    };
                    let desc_cap: String = r.description.chars().take(512).collect();
                    let meta = RequestSearchMeta {
                        method: method_str,
                        protocol: proto_str,
                        description: desc_cap.to_lowercase(),
                        fields: extract_request_fields(r),
                    };
                    out.push((
                        col_id,
                        path,
                        r.id,
                        r.name.clone(),
                        r.url.clone(),
                        r.method,
                        r.protocol,
                        meta,
                    ));
                }
                CollectionItem::Folder(f) => {
                    let next = if cur_folder.is_empty() {
                        f.name.clone()
                    } else {
                        format!("{cur_folder} / {}", f.name)
                    };
                    walk_items(col_id, col_name, &f.items, &next, out);
                }
            }
        }
    }

    let mut out = Vec::new();
    for col in cols {
        walk_items(col.id, &col.name, &col.items, "", &mut out);
    }
    out
}

fn build_entries(st: &WorkbenchState) -> (Vec<PaletteEntry>, HashMap<Uuid, RequestSearchMeta>) {
    // 1. Core Actions
    let mut entries = vec![
        PaletteEntry {
            category: "Action",
            title: "Send Request".into(),
            subtitle: "Execute active request in builder".into(),
            shortcut: Some("⌘↵"),
            badge: None,
            action: PaletteAction::SendRequest,
        },
        PaletteEntry {
            category: "Action",
            title: "Save Request to Collection".into(),
            subtitle: "Persist current request draft".into(),
            shortcut: Some("⌘S"),
            badge: None,
            action: PaletteAction::SaveRequest,
        },
        PaletteEntry {
            category: "Action",
            title: "New Request Tab".into(),
            subtitle: "Open a blank request tab".into(),
            shortcut: Some("⌘T"),
            badge: None,
            action: PaletteAction::NewTab,
        },
        PaletteEntry {
            category: "Action",
            title: "Open Collection Runner".into(),
            subtitle: "Run collection sequence with iterations & data".into(),
            shortcut: None,
            badge: None,
            action: PaletteAction::OpenRunner,
        },
        PaletteEntry {
            category: "Action",
            title: "Open Scheduled Runs".into(),
            subtitle: "Collections that run on a timer, and their results".into(),
            shortcut: None,
            badge: None,
            action: PaletteAction::OpenSchedules,
        },
        PaletteEntry {
            category: "Action",
            title: "Toggle Console".into(),
            subtitle: "Show or hide bottom execution console".into(),
            shortcut: None,
            badge: None,
            action: PaletteAction::ToggleConsole,
        },
        PaletteEntry {
            category: "Action",
            title: "Toggle Zen Mode".into(),
            subtitle: "Hide top bar and sidebar for distraction-free focus".into(),
            shortcut: Some("⌘⇧\\"),
            badge: None,
            action: PaletteAction::ToggleZenMode,
        },
        PaletteEntry {
            category: "Action",
            title: "Toggle Request/Response Layout (Top/Bottom ↔ Side-by-Side)".into(),
            subtitle: "Switch split orientation between stacked and side-by-side".into(),
            shortcut: Some("⌘⇧L"),
            badge: None,
            action: PaletteAction::ToggleLayout,
        },
        PaletteEntry {
            category: "Action",
            title: "Manage Environments & Variables".into(),
            subtitle: "Edit environment, collection, global, and vault variables".into(),
            shortcut: None,
            badge: None,
            action: PaletteAction::OpenVariables,
        },
        PaletteEntry {
            category: "Action",
            title: "Compare Environments (Diff & Drift)".into(),
            subtitle: "Side-by-side variable comparison, drift inspection, and 1-click sync".into(),
            shortcut: None,
            badge: None,
            action: PaletteAction::OpenVariablesDiff,
        },
        PaletteEntry {
            category: "Action",
            title: "Open Settings & Preferences".into(),
            subtitle: "Configure theme, layout, timeouts, proxy, certificates, and cloud sync".into(),
            shortcut: None,
            badge: None,
            action: PaletteAction::OpenSettings,
        },
        PaletteEntry {
            category: "Action",
            title: "Generate Code Snippet".into(),
            subtitle: "Export current request to cURL, Rust, Python, JS, Go…".into(),
            shortcut: None,
            badge: None,
            action: PaletteAction::OpenSnippets,
        },
        PaletteEntry {
            category: "Action",
            title: "What's New / Release Notes".into(),
            subtitle: "View recent updates, new features, and release changelog".into(),
            shortcut: None,
            badge: None,
            action: PaletteAction::OpenWhatsNew,
        },
        PaletteEntry {
            category: "Action",
            title: "Open Cookie Jar".into(),
            subtitle: "Inspect or clear stored HTTP cookies".into(),
            shortcut: None,
            badge: None,
            action: PaletteAction::OpenCookies,
        },
        PaletteEntry {
            category: "Action",
            title: "Open Performance / Load Tester".into(),
            subtitle: "Benchmark endpoint latency & throughput with virtual users".into(),
            shortcut: None,
            badge: None,
            action: PaletteAction::OpenPerformance,
        },
        PaletteEntry {
            category: "Action",
            title: "Open Trash".into(),
            subtitle: "Restore or permanently purge deleted collections".into(),
            shortcut: None,
            badge: None,
            action: PaletteAction::OpenTrash,
        },
    ];

    // 2. Requests across all collections
    let mut req_meta: HashMap<Uuid, RequestSearchMeta> = HashMap::new();
    for (col_id, folder_path, req_id, req_name, req_url, req_method, req_proto, meta) in
        collect_requests(&(st.collections)())
    {
        req_meta.insert(req_id, meta);
        let subtitle = if req_url.is_empty() {
            folder_path
        } else {
            format!("{folder_path} · {req_url}")
        };
        let (badge_label, badge_cls) = if req_proto != RequestProtocol::Http {
            (req_proto.badge_label(), req_proto.badge_class())
        } else {
            (req_method.as_str(), method_class(req_method))
        };
        entries.push(PaletteEntry {
            category: "Request",
            title: req_name,
            subtitle,
            shortcut: None,
            badge: Some((badge_label, badge_cls)),
            action: PaletteAction::OpenRequest {
                collection_id: col_id,
                request_id: req_id,
            },
        });
    }

    // 3. Environments
    let active_env = (st.active_env_id)();
    for env in (st.environments)() {
        let is_active = active_env == Some(env.id);
        entries.push(PaletteEntry {
            category: "Environment",
            title: format!("Switch Environment: {}", env.name),
            subtitle: if is_active {
                format!("Active · {} variable(s)", env.values.len())
            } else {
                format!("{} variable(s)", env.values.len())
            },
            shortcut: None,
            badge: None,
            action: PaletteAction::SelectEnvironment(Some(env.id)),
        });
    }
    if active_env.is_some() {
        entries.push(PaletteEntry {
            category: "Environment",
            title: "Clear Active Environment (No Environment)".into(),
            subtitle: "Deactivate environment variables".into(),
            shortcut: None,
            badge: None,
            action: PaletteAction::SelectEnvironment(None),
        });
    }

    for env in (st.environments)() {
        entries.push(entry("Environment", &env.name, format!("{} variables", env.values.len()), PaletteAction::OpenPage(env.id)));
    }
    collect_places(&st.collections.peek(), &mut entries);
    for i in st.items.peek().iter() {
        let Some(kind) = i.kind() else { continue };
        entries.push(entry(kind.label(), &i.name, if i.owner.is_empty() { kind.label().to_string() } else { format!("{} by {}", kind.label(), i.owner) }, PaletteAction::OpenPage(i.id)));
    }
    entries.extend(crate::ui::workbench::items::Tool::ALL.into_iter().map(|t| entry("Action", t.title(), "Open page".into(), PaletteAction::OpenTool(t))));
    for h in st.history.peek().iter().take(300) {
        let when = h.at.with_timezone(&chrono::Local).format("%b %-d, %H:%M");
        let status = h.status.map_or("no response".to_string(), |s| s.to_string());
        entries.push(PaletteEntry { badge: Some((h.method.as_str(), method_class(h.method))), ..entry("History", &h.url, format!("{when} · {status}"), PaletteAction::OpenHistory(h.id)) });
    }
    entries.extend(other_workspaces(st).into_iter().map(|(id, name, _)| entry("Workspace", &name, "Switch to this workspace".into(), PaletteAction::Elsewhere { workspace: id, open: None })));

    // 3b. Variables across active scopes (global / environment / collection)
    let vars_snap = (st.vars)();
    let push_vars = |entries: &mut Vec<PaletteEntry>, scope_label: &'static str, map: &std::collections::HashMap<String, String>| {
        let mut keys: Vec<&String> = map.keys().filter(|k| !k.trim().is_empty()).collect();
        keys.sort();
        for key in keys.into_iter().take(120) {
            let val = map.get(key).map(|s| s.as_str()).unwrap_or("");
            let preview: String = if val.len() > 48 {
                let head: String = val.chars().take(48).collect();
                format!("{head}…")
            } else {
                val.to_string()
            };
            entries.push(PaletteEntry {
                category: "Variable",
                title: format!("{{{{{key}}}}}"),
                subtitle: if preview.is_empty() {
                    format!("{scope_label} · (empty)")
                } else {
                    format!("{scope_label} · {preview}")
                },
                shortcut: None,
                badge: Some((scope_label, "var")),
                action: PaletteAction::OpenVariables,
            });
        }
    };
    push_vars(&mut entries, "env", &vars_snap.environment);
    push_vars(&mut entries, "col", &vars_snap.collection);
    push_vars(&mut entries, "global", &vars_snap.global);

    // 4. Themes
    entries.push(PaletteEntry {
        category: "Theme",
        title: "Theme: Import VS Code Theme…".into(),
        subtitle: "Import a VS Code .json / .jsonc theme file".into(),
        shortcut: None,
        badge: None,
        action: PaletteAction::ImportVsCodeTheme,
    });
    for ct in &st.app_settings.peek().ui.custom_themes {
        entries.push(PaletteEntry {
            category: "Theme",
            title: format!("Theme: {}", ct.name),
            subtitle: "Imported VS Code theme · Switch workbench appearance".into(),
            shortcut: None,
            badge: None,
            action: PaletteAction::SwitchCustomTheme(ct.id.clone()),
        });
    }
    for &theme in UiTheme::all() {
        entries.push(PaletteEntry {
            category: "Theme",
            title: format!("Theme: {}", theme.label()),
            subtitle: "Switch workbench appearance".into(),
            shortcut: None,
            badge: None,
            action: PaletteAction::SwitchTheme(theme),
        });
    }

    (entries, req_meta)
}

/// Restore window and keyboard focus to the main workbench when palette closes.
pub fn restore_desktop_focus() {
    spawn(async move {
        let script = r#"
            window.focus();
            setTimeout(() => {
                let target = window.__putman_last_focused;
                if (!target || !document.contains(target) || target.classList.contains('palette-search-input')) {
                    target = document.getElementById('np-url-input') || document.querySelector('.url-input');
                }
                if (target && typeof target.focus === 'function') {
                    target.focus();
                    if (target.id === 'np-url-input' && typeof target.select === 'function') {
                        target.select();
                    }
                } else {
                    const shell = document.querySelector('.app-shell') || document.body;
                    if (shell) {
                        if (!shell.hasAttribute('tabindex')) shell.setAttribute('tabindex', '-1');
                        shell.focus();
                    }
                }
            }, 10);
        "#;
        let _ = document::eval(script).await;
    });
}

#[component]
pub fn CommandPalette(
    st: WorkbenchState,
    on_send: EventHandler<()>,
    on_save: EventHandler<()>,
    on_new_tab: EventHandler<()>,
    on_close: EventHandler<()>,
) -> Element {
    let mut query = use_signal(String::new);
    let mut selected_idx = use_signal(|| 0usize);
    // Cached once on modal open — avoids rebuilding/cloning entries on every keystroke/hover
    let mut all_data = use_signal(|| build_entries(&st));
    let mut scope = use_signal(String::new);
    let mut everywhere = use_signal(|| false);
    let others = use_hook(|| other_workspaces(&st));
    let has_others = !others.is_empty();
    // The workspaces were read already; turning the choice off only hides them.
    let mut loaded = use_signal(|| false);
    let mut widen = move |on: bool| {
        everywhere.set(on);
        if on && !loaded() {
            loaded.set(true);
            let others = others.clone();
            spawn(async move {
                let more = tokio::task::spawn_blocking(move || read_elsewhere(others)).await.unwrap_or_default();
                all_data.with_mut(|d| d.0.extend(more));
            });
        }
    };

    // Restore desktop & webview focus on unmount regardless of exit path
    use_drop(move || {
        restore_desktop_focus();
    });

    // Ensure autofocus search input reliably on open and record previous focus
    use_effect(move || {
        spawn(async move {
            let script = r#"
                const cur = document.activeElement;
                if (cur && cur !== document.body && !cur.classList.contains('palette-search-input')) {
                    window.__putman_last_focused = cur;
                }
                window.focus();
                setTimeout(() => {
                    const el = document.querySelector('.palette-search-input');
                    if (el) {
                        el.focus();
                        el.select();
                    }
                }, 10);
            "#;
            let _ = document::eval(script).await;
        });
    });

    let q_raw = query();
    // `>` asks for commands, as in editors.
    let commands = q_raw.trim_start().starts_with('>');
    let q = q_raw.trim_start().trim_start_matches('>').trim();
    let only = if commands { "Action".to_string() } else { scope() };
    let data_guard = all_data.read();
    let wide = everywhere();
    let kept: Vec<&PaletteEntry> = data_guard
        .0
        .iter()
        .filter(|e| only.is_empty() || scope_of(e.category) == only)
        .filter(|e| wide || !matches!(e.action, PaletteAction::Elsewhere { open: Some(_), .. }))
        .collect();
    let (entries, req_meta) = (&kept, &data_guard.1);
    let has_whitespace = q.contains(char::is_whitespace);
    let filtered: Vec<PaletteEntry> = if q.is_empty() {
        entries.iter().map(|e| (*e).clone()).collect()
    } else if q.contains('/') {
        let mut scored: Vec<(i32, &PaletteEntry)> = entries
            .iter()
            .copied()
            .filter(|entry| entry.category == "Request")
            .filter_map(|entry| {
                let (folder_path, req_url) = entry
                    .subtitle
                    .split_once(" · ")
                    .unwrap_or((&entry.subtitle, ""));
                score_request_path(q, folder_path, &entry.title, req_url)
                    .map(|s| (s, entry))
            })
            .collect();
        scored.sort_by_key(|b| std::cmp::Reverse(b.0));
        scored.into_iter().map(|(_, e)| e.clone()).collect()
    } else {
        let mut scored: Vec<(i32, &PaletteEntry)> = entries
            .iter()
            .copied()
            .filter_map(|entry| {
                if let PaletteAction::OpenRequest { request_id, .. } = entry.action {
                    let (folder_path, req_url) = entry
                        .subtitle
                        .split_once(" · ")
                        .unwrap_or((&entry.subtitle, ""));
                    let nl_score = req_meta.get(&request_id).and_then(|meta| {
                        score_natural_request_query(q, &entry.title, folder_path, req_url, meta)
                    });
                    if has_whitespace {
                        if let Some(ns) = nl_score {
                            return Some((ns + 30, entry));
                        }
                    }
                    if let Some(ts) = fuzzy_score(q, &entry.title) {
                        return Some((ts + 25 + nl_score.unwrap_or(0) / 4, entry));
                    }
                    if let Some(ss) = fuzzy_score(q, &entry.subtitle) {
                        return Some((ss + 5 + nl_score.unwrap_or(0) / 4, entry));
                    }
                    if let Some(ns) = nl_score {
                        return Some((ns, entry));
                    }
                    let full_path = format!("{folder_path} / {}", entry.title);
                    fuzzy_score(q, &full_path)
                        .map(|ps| (ps + 10, entry))
                        .or_else(|| fuzzy_score(q, entry.category).map(|cs| (cs, entry)))
                } else if let Some(ts) = fuzzy_score(q, &entry.title) {
                    Some((ts + 25, entry))
                } else if let Some(ss) = fuzzy_score(q, &entry.subtitle) {
                    Some((ss + 5, entry))
                } else if let Some(cs) = fuzzy_score(q, entry.category) {
                    Some((cs, entry))
                } else {
                    None
                }
            })
            .collect();
        scored.sort_by_key(|b| std::cmp::Reverse(b.0));
        scored.into_iter().map(|(_, e)| e.clone()).collect()
    };
    let (filtered, counts) = grouped(filtered, only.is_empty());
    let item_count = filtered.len();

    let cur_sel = if item_count == 0 {
        0
    } else {
        selected_idx().min(item_count - 1)
    };

    let execute_action = move |act: PaletteAction| {
        let mut st = st;
        on_close.call(());
        match act {
            PaletteAction::SendRequest => on_send.call(()),
            PaletteAction::SaveRequest => on_save.call(()),
            PaletteAction::NewTab => on_new_tab.call(()),
            PaletteAction::OpenRunner => {
                st.hide_stage_pages();
                st.runner_tab_open.set(true);
                st.show_runner.set(true);
            }
            PaletteAction::OpenSchedules => super::workbench::runs::open_page(st, super::workbench::runs::SCHEDULES_PAGE),
            PaletteAction::ToggleConsole => st.toggle_console(),
            PaletteAction::ToggleZenMode => st.zen_mode.set(!(st.zen_mode)()),
            PaletteAction::ToggleLayout => {
                let mut s = (st.app_settings)();
                s.ui.layout = s.ui.layout.toggle();
                let next_label = match s.ui.layout {
                    crate::core::WorkbenchLayout::Row => "Layout: Side-by-Side",
                    crate::core::WorkbenchLayout::Column => "Layout: Top / Bottom",
                };
                st.app_settings.set(s);
                st.persist_local();
                st.status_msg.set(next_label.into());
            }
            PaletteAction::OpenVariables => {
                st.hide_stage_pages();
                st.vars_active_tab.set(0);
                st.vars_tab_open.set(true);
                st.show_vars.set(true);
            }
            PaletteAction::OpenVariablesDiff => {
                st.hide_stage_pages();
                st.vars_active_tab.set(2);
                st.vars_tab_open.set(true);
                st.show_vars.set(true);
            }
            PaletteAction::OpenSettings => {
                st.hide_stage_pages();
                st.settings_tab_open.set(true);
                st.show_settings.set(true);
            }
            PaletteAction::OpenWhatsNew => {
                st.hide_stage_pages();
                st.whats_new_tab_open.set(true);
                st.show_whats_new.set(true);
            }
            PaletteAction::OpenCookies => st.show_cookies.set(true),
            PaletteAction::OpenPerformance => {
                st.hide_stage_pages();
                st.perf_tab_open.set(true);
                st.show_perf.set(true);
            }
            PaletteAction::OpenTrash => st.show_trash.set(true),
            PaletteAction::OpenSnippets => st
                .right_panel
                .set(Some(crate::ui::workbench::right_sidebar::RightPanel::Code)),
            PaletteAction::SwitchTheme(t) => {
                st.apply_theme_selection(ThemeSelection::Builtin(t));
            }
            PaletteAction::SwitchCustomTheme(id) => {
                st.apply_theme_selection(ThemeSelection::Custom(id));
            }
            PaletteAction::ImportVsCodeTheme => {
                st.import_vscode_theme_dialog();
            }
            PaletteAction::SelectEnvironment(env_id) => {
                switch_to_env(st, env_id);
            }
            PaletteAction::OpenRequest { request_id, .. } => super::workbench::items::open_request(st, request_id),
            PaletteAction::OpenPage(id) => super::workbench::items::open(st, id),
            PaletteAction::OpenTool(t) => super::workbench::items::open_tool(st, t),
            PaletteAction::OpenHistory(id) => {
                let found = st.history.peek().iter().find(|h| h.id == id).cloned();
                if let Some(h) = found {
                    super::workbench::items::open_history(st, h);
                }
            }
            PaletteAction::Elsewhere { workspace, open } => super::workbench::server_sync::open_elsewhere(st, &workspace, open),
        }
    };

    let filtered_for_key = filtered.clone();
    let mut last_kind = String::new();

    rsx! {
        ModalShell {
            title: "Search".to_string(),
            class: "palette-modal".to_string(),
            z_index: 2200,
            on_close: move |_| on_close.call(()),
            div {
                class: "palette-container",
                onkeydown: move |evt: Event<KeyboardData>| {
                    match evt.key() {
                        Key::ArrowDown => {
                            evt.prevent_default();
                            if item_count > 0 {
                                selected_idx.set((cur_sel + 1) % item_count);
                                spawn(async move {
                                    let _ = document::eval(
                                        "const el = document.querySelector('.palette-item.active'); if (el) el.scrollIntoView({ block: 'nearest' });"
                                    ).await;
                                });
                            }
                        }
                        Key::ArrowUp => {
                            evt.prevent_default();
                            if item_count > 0 {
                                selected_idx.set(if cur_sel == 0 { item_count - 1 } else { cur_sel - 1 });
                                spawn(async move {
                                    let _ = document::eval(
                                        "const el = document.querySelector('.palette-item.active'); if (el) el.scrollIntoView({ block: 'nearest' });"
                                    ).await;
                                });
                            }
                        }
                        Key::Enter => {
                            evt.prevent_default();
                            if let Some(item) = filtered_for_key.get(cur_sel).cloned() {
                                execute_action(item.action);
                            }
                        }
                        Key::Escape => {
                            evt.prevent_default();
                            on_close.call(());
                        }
                        _ => {}
                    }
                },
                div { class: "palette-search-wrap",
                    input {
                        class: "palette-search-input",
                        r#type: "text",
                        placeholder: "Search, or type > for commands",
                        aria_label: "Search",
                        value: "{query()}",
                        oninput: move |evt: Event<FormData>| {
                            query.set(evt.value());
                            selected_idx.set(0);
                        },
                    }
                    button {
                        class: "palette-close-btn",
                        r#type: "button",
                        title: "Close (Esc)",
                        aria_label: "Close command palette",
                        onclick: move |_| on_close.call(()),
                        super::icons::ActionIcon { name: "close", size: 15 }
                    }
                }
                div { class: "palette-scopes",
                    for (key, label) in SCOPES {
                        button {
                            key: "{label}",
                            r#type: "button",
                            class: if only == key { "segment active" } else { "segment" },
                            aria_pressed: if only == key { "true" } else { "false" },
                            onclick: move |_| {
                                if commands {
                                    let plain = query.peek().trim_start().trim_start_matches('>').to_string();
                                    query.set(plain);
                                }
                                scope.set(key.to_string());
                                selected_idx.set(0);
                            },
                            "{label}"
                        }
                    }
                    if has_others {
                        label { class: "ws-check ws-push", title: "Also search collections and requests of your other workspaces on this computer",
                            input { r#type: "checkbox", checked: wide, onchange: move |e| widen(e.checked()) }
                            "All workspaces"
                        }
                    }
                }
                div { class: "palette-list",
                    if filtered.is_empty() {
                        p { class: "hint palette-empty", "Nothing matches." }
                    } else {
                        {filtered.into_iter().enumerate().map(|(idx, item)| {
                                let is_sel = idx == cur_sel;
                                let act = item.action.clone();
                                let kind = scope_of(item.category).to_string();
                                let starts = only.is_empty() && last_kind != kind;
                                last_kind = kind.clone();
                                let label = SCOPES.iter().find(|s| s.0 == kind).map_or("", |s| s.1);
                                let count = counts.iter().find(|c| c.0 == kind).map_or(0, |c| c.1);
                                rsx! {
                                    if starts {
                                        div { class: "palette-head",
                                            span { "{label}" }
                                            if count > FEW {
                                                button { class: "link-btn", r#type: "button", onclick: move |_| { scope.set(kind.clone()); selected_idx.set(0); }, "Show all {count}" }
                                            }
                                        }
                                    }
                                    button {
                                        id: "result-{idx}",
                                        class: if is_sel { "palette-item active" } else { "palette-item" },
                                        onmouseenter: move |_| selected_idx.set(idx),
                                        onclick: move |_| execute_action(act.clone()),
                                        div { class: "palette-item-main",
                                             span { class: "palette-category", "{item.category}" }
                                             if let Some((lbl, cls)) = item.badge {
                                                 span {
                                                     class: "method-badge method-{cls}",
                                                     "{lbl}"
                                                 }
                                             }
                                             span { class: "palette-title", "{item.title}" }
                                         }
                                         div { class: "palette-item-meta",
                                             span { class: "palette-subtitle", "{item.subtitle}" }
                                             if let Some(sc) = item.shortcut {
                                                 kbd { class: "palette-kbd", "{sc}" }
                                             }
                                         }
                                     }
                                }
                        })}
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_are_grouped_by_kind() {
        let make = |c: &'static str, n: usize| (0..n).map(move |i| entry(c, &i.to_string(), String::new(), PaletteAction::NewTab));
        let all: Vec<_> = make("Request", 8).chain(make("Folder", 1)).chain(make("Collection", 1)).chain(make("Mock server", 2)).collect();
        let (list, counts) = grouped(all, true);
        assert_eq!(counts, [("Request", 8), ("Collection", 2), ("Item", 2)]);
        assert_eq!(list.len(), FEW + 4);
    }

    #[test]
    fn fuzzy_score_matches_subsequences_and_ranks_tighter_higher() {
        assert_eq!(fuzzy_score("", "Anything"), Some(0));
        assert!(fuzzy_score("xyz", "Get Users").is_none());

        let exact_prefix = fuzzy_score("get", "Get Users").unwrap();
        let scattered = fuzzy_score("get", "Generate Auth Token").unwrap();
        assert!(
            exact_prefix > scattered,
            "prefix match ({exact_prefix}) should beat scattered ({scattered})"
        );
    }

    #[test]
    fn fuzzy_score_handles_unicode_safely() {
        assert!(fuzzy_score("api", "İstanbul API Gateway").is_some());
        assert!(fuzzy_score("dracula", "Theme: Dracula").is_some());
    }

    #[test]
    fn score_request_path_matches_nested_and_skipped_folders() {
        let exact = score_request_path(
            "hakki/admin/login",
            "Hakki / Admin",
            "Login",
            "{{endpoint}}/auth/login",
        )
        .expect("exact path should match");
        let skipped = score_request_path(
            "hakki/admin/login",
            "Hakki / Admin / Auth",
            "Login",
            "{{endpoint}}/auth/login",
        )
        .expect("skipped intermediate folder should still match");
        assert!(exact > skipped);

        let url_only = score_request_path(
            "hakki/admin/login",
            "Other / Folder",
            "Health",
            "https://example.com/hakki/admin/login",
        )
        .expect("url fallback should match");
        assert!(skipped > url_only);

        assert!(score_request_path(
            "hakki/admin/login",
            "Hakki / Admin",
            "Blocked Words",
            "{{endpoint}}/blocked",
        )
        .is_none());

        assert_eq!(score_request_path("/", "Hakki", "Login", ""), Some(0));
    }

    #[test]
    fn natural_language_request_search_combinations() {
        let meta_otp_post = RequestSearchMeta {
            method: "post",
            protocol: "http",
            description: "verify one-time sms code for user".into(),
            fields: "phone otp code".into(),
        };
        let meta_login_post = RequestSearchMeta {
            method: "post",
            protocol: "http",
            description: "authenticate user with email and password".into(),
            fields: "username password".into(),
        };
        let meta_users_get = RequestSearchMeta {
            method: "get",
            protocol: "http",
            description: "list paginated users".into(),
            fields: "page limit".into(),
        };
        let meta_user_del = RequestSearchMeta {
            method: "delete",
            protocol: "http",
            description: "remove blocked user account".into(),
            fields: "user_id".into(),
        };
        let meta_ws_room = RequestSearchMeta {
            method: "get",
            protocol: "ws",
            description: "realtime chat room socket".into(),
            fields: "channel action".into(),
        };

        // 1. "find endpoint that sends otp" -> hits Verify OTP via title/URL/fields + POST boost
        let otp_hit = score_natural_request_query(
            "find endpoint that sends otp",
            "Verify Code",
            "Hakki / Account",
            "{{endpoint}}/auth/verify-otp",
            &meta_otp_post,
        )
        .expect("should match OTP endpoint");
        let non_otp = score_natural_request_query(
            "find endpoint that sends otp",
            "List Users",
            "Hakki / User",
            "{{endpoint}}/users",
            &meta_users_get,
        );
        assert!(non_otp.is_none());
        assert!(otp_hit > 0);

        // 2. "delete user" -> DELETE beats GET list users
        let del_score = score_natural_request_query(
            "delete user",
            "Remove Account",
            "Hakki / User",
            "{{endpoint}}/users/delete",
            &meta_user_del,
        )
        .unwrap();
        let get_score = score_natural_request_query(
            "delete user",
            "List Users",
            "Hakki / User",
            "{{endpoint}}/users",
            &meta_users_get,
        );
        assert!(get_score.is_none() || del_score > get_score.unwrap());

        // 3. "signin" synonym -> matches Login
        assert!(score_natural_request_query(
            "signin",
            "Login",
            "Hakki / Auth",
            "{{endpoint}}/auth/login",
            &meta_login_post,
        )
        .is_some());

        // 4. "list users with pagination" -> matches query param fields `page limit` + GET boost
        assert!(score_natural_request_query(
            "list users with pagination",
            "Users",
            "Admin",
            "{{endpoint}}/users",
            &meta_users_get,
        )
        .is_some());

        // 5. "websocket join room" -> matches WS protocol + fields/description
        assert!(score_natural_request_query(
            "websocket join room",
            "join-room",
            "Hakki / websocket",
            "{{ws_dev_endpoint}}",
            &meta_ws_room,
        )
        .is_some());

        // 6. Garbage query returns None
        assert!(score_natural_request_query(
            "zzzzqqqq nonexistent",
            "Login",
            "Hakki / Auth",
            "{{endpoint}}/auth/login",
            &meta_login_post,
        )
        .is_none());
    }
}
