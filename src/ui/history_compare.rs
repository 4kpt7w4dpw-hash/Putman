//! Two calls from History side by side: what was sent and what came back.

use dioxus::prelude::*;
use uuid::Uuid;

use crate::core::{diff_bodies, BodyMode, DiffLine, HistoryEntry};
use crate::ui::{ModalShell, SelectMenu, SelectOption};

const LINES_MAX: usize = 2_000;

pub(crate) fn status_text(e: &HistoryEntry) -> String {
    match (e.status, &e.error) {
        (Some(s), _) => s.to_string(),
        (None, _) => "No response".into(),
    }
}

fn call_label(e: &HistoryEntry) -> String {
    let at = e.at.with_timezone(&chrono::Local).format("%b %-d, %H:%M:%S");
    format!("{at} · {} {} · {}", e.method.as_str(), e.url, status_text(e))
}

fn request_text(e: &HistoryEntry) -> String {
    let d = &e.draft;
    let mut out = format!("{} {}\n", e.method.as_str(), e.url);
    for h in d.headers.iter().filter(|h| h.enabled && !h.key.trim().is_empty()) {
        out.push_str(&format!("{}: {}\n", h.key, h.value));
    }
    let body = match d.body_mode {
        BodyMode::None => String::new(),
        BodyMode::Urlencoded => d.body_urlencoded.iter().filter(|r| r.enabled && !r.key.is_empty()).map(|r| format!("{}={}\n", r.key, r.value)).collect(),
        BodyMode::FormData => d.body_formdata.iter().filter(|r| r.enabled && !r.key.is_empty()).map(|r| format!("{}: {}\n", r.key, r.value)).collect(),
        BodyMode::Binary => d.binary_path.clone(),
        BodyMode::Graphql => format!("{}\n{}", d.graphql_query, d.graphql_variables),
        _ => crate::core::normalize_body_for_diff(&d.body),
    };
    if !body.trim().is_empty() {
        out.push('\n');
        out.push_str(&body);
    }
    out
}

fn headers_text(e: &HistoryEntry) -> Option<String> {
    let mut rows: Vec<String> = e.response_example.as_ref()?.headers.iter().map(|(k, v)| format!("{}: {v}", k.to_lowercase())).collect();
    rows.sort();
    Some(rows.join("\n"))
}

#[component]
fn DiffSection(title: &'static str, old: Option<String>, new: Option<String>) -> Element {
    let (Some(old), Some(new)) = (old, new) else {
        return rsx! {
            h4 { class: "compare-title", "{title}" }
            p { class: "hint", "One of these calls has no saved response, so there is nothing to compare here." }
        };
    };
    let (lines, stats) = diff_bodies(&old, &new);
    let total = lines.len();
    rsx! {
        h4 { class: "compare-title",
            "{title}"
            if stats.added + stats.removed > 0 {
                span { class: "diff-badge diff-badge-add", "+{stats.added}" }
                span { class: "diff-badge diff-badge-del", "-{stats.removed}" }
            }
        }
        if stats.added + stats.removed == 0 {
            p { class: "hint", "No differences." }
        } else {
            div { class: "response-diff-lines",
                for (i, line) in lines.into_iter().take(LINES_MAX).enumerate() {
                    {
                        let (class, sign, text) = match line {
                            DiffLine::Same(t) => ("diff-line diff-line-same", " ", t),
                            DiffLine::Add(t) => ("diff-line diff-line-add", "+", t),
                            DiffLine::Del(t) => ("diff-line diff-line-del", "-", t),
                        };
                        rsx! {
                            div { key: "{i}", class,
                                span { class: "diff-sign", "{sign}" }
                                span { class: "diff-text", "{text}" }
                            }
                        }
                    }
                }
            }
            if total > LINES_MAX {
                p { class: "hint", "Showing the first {LINES_MAX} of {total} lines." }
            }
        }
    }
}

#[component]
pub fn HistoryCompare(
    history: Signal<Vec<HistoryEntry>>,
    /// Older call first.
    pair: Signal<Option<(Uuid, Uuid)>>,
    on_open: EventHandler<Uuid>,
) -> Element {
    let mut pair = pair;
    let Some((old_id, new_id)) = pair() else { return rsx! {} };
    let list = history.read();
    let find = |id: Uuid| list.iter().find(|h| h.id == id).cloned();
    let (Some(old), Some(new)) = (find(old_id), find(new_id)) else { return rsx! {} };
    let options: Vec<SelectOption> = list.iter().map(|h| SelectOption::new(h.id.to_string(), call_label(h))).collect();
    let time = match (old.elapsed_ms, new.elapsed_ms) {
        (Some(a), Some(b)) => format!("{a} ms → {b} ms"),
        _ => "—".into(),
    };
    let status = if status_text(&old) == status_text(&new) { status_text(&new) } else { format!("{} → {}", status_text(&old), status_text(&new)) };
    let body = |e: &HistoryEntry| e.response_example.as_ref().map(|r| r.body.clone());

    rsx! {
        ModalShell {
            title: "Compare two calls".to_string(),
            class: "compare-modal".to_string(),
            z_index: 2400,
            on_close: move |_| pair.set(None),
            div { class: "modal-body compare-body",
                div { class: "compare-picks",
                    for (label, sign, id, first) in [("Before", "-", old_id, true), ("After", "+", new_id, false)] {
                        div { key: "{label}", class: "compare-pick",
                            span { class: if first { "compare-side del" } else { "compare-side add" }, "{sign} {label}" }
                            SelectMenu {
                                aria_label: "{label}",
                                value: id.to_string(),
                                on_change: move |v: String| {
                                    if let Ok(v) = Uuid::parse_str(&v) {
                                        pair.set(Some(if first { (v, new_id) } else { (old_id, v) }));
                                    }
                                },
                                options: options.clone(),
                            }
                            button {
                                class: "btn btn-ghost",
                                onclick: move |_| {
                                    pair.set(None);
                                    on_open.call(id);
                                },
                                "Open"
                            }
                        }
                    }
                }
                div { class: "compare-facts",
                    span { "Status " strong { "{status}" } }
                    span { "Time " strong { "{time}" } }
                }
                DiffSection { title: "Request", old: Some(request_text(&old)), new: Some(request_text(&new)) }
                DiffSection { title: "Response body", old: body(&old), new: body(&new) }
                DiffSection { title: "Response headers", old: headers_text(&old), new: headers_text(&new) }
            }
        }
    }
}
