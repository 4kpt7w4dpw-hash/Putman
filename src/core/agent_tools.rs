//! Tools Agent Mode offers to the model: the ones of the PutMan MCP server, sorted by what they may
//! do. Changes are tried on a copy of the workspace first, so they can be reviewed.

use std::path::PathBuf;

use serde_json::{json, Value};
use uuid::Uuid;

use super::ai::ToolDef;
use super::collection::{Collection, CollectionItem};
use super::environment::Environment;
use super::mcp_server;
use super::response_diff::{diff_bodies, DiffLine};
use crate::storage::{AppSnapshot, JsonStore};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Read,
    Change,
    Send,
    /// Belongs to another MCP server.
    Other,
}

const READ: &[&str] = &[
    "putman_list_collections",
    "putman_get_collection",
    "putman_get_request",
    "putman_list_environments",
    "putman_list_history",
    "putman_generate_code",
    "putman_lint_collection",
    "putman_diff_environments",
    "putman_list_captures",
];

const CHANGE: &[&str] = &[
    "putman_upsert_request",
    "putman_import_curl",
    "putman_delete_request",
    "putman_create_collection",
    "putman_update_collection",
    "putman_delete_collection",
    "putman_create_folder",
    "putman_update_folder",
    "putman_delete_folder",
    "putman_rename_item",
    "putman_move_item",
    "putman_duplicate_item",
    "putman_sort_collection",
    "putman_set_env_var",
    "putman_create_environment",
    "putman_delete_environment",
    "putman_set_collection_var",
    "putman_upsert_capture",
    "putman_delete_capture",
];

const SEND: &[&str] = &["putman_send_request", "putman_execute_http", "putman_run_collection"];

/// Separates the number of a server from the tool name.
const SERVER_MARK: &str = "__";

pub fn kind(name: &str) -> Option<Kind> {
    if READ.contains(&name) {
        Some(Kind::Read)
    } else if CHANGE.contains(&name) {
        Some(Kind::Change)
    } else if SEND.contains(&name) {
        Some(Kind::Send)
    } else {
        split_server(name).map(|_| Kind::Other)
    }
}

pub fn own(may_send: bool, may_change: bool) -> Vec<ToolDef> {
    mcp_server::tool_list()
        .into_iter()
        .filter_map(|t| {
            let name = t["name"].as_str()?.to_string();
            let keep = match kind(&name)? {
                Kind::Read => true,
                Kind::Change => may_change,
                Kind::Send => may_send,
                Kind::Other => false,
            };
            keep.then(|| ToolDef { name, about: t["description"].as_str().unwrap_or_default().into(), schema: t["inputSchema"].clone() })
        })
        .collect()
}

/// Tools of another server, named so that two servers never clash.
pub fn of_server(at: usize, command: &str) -> Result<Vec<ToolDef>, String> {
    let tools = super::mcp_list_tools(command, &[])?;
    Ok(tools
        .into_iter()
        .filter(|t| !t.name.is_empty())
        .map(|t| {
            let clean: String = t.name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).take(56).collect();
            let schema = if t.schema.is_object() { t.schema } else { json!({"type": "object", "properties": {}}) };
            ToolDef { name: format!("s{at}{SERVER_MARK}{clean}"), about: t.description, schema }
        })
        .collect())
}

/// Number of the server and name of the tool there.
pub fn split_server(name: &str) -> Option<(usize, &str)> {
    let (at, tool) = name.strip_prefix('s')?.split_once(SERVER_MARK)?;
    Some((at.parse().ok()?, tool))
}

/// Runs a tool of another server. `name` is the cleaned one, so the real one is looked up.
pub fn run_other(command: &str, name: &str, input: Value) -> Result<String, String> {
    let (at, _) = split_server(name).ok_or("Unknown tool")?;
    let same = |real: &str| {
        let clean: String = real.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).take(56).collect();
        name == format!("s{at}{SERVER_MARK}{clean}")
    };
    let real = super::mcp_list_tools(command, &[])?.into_iter().map(|t| t.name).find(|n| same(n)).ok_or("The server no longer has this tool")?;
    super::mcp_call_tool(command, &[], &real, input)
}

/// Runs a tool on the workspace itself.
pub fn run(root: &str, name: &str, input: &Value) -> Result<String, String> {
    let store = JsonStore::open_path(root).map_err(|e| e.to_string())?;
    mcp_server::run_tool(&store, name, input)
}

/// The parts of a workspace a tool may change.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct State {
    pub collections: Vec<Collection>,
    pub environments: Vec<Environment>,
    pub active: Option<Uuid>,
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs a tool on a copy. Gives its answer and what the workspace would become.
pub fn rehearse(before: &State, name: &str, input: &Value) -> Result<(String, State), String> {
    let dir = Scratch(std::env::temp_dir().join(format!("putman-agent-{}", Uuid::new_v4())));
    let store = JsonStore::open(&dir.0).map_err(|e| e.to_string())?;
    let snap = AppSnapshot {
        collections: before.collections.clone(),
        environments: before.environments.clone(),
        active_environment_id: before.active,
        ..JsonStore::default_snapshot()
    };
    store.save(&snap).map_err(|e| e.to_string())?;
    let answer = mcp_server::run_tool(&store, name, input)?;
    let after = store.load().map_err(|e| e.to_string())?;
    Ok((answer, State { collections: after.collections, environments: after.environments, active: after.active_environment_id }))
}

/// Every part of the workspace on its own, with a path to show.
fn parts(s: &State) -> Vec<(Uuid, String, Value)> {
    fn walk(items: &[CollectionItem], path: &str, out: &mut Vec<(Uuid, String, Value)>) {
        for i in items {
            match i {
                CollectionItem::Folder(f) => {
                    let here = format!("{path}/{}", f.name);
                    out.push((f.id, here.clone(), without(f, "items")));
                    walk(&f.items, &here, out);
                }
                CollectionItem::Request(r) => {
                    out.push((r.id, format!("{path}/{}", r.name), serde_json::to_value(r).unwrap_or_default()));
                }
            }
        }
    }
    let mut out = Vec::new();
    for c in &s.collections {
        out.push((c.id, c.name.clone(), without(c, "items")));
        walk(&c.items, &c.name, &mut out);
    }
    for e in &s.environments {
        out.push((e.id, format!("Environments/{}", e.name), serde_json::to_value(e).unwrap_or_default()));
    }
    out
}

fn without(v: &impl serde::Serialize, field: &str) -> Value {
    let mut v = serde_json::to_value(v).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        o.remove(field);
        o.remove("updated_at");
    }
    v
}

/// The difference in the format of `git diff`. Empty when nothing changed.
pub fn describe(before: &State, after: &State) -> String {
    let (old, new) = (parts(before), parts(after));
    let text = |v: &Value| serde_json::to_string_pretty(v).unwrap_or_default();
    let mut out = String::new();
    let mut file = |path: &str, head: &str, old: &str, new: &str| {
        out.push_str(&format!("diff --git a/{path} b/{path}\n{head}"));
        out.push_str(&hunks(old, new));
    };
    for (id, path, v) in &new {
        match old.iter().find(|(o, ..)| o == id) {
            None => file(path, "new file mode 100644\n", "", &text(v)),
            Some((_, was, o)) if o != v || was != path => {
                let moved = if was == path { path.clone() } else { format!("{was} → {path}") };
                file(&moved, "", &text(o), &text(v));
            }
            Some(_) => {}
        }
    }
    for (id, path, v) in &old {
        if !new.iter().any(|(n, ..)| n == id) {
            file(path, "deleted file mode 100644\n", &text(v), "");
        }
    }
    out
}

/// Changed lines with three lines around them.
fn hunks(old: &str, new: &str) -> String {
    const AROUND: usize = 3;
    let lines = diff_bodies(old, new).0;
    let changed: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| !matches!(l, DiffLine::Same(_))).map(|(i, _)| i).collect();
    let mut out = String::new();
    let mut shown = 0;
    if changed.is_empty() {
        return "@@ moved @@\n".into();
    }
    for i in changed {
        let from = i.saturating_sub(AROUND).max(shown);
        if from > shown || shown == 0 {
            out.push_str("@@\n");
        }
        for l in lines.iter().take((i + AROUND + 1).min(lines.len())).skip(from) {
            let (mark, t) = match l {
                DiffLine::Same(t) => (' ', t),
                DiffLine::Add(t) => ('+', t),
                DiffLine::Del(t) => ('-', t),
            };
            out.push_str(&format!("{mark}{t}\n"));
        }
        shown = shown.max((i + AROUND + 1).min(lines.len()));
    }
    out
}

/// Takes secret values out of a text that goes to the provider.
pub fn mask(text: &str, secrets: &[String]) -> String {
    let mut secrets: Vec<&String> = secrets.iter().filter(|s| s.trim().len() >= 4).collect();
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let mut out = text.to_string();
    for s in secrets {
        out = out.replace(s.as_str(), "•••");
        // The same value inside JSON text.
        if let Some(inner) = serde_json::to_string(s).ok().and_then(|q| q.get(1..q.len() - 1).map(String::from)).filter(|q| q != s) {
            out = out.replace(&inner, "•••");
        }
    }
    out
}

/// Long answers are cut, so one big response does not fill the conversation.
pub fn shorten(text: String, limit: usize) -> String {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[Cut here: {} of {} bytes shown]", &text[..end], end, text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_offered_tool_exists() {
        let all = own(true, true);
        assert_eq!(all.len(), READ.len() + CHANGE.len() + SEND.len());
        assert_eq!(own(false, false).len(), READ.len());
        assert!(all.iter().all(|t| t.schema.is_object()));
    }

    #[test]
    fn a_change_is_tried_on_a_copy() {
        let before = State { collections: vec![Collection::new("Shop")], ..Default::default() };
        let input = json!({"collection": "Shop", "name": "List", "method": "GET", "url": "https://shop.test/items"});
        let (_, after) = rehearse(&before, "putman_upsert_request", &input).unwrap();
        assert!(before.collections[0].items.is_empty());
        assert_eq!(after.collections[0].items.len(), 1);
        let patch = describe(&before, &after);
        assert!(patch.contains("diff --git a/Shop/List b/Shop/List\nnew file"), "{patch}");
        assert!(!patch.contains("a/Shop b/Shop"), "{patch}");
        assert_eq!(describe(&after, &after), "");
    }

    #[test]
    fn secrets_are_masked_also_inside_json() {
        let text = mask(r#"{"a":"pa\"ss1","b":"abc"}"#, &["pa\"ss1".into(), "abc".into()]);
        assert_eq!(text, r#"{"a":"•••","b":"abc"}"#);
        assert_eq!(split_server("s2__do_it"), Some((2, "do_it")));
        assert_eq!(split_server("putman_x"), None);
    }
}
