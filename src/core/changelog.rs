//! Who changed what in a collection, and when.
//!
//! Workspaces that live only on this machine get a small log in `changelog.json`, written when
//! collections are saved. Synced workspaces read theirs from the commits instead (see
//! [`super::cloud_sync::collection_commits`]), so changes made by other people have their names.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Collection, CollectionItem};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Added,
    Edited,
    Renamed,
    Moved,
    Removed,
    /// Taken back out of the Trash.
    Restored,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub kind: ChangeKind,
    /// "request", "folder", "example" or "collection".
    pub what: String,
    /// Name of the item. For the collection itself, the parts that changed.
    pub name: String,
}

impl Change {
    pub fn new(kind: ChangeKind, what: &str, name: impl Into<String>) -> Self {
        Self { kind, what: what.into(), name: name.into() }
    }

    /// Words that follow the name: "request added".
    pub fn detail(&self) -> String {
        let verb = match self.kind {
            ChangeKind::Added => "added",
            ChangeKind::Edited => "edited",
            ChangeKind::Renamed => "renamed",
            ChangeKind::Moved => "moved",
            ChangeKind::Removed => "deleted",
            ChangeKind::Restored => "restored",
        };
        if self.what == "collection" {
            if self.kind == ChangeKind::Added { "created" } else { verb }.to_string()
        } else {
            format!("{} {verb}", self.what)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangelogEntry {
    pub collection_id: Uuid,
    pub at: DateTime<Utc>,
    /// Empty when the change was made in this app without an account.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub author: String,
    pub changes: Vec<Change>,
}

const FILE: &str = "changelog.json";
const ENTRIES_MAX: usize = 1000;
/// Saves this close together are one entry: the app saves while you type.
const SESSION_MINUTES: i64 = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Node {
    what: &'static str,
    name: String,
    parent: Uuid,
    hash: u64,
}

/// Enough of a collection to tell what changed, without keeping a second copy of it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Print {
    parts: Vec<(&'static str, u64)>,
    nodes: BTreeMap<Uuid, Node>,
}

fn hash_of(value: &impl Serialize) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(value).unwrap_or_default().hash(&mut h);
    h.finish()
}

impl Print {
    fn of(col: &Collection) -> Self {
        let parts = vec![
            ("name", hash_of(&col.name)),
            ("description", hash_of(&col.description)),
            ("authorization", hash_of(&col.auth)),
            ("scripts", hash_of(&(&col.pre_request_script, &col.test_script))),
            ("variables", hash_of(&(&col.variables, &col.environment_overrides))),
            ("status", hash_of(&col.status)),
            ("tags", hash_of(&col.tags)),
        ];
        let mut nodes = BTreeMap::new();
        add_nodes(&col.items, col.id, &mut nodes);
        Self { parts, nodes }
    }
}

fn add_nodes(items: &[CollectionItem], parent: Uuid, out: &mut BTreeMap<Uuid, Node>) {
    for item in items {
        match item {
            CollectionItem::Folder(f) => {
                let hash = hash_of(&(&f.description, &f.auth, &f.pre_request_script, &f.test_script));
                out.insert(f.id, Node { what: "folder", name: f.name.clone(), parent, hash });
                add_nodes(&f.items, f.id, out);
            }
            CollectionItem::Request(r) => {
                let mut bare = r.clone();
                bare.name.clear();
                bare.sort_key = 0;
                for ex in std::mem::take(&mut bare.examples) {
                    let hash = hash_of(&(ex.status, &ex.status_text, &ex.headers, &ex.body, &ex.request));
                    out.insert(ex.id, Node { what: "example", name: ex.name, parent: r.id, hash });
                }
                out.insert(r.id, Node { what: "request", name: r.name.clone(), parent, hash: hash_of(&bare) });
            }
        }
    }
}

fn diff(old: &Print, new: &Print) -> Vec<Change> {
    let mut out = Vec::new();
    let changed: Vec<&str> = new
        .parts
        .iter()
        .zip(&old.parts)
        .filter(|(n, o)| n.1 != o.1)
        .map(|(n, _)| n.0)
        .collect();
    if !changed.is_empty() {
        out.push(Change::new(ChangeKind::Edited, "collection", changed.join(", ")));
    }
    // What went away or arrived with its folder is told by the folder.
    for (id, n) in &new.nodes {
        match old.nodes.get(id) {
            None if new.nodes.contains_key(&n.parent) && !old.nodes.contains_key(&n.parent) => {}
            None => out.push(Change::new(ChangeKind::Added, n.what, &n.name)),
            Some(o) => {
                if o.name != n.name {
                    out.push(Change::new(ChangeKind::Renamed, n.what, format!("{} → {}", o.name, n.name)));
                }
                if o.parent != n.parent {
                    out.push(Change::new(ChangeKind::Moved, n.what, &n.name));
                }
                if o.hash != n.hash {
                    out.push(Change::new(ChangeKind::Edited, n.what, &n.name));
                }
            }
        }
    }
    for (id, o) in &old.nodes {
        if !new.nodes.contains_key(id) && (new.nodes.contains_key(&o.parent) || !old.nodes.contains_key(&o.parent)) {
            out.push(Change::new(ChangeKind::Removed, o.what, &o.name));
        }
    }
    out
}

/// Prints of what was last saved, and the folder they belong to.
static LAST: Mutex<Option<(PathBuf, HashMap<Uuid, Print>)>> = Mutex::new(None);

static TURN: AtomicU64 = AtomicU64::new(0);
static DONE: AtomicU64 = AtomicU64::new(0);

fn prints(collections: &[Collection]) -> HashMap<Uuid, Print> {
    collections.iter().map(|c| (c.id, Print::of(c))).collect()
}

/// Remember the version on disk before the first save replaces it. Later calls for the same
/// workspace do nothing.
pub fn prime(root: &Path, on_disk: impl FnOnce() -> Vec<Collection>) {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.as_ref().is_none_or(|(r, _)| r != root) {
        *last = Some((root.to_path_buf(), prints(&on_disk())));
    }
}

/// Order of saves, for [`record`] running on another thread.
pub fn next_turn() -> u64 {
    TURN.fetch_add(1, Ordering::SeqCst) + 1
}

/// Write down what `now` changed. True when the log grew. An older save that comes late is skipped.
pub fn record(root: &Path, now: &[Collection], turn: u64) -> bool {
    let new = prints(now);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if DONE.fetch_max(turn, Ordering::SeqCst) > turn {
        return false;
    }
    let Some((r, old)) = last.as_mut().filter(|(r, _)| r == root) else { return false };
    if new == *old {
        return false;
    }
    append(r, old, &new, Utc::now());
    *old = new;
    true
}

/// The next [`prime`] reads the disk again. For changes that did not come from this app.
pub fn forget() {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn append(root: &Path, old: &HashMap<Uuid, Print>, new: &HashMap<Uuid, Print>, at: DateTime<Utc>) {
    let mut log = load(root);
    let known: HashSet<Uuid> = log.iter().map(|e| e.collection_id).collect();
    let before = log.clone();
    for (id, print) in new {
        let changes = match old.get(id) {
            Some(o) => diff(o, print),
            None if known.contains(id) => vec![Change::new(ChangeKind::Restored, "collection", "Collection")],
            None => vec![Change::new(ChangeKind::Added, "collection", "Collection")],
        };
        if changes.is_empty() {
            continue;
        }
        let recent = log
            .iter_mut()
            .find(|e| e.collection_id == *id)
            .filter(|e| at - e.at < Duration::minutes(SESSION_MINUTES));
        match recent {
            Some(entry) => {
                merge(&mut entry.changes, changes);
                entry.at = at;
            }
            None => log.insert(0, ChangelogEntry { collection_id: *id, at, author: String::new(), changes }),
        }
    }
    if log == before {
        return;
    }
    log.retain(|e| !e.changes.is_empty());
    log.sort_by_key(|e| std::cmp::Reverse(e.at));
    log.truncate(ENTRIES_MAX);
    if let Ok(text) = serde_json::to_string(&log) {
        let tmp = root.join(format!("{FILE}.tmp"));
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, root.join(FILE));
        }
    }
}

/// Fold later changes of one session into the earlier ones.
fn merge(have: &mut Vec<Change>, more: Vec<Change>) {
    for c in more {
        let same = |h: &Change| h.what == c.what && h.name == c.name;
        match c.kind {
            // Typing a name saves several times: keep where it started and where it ended.
            ChangeKind::Renamed => {
                let Some((from, to)) = c.name.split_once(" → ") else { continue };
                if let Some(h) = have.iter_mut().find(|h| h.what == c.what && h.kind == ChangeKind::Added && h.name == from) {
                    h.name = to.to_string();
                } else if let Some(i) = have.iter().position(|h| h.what == c.what && h.kind == ChangeKind::Renamed && h.name.ends_with(&format!(" → {from}"))) {
                    let start = have[i].name.split(" → ").next().unwrap_or_default().to_string();
                    if start == to {
                        have.remove(i);
                    } else {
                        have[i].name = format!("{start} → {to}");
                    }
                } else {
                    have.push(c);
                }
            }
            // Filling in a collection that was just created is part of creating it.
            ChangeKind::Edited if c.what == "collection" && have.iter().any(|h| h.what == "collection" && h.kind == ChangeKind::Added) => {}
            ChangeKind::Edited if c.what == "collection" => {
                match have.iter_mut().find(|h| h.what == "collection" && h.kind == ChangeKind::Edited) {
                    Some(h) => {
                        for part in c.name.split(", ") {
                            if !h.name.split(", ").any(|p| p == part) {
                                h.name = format!("{}, {part}", h.name);
                            }
                        }
                    }
                    None => have.push(c),
                }
            }
            ChangeKind::Removed => {
                let was_new = have.iter().any(|h| same(h) && h.kind == ChangeKind::Added);
                have.retain(|h| !same(h));
                if !was_new {
                    have.push(c);
                }
            }
            _ => {
                if !have.iter().any(|h| same(h) && (h.kind == c.kind || h.kind == ChangeKind::Added)) {
                    have.push(c);
                }
            }
        }
    }
}

fn load(root: &Path) -> Vec<ChangelogEntry> {
    std::fs::read_to_string(root.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Newest first.
pub fn local_entries(root: &Path, collection_id: Uuid) -> Vec<ChangelogEntry> {
    load(root).into_iter().filter(|e| e.collection_id == collection_id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Folder, RequestDraft};

    fn req(name: &str) -> RequestDraft {
        RequestDraft { name: name.into(), ..Default::default() }
    }

    fn says(entries: &[ChangelogEntry]) -> Vec<String> {
        entries
            .iter()
            .flat_map(|e| e.changes.iter().map(|c| format!("{} {}", c.name, c.detail())))
            .collect()
    }

    #[test]
    fn a_session_is_one_entry_and_a_later_one_is_another() {
        let root = std::env::temp_dir().join(format!("putman-changelog-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let mut col = Collection::new("API");
        col.add_request(req("Get user"));
        let t0 = Utc::now();
        let mut old = prints(std::slice::from_ref(&col));
        let mut save = |col: &Collection, minutes: i64| {
            let new = prints(std::slice::from_ref(col));
            append(&root, &old, &new, t0 + Duration::minutes(minutes));
            old = new;
        };
        save(&col, 0);
        assert!(local_entries(&root, col.id).is_empty());

        // Typing a new name in steps, then an edit of the same request.
        let id = col.items[0].id();
        col.rename(id, "Get us");
        save(&col, 1);
        col.rename(id, "Get person");
        save(&col, 2);
        col.find_request_mut(id).unwrap().url = "https://x/person".into();
        save(&col, 3);
        col.find_request_mut(id).unwrap().url = "https://x/people".into();
        save(&col, 4);
        assert_eq!(
            says(&local_entries(&root, col.id)),
            ["Get user → Get person request renamed", "Get person request edited"]
        );

        // Half an hour later: a folder with a request in it is one line, a removed request another.
        let mut folder = Folder::new("Admin");
        folder.add_request(req("List admins"));
        col.add_folder(folder);
        col.remove_by_id(id);
        col.tags = vec!["v2".into()];
        save(&col, 34);
        let log = local_entries(&root, col.id);
        assert_eq!(log.len(), 2);
        assert_eq!(says(&log[..1]), ["tags edited", "Admin folder added", "Get person request deleted"]);

        // Something made and thrown away in one session leaves nothing behind.
        col.add_request(req("Oops"));
        save(&col, 60);
        let oops = col.items.iter().find(|i| i.name() == "Oops").unwrap().id();
        col.remove_by_id(oops);
        save(&col, 61);
        assert_eq!(local_entries(&root, col.id).len(), 2);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
