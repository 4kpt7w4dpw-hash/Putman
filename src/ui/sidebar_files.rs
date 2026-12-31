//! "Local Files" sidebar tab: browse the folder linked to this workspace.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use dioxus::prelude::*;

use super::icons::ActionIcon;

const MAX_ENTRIES: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRow {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub depth: usize,
}

/// Folders first, then files, both by name. `.git` and Finder metadata are left out.
fn list_dir(dir: &Path, depth: usize) -> Vec<FileRow> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut rows: Vec<FileRow> = read
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".git" || name == ".DS_Store" {
                return None;
            }
            Some(FileRow {
                is_dir: entry.file_type().map(|t| t.is_dir()).unwrap_or(false),
                path: entry.path(),
                name,
                depth,
            })
        })
        .collect();
    rows.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    rows.truncate(MAX_ENTRIES);
    rows
}

/// Visible rows for `root`, opening only the folders in `open`.
pub fn visible_files(root: &Path, open: &HashSet<PathBuf>) -> Vec<FileRow> {
    fn walk(dir: &Path, depth: usize, open: &HashSet<PathBuf>, out: &mut Vec<FileRow>) {
        for row in list_dir(dir, depth) {
            if out.len() >= MAX_ENTRIES {
                return;
            }
            let descend = row.is_dir && open.contains(&row.path);
            let path = row.path.clone();
            out.push(row);
            if descend {
                walk(&path, depth + 1, open, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, 0, open, &mut out);
    out
}

#[component]
pub fn SidebarFiles(
    root: Option<PathBuf>,
    on_link: EventHandler<()>,
    on_open: EventHandler<PathBuf>,
) -> Element {
    let mut open = use_signal(HashSet::<PathBuf>::new);
    let mut refresh = use_signal(|| 0u32);
    let _ = refresh();

    let Some(root) = root.filter(|r| r.is_dir()) else {
        return rsx! {
            div { class: "side-empty",
                p { class: "side-empty-title", "No folder connected" }
                p { "Open a local folder to keep collections and environments as files, next to your code." }
                button { class: "btn btn-ghost", onclick: move |_| on_link.call(()), "Open folder…" }
            }
        };
    };

    let rows = visible_files(&root, &open());
    let root_name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string());
    let root_open = root.clone();

    rsx! {
        div { class: "side-section-head",
            span { class: "side-section-label", title: "{root.display()}", "{root_name}" }
            div { class: "side-section-actions",
                button {
                    class: "btn-icon",
                    title: "Refresh",
                    aria_label: "Refresh files",
                    onclick: move |_| refresh += 1,
                    ActionIcon { name: "refresh", size: 13 }
                }
                button {
                    class: "btn-icon",
                    title: "Show folder in file manager",
                    aria_label: "Show folder in file manager",
                    onclick: move |_| on_open.call(root_open.clone()),
                    ActionIcon { name: "arrow-up-right", size: 13 }
                }
            }
        }
        div { class: "side-scroll",
            if rows.is_empty() {
                p { class: "hint", "This folder is empty." }
            }
            for row in rows {
                {
                    let pad = 8 + row.depth * 14;
                    let path = row.path.clone();
                    let is_dir = row.is_dir;
                    let is_open = is_dir && open.read().contains(&row.path);
                    let chevron = if is_open { "chevron-down" } else { "chevron-right" };
                    let icon = if is_dir { "folder" } else { "file" };
                    rsx! {
                        button {
                            key: "{row.path.display()}",
                            class: "side-row",
                            style: "padding-left: {pad}px;",
                            title: "{row.path.display()}",
                            onclick: move |_| {
                                if is_dir {
                                    let mut set = open();
                                    if !set.remove(&path) {
                                        set.insert(path.clone());
                                    }
                                    open.set(set);
                                } else {
                                    on_open.call(path.clone());
                                }
                            },
                            span { class: "side-row-chevron",
                                if is_dir {
                                    ActionIcon { name: chevron, size: 13 }
                                }
                            }
                            ActionIcon { name: icon, size: 13 }
                            span { class: "side-row-label", "{row.name}" }
                        }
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
    fn lists_folders_first_and_only_opens_expanded_ones() {
        let root = std::env::temp_dir().join(format!("putman-files-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("b/inner")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("a.json"), "{}").unwrap();
        std::fs::write(root.join("b/req.json"), "{}").unwrap();

        let names = |rows: Vec<FileRow>| -> Vec<(String, usize)> {
            rows.into_iter().map(|r| (r.name, r.depth)).collect()
        };
        let closed = names(visible_files(&root, &HashSet::new()));
        assert_eq!(closed, vec![("b".into(), 0), ("a.json".into(), 0)]);

        let open = HashSet::from([root.join("b")]);
        let opened = names(visible_files(&root, &open));
        assert_eq!(
            opened,
            vec![
                ("b".into(), 0),
                ("inner".into(), 1),
                ("req.json".into(), 1),
                ("a.json".into(), 0)
            ]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
