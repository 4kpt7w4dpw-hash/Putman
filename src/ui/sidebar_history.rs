//! Sidebar request history panel — extracted from `sidebar.rs`.
//! Supports reopening, replaying, comparing two calls, saving to a collection or as an example,
//! deleting several entries and clearing everything.

use chrono::{Datelike, NaiveDate};
use std::collections::HashSet;

use dioxus::prelude::*;
use uuid::Uuid;

use crate::core::{previous_call, HistoryEntry, RequestProtocol};
use super::icons::ActionIcon;
use super::sidebar::{SidebarAction, SidebarEvent};
use super::workbench::method_class;

/// "Today", "Yesterday" or a long date, the way Postman groups its history.
pub(crate) fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    match (today - day).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ if day.year() == today.year() => day.format("%B %-d").to_string(),
        _ => day.format("%B %-d, %Y").to_string(),
    }
}

fn matches_query(entry: &HistoryEntry, query: &str) -> bool {
    query.is_empty()
        || entry.url.to_lowercase().contains(query)
        || entry.method.as_str().to_lowercase().contains(query)
}

#[component]
pub fn SidebarHistory(
    history: Signal<Vec<HistoryEntry>>,
    active_collection_id: Option<Uuid>,
    /// Responses are kept with new entries.
    save_responses: bool,
    on_event: EventHandler<SidebarEvent>,
) -> Element {
    let mut query = use_signal(String::new);
    let mut selected = use_signal(HashSet::<Uuid>::new);
    let mut last = use_signal(|| None::<Uuid>);
    let mut folded = use_signal(HashSet::<NaiveDate>::new);
    let mut menu_open = use_signal(|| false);
    let mut shown = use_signal(Vec::<Uuid>::new);
    let q = query().trim().to_lowercase();
    let today = chrono::Local::now().date_naive();
    let history_guard = history.read();
    let mut groups: Vec<(NaiveDate, Vec<&HistoryEntry>)> = Vec::new();
    for entry in history_guard.iter().filter(|e| matches_query(e, &q)) {
        let day = entry.at.with_timezone(&chrono::Local).date_naive();
        match groups.last_mut() {
            Some((d, list)) if *d == day => list.push(entry),
            _ => groups.push((day, vec![entry])),
        }
    }
    let ids: Vec<Uuid> = groups.iter().filter(|(d, _)| !folded.read().contains(d)).flat_map(|(_, l)| l.iter().map(|e| e.id)).collect();
    if *shown.peek() != ids {
        shown.set(ids);
    }
    let mut toggle = move |id: Uuid| {
        selected.with_mut(|s| {
            if !s.remove(&id) {
                s.insert(id);
            }
        });
        last.set(Some(id));
    };
    // Only what still exists and matches the filter counts as picked.
    let picked: Vec<Uuid> = groups.iter().flat_map(|(_, l)| l.iter()).map(|e| e.id).filter(|id| selected.read().contains(id)).collect();
    let picked_delete = picked.clone();
    let picked_compare = picked.clone();

    rsx! {
        div { class: "side-search-row",
            input {
                class: "sidebar-search",
                r#type: "search",
                placeholder: "Filter history",
                aria_label: "Filter history",
                value: "{query}",
                oninput: move |evt: Event<FormData>| query.set(evt.value()),
            }
            div { class: "history-more",
                button {
                    class: "btn-icon",
                    title: "History options",
                    aria_label: "History options",
                    aria_haspopup: "menu",
                    onclick: move |_| menu_open.set(!menu_open()),
                    ActionIcon { name: "more", size: 15 }
                }
                if menu_open() {
                    div { class: "tag-backdrop", onclick: move |_| menu_open.set(false) }
                    div { class: "history-menu", role: "menu",
                        button {
                            class: "menu-item",
                            role: "menuitemcheckbox",
                            aria_checked: if save_responses { "true" } else { "false" },
                            title: "Keep the response of each request you send, so you can open and compare it later",
                            onclick: move |_| {
                                menu_open.set(false);
                                on_event.call(SidebarEvent::new(SidebarAction::ToggleHistoryResponses, None, None));
                            },
                            span { "Save responses" }
                            if save_responses {
                                ActionIcon { name: "check", size: 13 }
                            }
                        }
                        button {
                            class: "menu-item danger",
                            disabled: history_guard.is_empty(),
                            onclick: move |_| {
                                menu_open.set(false);
                                on_event.call(SidebarEvent::new(SidebarAction::ClearHistory, None, None));
                            },
                            "Clear history…"
                        }
                    }
                }
            }
        }
        if !picked.is_empty() {
            div { class: "history-picked", role: "toolbar", aria_label: "Selected history",
                span { "{picked.len()} selected" }
                button {
                    class: "btn-icon",
                    title: if picked.len() == 2 { "Compare the two calls" } else { "Pick two calls to compare" },
                    aria_label: "Compare",
                    disabled: picked.len() != 2,
                    onclick: move |_| {
                        on_event.call(SidebarEvent::batch(SidebarAction::CompareHistory, picked_compare.clone(), None));
                        selected.write().clear();
                    },
                    ActionIcon { name: "diff", size: 14 }
                }
                button {
                    class: "btn-icon",
                    title: "Delete selected",
                    aria_label: "Delete selected",
                    onclick: move |_| {
                        on_event.call(SidebarEvent::batch(SidebarAction::DeleteHistory, picked_delete.clone(), None));
                        selected.write().clear();
                    },
                    ActionIcon { name: "delete", size: 14 }
                }
                button {
                    class: "btn-icon",
                    title: "Clear selection",
                    aria_label: "Clear selection",
                    onclick: move |_| selected.write().clear(),
                    ActionIcon { name: "close", size: 14 }
                }
            }
        }
        if history_guard.is_empty() {
            div { class: "side-empty",
                p { class: "side-empty-title", "You haven't sent any requests" }
                p { "Requests you send show up here." }
            }
        } else if groups.is_empty() {
            div { class: "side-empty",
                p { "No requests match your filter." }
            }
        } else {
            div { class: "side-scroll history-list",
                for (day, entries) in groups {
                    {
                        let is_folded = folded.read().contains(&day);
                        let day_ids: Vec<Uuid> = entries.iter().map(|e| e.id).collect();
                        let label = day_label(day, today);
                        let fold_icon = if is_folded { "chevron-right" } else { "chevron-down" };
                        rsx! {
                            div { key: "day-{day}", class: "history-day",
                                button {
                                    class: "history-day-name",
                                    aria_expanded: if is_folded { "false" } else { "true" },
                                    onclick: move |_| {
                                        folded.with_mut(|f| {
                                            if !f.remove(&day) {
                                                f.insert(day);
                                            }
                                        });
                                    },
                                    ActionIcon { name: fold_icon, size: 14 }
                                    "{label}"
                                }
                                button {
                                    class: "btn-icon",
                                    title: "Delete requests from {label}",
                                    aria_label: "Delete requests from {label}",
                                    onclick: move |_| on_event.call(SidebarEvent::batch(SidebarAction::DeleteHistory, day_ids.clone(), None)),
                                    ActionIcon { name: "delete", size: 13 }
                                }
                            }
                        }
                    }
                    if !folded.read().contains(&day) {
                        for entry in entries {
                            {
                                let id = entry.id;
                                let method = entry.method;
                                let url = entry.url.clone();
                                let has_body = entry.response_example.is_some();
                                let has_previous = previous_call(&history_guard, id).is_some();
                                let status = super::history_compare::status_text(entry);
                                let when = entry.at.with_timezone(&chrono::Local).format("%H:%M:%S").to_string();
                                let is_picked = selected.read().contains(&id);
                                rsx! {
                                    div { key: "{id}", class: if is_picked { "history-row picked" } else { "history-row" },
                                        input {
                                            r#type: "checkbox",
                                            class: "tree-checkbox",
                                            title: "Select",
                                            aria_label: "Select {url}",
                                            checked: is_picked,
                                            onclick: move |evt| evt.stop_propagation(),
                                            onchange: move |_| toggle(id),
                                        }
                                        button {
                                            class: "history-main",
                                            title: "{entry.url}\n{status} · {when}",
                                            // ⌘ or Shift picks rows, the way the collections tree does.
                                            onclick: move |evt: MouseEvent| {
                                                let keys = evt.modifiers();
                                                if keys.shift() {
                                                    let ids = shown.peek().clone();
                                                    let from = last().and_then(|l| ids.iter().position(|i| *i == l));
                                                    if let (Some(a), Some(b)) = (from, ids.iter().position(|i| *i == id)) {
                                                        selected.with_mut(|s| s.extend(ids[a.min(b)..=a.max(b)].iter().copied()));
                                                    } else {
                                                        toggle(id);
                                                    }
                                                } else if keys.meta() || keys.ctrl() || !selected.peek().is_empty() {
                                                    toggle(id);
                                                } else {
                                                    on_event.call(SidebarEvent::new(SidebarAction::OpenHistory, Some(id), None));
                                                }
                                            },
                                            if entry.draft.protocol != RequestProtocol::Http {
                                                span { class: "method-badge method-{entry.draft.protocol.badge_class()}",
                                                    "{entry.draft.protocol.badge_label()}"
                                                }
                                            } else {
                                                span { class: "method-badge method-{method_class(method)}",
                                                    "{method.as_str()}"
                                                }
                                            }
                                            span { class: "tree-label", "{url}" }
                                        }
                                        button {
                                            class: "btn-icon",
                                            title: "Replay request immediately",
                                            aria_label: "Replay",
                                            onclick: move |_| on_event.call(SidebarEvent::new(
                                                SidebarAction::ReplayHistory,
                                                Some(id),
                                                None,
                                            )),
                                            ActionIcon { name: "play", size: 14 }
                                        }
                                        if has_previous {
                                            button {
                                                class: "btn-icon",
                                                title: "Compare with the call before it",
                                                aria_label: "Compare with the call before it",
                                                onclick: move |_| on_event.call(SidebarEvent::new(
                                                    SidebarAction::DiffHistory,
                                                    Some(id),
                                                    None,
                                                )),
                                                ActionIcon { name: "diff", size: 14 }
                                            }
                                        }
                                        button {
                                            class: "btn-icon",
                                            title: "Save to collection",
                                            aria_label: "Save to collection",
                                            onclick: move |_| on_event.call(SidebarEvent::new(
                                                SidebarAction::SaveHistoryToCollection,
                                                Some(id),
                                                active_collection_id,
                                            )),
                                            ActionIcon { name: "save", size: 14 }
                                        }
                                        button {
                                            class: "btn-icon",
                                            disabled: !has_body,
                                            title: if has_body { "Save response as example on matching request" } else { "This response was not saved" },
                                            aria_label: "Save as example",
                                            onclick: move |_| on_event.call(SidebarEvent::new(
                                                SidebarAction::SaveHistoryAsExample,
                                                Some(id),
                                                None,
                                            )),
                                            ActionIcon { name: "duplicate", size: 14 }
                                        }
                                    }
                                }
                            }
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
    fn day_labels() {
        let d = |y, m, day| NaiveDate::from_ymd_opt(y, m, day).unwrap();
        let today = d(2026, 3, 2);
        assert_eq!(day_label(today, today), "Today");
        assert_eq!(day_label(d(2026, 3, 1), today), "Yesterday");
        assert_eq!(day_label(d(2026, 2, 7), today), "February 7");
        assert_eq!(day_label(d(2025, 12, 30), today), "December 30, 2025");
    }
}
