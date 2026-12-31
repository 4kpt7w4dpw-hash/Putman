//! The change log of one collection, read from the commits of a synced workspace.

use std::collections::HashMap;
use std::path::Path;

use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use super::git::run_git;
use crate::core::changelog::{Change, ChangeKind, ChangelogEntry};

/// Commits looked at, newest first.
const COMMITS_MAX: &str = "300";

/// Patch between two commits of a synced workspace, or of the first one when `from` is empty.
pub fn patch_between(clone: &Path, from: &str, to: &str) -> Result<String, String> {
    let is_commit = |s: &str| s.len() >= 7 && s.chars().all(|c| c.is_ascii_hexdigit());
    if !is_commit(to) || !(from.is_empty() || is_commit(from)) {
        return Err("This change has no known version.".into());
    }
    // The empty tree stands for "nothing yet".
    let from = if from.is_empty() { "4b825dc642cb6eb9a060e54bf8d69288fbee4904" } else { from };
    run_git(clone, &["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--no-renames", from, to]).map_err(|e| e.to_string())
}

/// Newest first. Empty when the collection has never been synced.
pub fn collection_commits(clone: &Path, collection_id: Uuid) -> Vec<ChangelogEntry> {
    let Some((dir, names)) = find_collection(clone, collection_id) else {
        return Vec::new();
    };
    let log = run_git(
        clone,
        &[
            "-c", "core.quotePath=false", "log", "--no-merges", "-M", "--name-status", "-n", COMMITS_MAX,
            "--format=%x1e%an%x1f%aI", "--", "collections",
        ],
    )
    .unwrap_or_default();
    parse(&log, collection_id, dir, &names)
}

/// Folder of the collection and the names behind its file paths.
fn find_collection(clone: &Path, id: Uuid) -> Option<(String, HashMap<String, String>)> {
    for entry in std::fs::read_dir(clone.join("collections")).ok()?.flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path().join("collection.json")) else { continue };
        let Ok(root) = serde_json::from_str::<Value>(&text) else { continue };
        if root.pointer("/info/_postman_id").and_then(|v| v.as_str()) != Some(id.to_string().as_str()) {
            continue;
        }
        let mut names = HashMap::new();
        collect_names(root.get("item"), &mut names);
        return Some((entry.file_name().to_string_lossy().into_owned(), names));
    }
    None
}

fn collect_names(items: Option<&Value>, out: &mut HashMap<String, String>) {
    for item in items.and_then(|v| v.as_array()).into_iter().flatten() {
        if let (Some(path), Some(name)) = (item.get("path").and_then(|v| v.as_str()), item.get("name").and_then(|v| v.as_str())) {
            out.insert(path.to_string(), name.to_string());
        }
        collect_names(item.get("item"), out);
    }
}

fn parse(log: &str, collection_id: Uuid, mut dir: String, names: &HashMap<String, String>) -> Vec<ChangelogEntry> {
    let mut out = Vec::new();
    for commit in log.split('\u{1e}').filter(|c| !c.trim().is_empty()) {
        let mut lines = commit.lines();
        let Some((author, at)) = lines.next().and_then(|h| h.split_once('\u{1f}')) else { continue };
        let Ok(at) = DateTime::parse_from_rfc3339(at.trim()) else { continue };
        let files: Vec<Vec<&str>> = lines.map(|l| l.split('\t').collect::<Vec<_>>()).filter(|f| f.len() >= 2).collect();
        // Renaming a collection renames its folder; older commits use the older name.
        let own = |p: &str, dir: &str| p.strip_prefix("collections/").and_then(|p| p.strip_prefix(dir)).and_then(|p| p.strip_prefix('/')).map(str::to_string);
        let old_dir = files
            .iter()
            .filter(|f| f.len() == 3 && own(f[2], &dir).as_deref() == Some("collection.json"))
            .find_map(|f| f[1].strip_prefix("collections/")?.strip_suffix("/collection.json").map(str::to_string));
        let before = old_dir.clone().unwrap_or_else(|| dir.clone());

        let mut changes = Vec::new();
        let mut details = None;
        for f in &files {
            let status = f[0].chars().next().unwrap_or('M');
            let path = f[f.len() - 1];
            let Some(rel) = own(path, if status == 'D' { &before } else { &dir }) else { continue };
            if rel == "collection.json" {
                details = Some(status);
                continue;
            }
            let Some((what, key)) = item_of(&rel) else { continue };
            let name = |key: &str| names.get(key).cloned().unwrap_or_else(|| pretty(key));
            match status {
                'A' => changes.push(Change::new(ChangeKind::Added, what, name(&key))),
                'D' => changes.push(Change::new(ChangeKind::Removed, what, name(&key))),
                'R' => {
                    let Some((_, old)) = own(f[1], &before).and_then(|p| item_of(&p)) else { continue };
                    let split = |k: &str| k.rsplit_once('/').map_or((String::new(), k.to_string()), |(a, b)| (a.into(), b.into()));
                    let ((from_dir, from), (to_dir, to)) = (split(&old), split(&key));
                    if from != to {
                        changes.push(Change::new(ChangeKind::Renamed, what, format!("{} → {}", pretty(&old), name(&key))));
                    } else if from_dir != to_dir {
                        changes.push(Change::new(ChangeKind::Moved, what, name(&key)));
                    }
                    if f[0] != "R100" && from == to && from_dir == to_dir {
                        changes.push(Change::new(ChangeKind::Edited, what, name(&key)));
                    }
                }
                _ => changes.push(Change::new(ChangeKind::Edited, what, name(&key))),
            }
        }
        match details {
            Some('A') => changes.insert(0, Change::new(ChangeKind::Added, "collection", "Collection")),
            Some('R') => changes.insert(0, Change::new(ChangeKind::Renamed, "collection", format!("{} → {}", pretty(&before), pretty(&dir)))),
            // The file also lists the items, so it changes along with them.
            Some(_) if changes.iter().all(|c| c.kind == ChangeKind::Edited) => {
                changes.insert(0, Change::new(ChangeKind::Edited, "collection", "Collection details"));
            }
            _ => {}
        }
        if !changes.is_empty() {
            out.push(ChangelogEntry { collection_id, at: at.with_timezone(&Utc), author: author.trim().to_string(), changes });
        }
        dir = before;
    }
    out
}

/// "requests/get-user.request.json" → a request; "folders/users/_folder.json" → a folder.
fn item_of(rel: &str) -> Option<(&'static str, String)> {
    if let Some(folder) = rel.strip_suffix("/_folder.json") {
        Some(("folder", folder.to_string()))
    } else if rel.ends_with(".request.json") {
        Some(("request", rel.to_string()))
    } else {
        None
    }
}

/// Readable name from a file path, for items that are no longer there.
fn pretty(key: &str) -> String {
    let stem = key.rsplit('/').next().unwrap_or(key).trim_end_matches(".request.json");
    stem.replace(['-', '_'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commits_become_changes_and_follow_a_renamed_collection() {
        let names = HashMap::from([
            ("requests/get-person.request.json".to_string(), "Get person".to_string()),
            ("folders/admin".to_string(), "Admin".to_string()),
        ]);
        let log = "\u{1e}Bea\u{1f}2026-03-04T10:00:00+01:00\n\n\
            R100\tcollections/api/collection.json\tcollections/people-api/collection.json\n\
            R080\tcollections/api/requests/get-user.request.json\tcollections/people-api/requests/get-person.request.json\n\
            M\tcollections/other/collection.json\n\
            \u{1e}An\u{1f}2026-03-03T10:00:00Z\n\n\
            M\tcollections/api/collection.json\n\
            A\tcollections/api/folders/admin/_folder.json\n\
            D\tcollections/api/requests/old-one.request.json\n\
            \u{1e}An\u{1f}2026-03-02T10:00:00Z\n\n\
            A\tcollections/api/collection.json\n";
        let log = parse(log, Uuid::nil(), "people-api".into(), &names);
        let says: Vec<_> = log
            .iter()
            .map(|e| format!("{}: {}", e.author, e.changes.iter().map(|c| format!("{} {}", c.name, c.detail())).collect::<Vec<_>>().join("; ")))
            .collect();
        assert_eq!(
            says,
            [
                "Bea: api → people api renamed; get user → Get person request renamed",
                "An: Admin folder added; old one request deleted",
                "An: Collection created",
            ]
        );
    }
}
