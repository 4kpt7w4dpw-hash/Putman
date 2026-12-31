//! Changelog of a collection in the right sidebar.

use chrono::{DateTime, Local, NaiveDate, Utc};
use dioxus::prelude::*;
use uuid::Uuid;

use super::state::WorkbenchState;
use crate::core::{changelog, ChangelogEntry};
use crate::ui::icons::ActionIcon;

/// Entries shown before "Show more".
const PAGE: usize = 30;

pub fn entry_time(at: DateTime<Utc>, format: &str) -> String {
    at.with_timezone(&Local).format(format).to_string()
}

/// The log of `collection_id`, read again after every save and sync.
pub fn use_changelog(st: WorkbenchState, collection_id: Uuid) -> Resource<Vec<ChangelogEntry>> {
    use_resource(use_reactive!(|(collection_id,)| {
        let _ = ((st.changelog_rev)(), (st.cloud_busy)(), (st.data_root)());
        let commits = st.commits_dir();
        let root = std::path::PathBuf::from(&*st.data_root.peek());
        async move {
            tokio::task::spawn_blocking(move || {
                let mut log = commits.map(|dir| crate::core::cloud_sync::collection_commits(&dir, collection_id)).unwrap_or_default();
                // Changes from before the workspace was synced are only in the local log.
                let first = log.last().map(|e| e.at);
                log.extend(changelog::local_entries(&root, collection_id).into_iter().filter(|e| first.is_none_or(|f| e.at < f)));
                log
            })
            .await
            .unwrap_or_default()
        }
    }))
}

#[component]
pub fn ChangelogPanel(st: WorkbenchState, collection_id: Uuid) -> Element {
    let mut log = use_changelog(st, collection_id);
    let mut limit = use_signal(|| PAGE);
    let synced = st.commits_dir().is_some();
    let guard = log.read();
    let entries: &[ChangelogEntry] = guard.as_deref().unwrap_or_default();
    let today = Local::now().date_naive();
    let mut days: Vec<(NaiveDate, Vec<&ChangelogEntry>)> = Vec::new();
    for e in entries.iter().take(limit()) {
        let day = e.at.with_timezone(&Local).date_naive();
        match days.last_mut() {
            Some((d, list)) if *d == day => list.push(e),
            _ => days.push((day, vec![e])),
        }
    }

    rsx! {
        div { class: "right-panel-body changelog",
            div { class: "changelog-head",
                p { class: "hint",
                    if synced {
                        "Read from the synced commits. New edits show up after the next sync."
                    } else {
                        "Edits made on this computer."
                    }
                }
                button {
                    class: "btn-icon",
                    title: "Refresh",
                    aria_label: "Refresh changelog",
                    onclick: move |_| log.restart(),
                    ActionIcon { name: "refresh", size: 13 }
                }
            }
            if guard.is_some() && entries.is_empty() {
                p { class: "hint", "No changes recorded yet." }
            }
            for (day, list) in days {
                h4 { key: "{day}", class: "right-doc-sub", "{crate::ui::sidebar_history::day_label(day, today)}" }
                for (i, e) in list.into_iter().enumerate() {
                    article { key: "{day}-{i}", class: "changelog-entry",
                        header {
                            strong { if e.author.is_empty() { "You" } else { "{e.author}" } }
                            time { class: "hint", datetime: "{e.at.to_rfc3339()}", {entry_time(e.at, "%-I:%M %p")} }
                        }
                        p { class: "hint", "{e.changes.len()} change" if e.changes.len() != 1 { "s" } " made" }
                        ul {
                            for (j, c) in e.changes.iter().enumerate() {
                                li { key: "{j}", strong { "{c.name}" } " {c.detail()}" }
                            }
                        }
                    }
                }
            }
            if entries.len() > limit() {
                button { class: "link-btn", onclick: move |_| limit += PAGE, "Show more" }
            }
        }
    }
}
