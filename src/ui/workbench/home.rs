//! Home, shown when no tab is open, and the Overview page of the workspace.

use dioxus::prelude::*;
use uuid::Uuid;

use super::items::{self, Tool, ToolPage};
use super::server_sync::{active_workspace, open_elsewhere};
use super::state::{ImpexModal, WorkbenchState};
use super::team_pages;
use crate::core::shortcuts::Action;
use crate::core::items::{ItemBody, ItemKind, Overview};
use crate::ui::icons::ActionIcon;

/// One line in a list of things to open.
#[derive(Clone, PartialEq)]
struct Row {
    icon: &'static str,
    name: String,
    hint: String,
    id: Uuid,
    is_request: bool,
}

fn open_row(st: WorkbenchState, r: &Row) {
    if r.is_request { items::open_request(st, r.id) } else { items::open(st, r.id) }
}

#[component]
fn Rows(rows: Vec<Row>, empty: String) -> Element {
    let st = use_context::<WorkbenchState>();
    rsx! {
        if rows.is_empty() { p { class: "hint", "{empty}" } }
        for r in rows {
            button { key: "{r.id}", class: "home-row", onclick: { let r = r.clone(); move |_| open_row(st, &r) },
                ActionIcon { name: r.icon, size: 14 }
                span { class: "side-row-label", "{r.name}" }
                span { class: "hint ws-push", "{r.hint}" }
            }
        }
    }
}

/// Requests sent and items changed last, newest first.
fn recent(st: WorkbenchState) -> Vec<Row> {
    let cols = st.collections.read();
    let mut all: Vec<(chrono::DateTime<chrono::Utc>, Row)> = Vec::new();
    for h in st.history.read().iter() {
        if all.iter().any(|(_, r)| r.id == h.draft.id) || crate::core::find_request_across(&cols, h.draft.id).is_none() {
            continue;
        }
        let path = crate::core::request_path_names(&cols, h.draft.id);
        let hint = path.first().cloned().unwrap_or_default();
        all.push((h.at, Row { icon: "send", name: format!("{} {}", h.method.as_str(), h.draft.name), hint, id: h.draft.id, is_request: true }));
        if all.len() == 8 {
            break;
        }
    }
    for i in st.items.read().iter() {
        if let Some(kind) = i.kind() {
            all.push((i.updated_at, Row { icon: kind.icon(), name: i.name.clone(), hint: kind.label().into(), id: i.id, is_request: false }));
        }
    }
    all.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    all.into_iter().take(8).map(|(_, r)| r).collect()
}

/// Things that wait for the user, with what a click does.
fn attention(st: WorkbenchState) -> Vec<(String, Callback<()>)> {
    let mut out: Vec<(String, Callback<()>)> = Vec::new();
    let cols = st.collections.read();
    let unsaved: Vec<_> = st.open_tabs.read().iter().filter(|d| crate::core::is_draft_dirty(d, &cols)).map(|d| (d.id, d.name.clone())).collect();
    for (id, name) in unsaved.into_iter().take(3) {
        out.push((format!("“{name}” has unsaved changes"), Callback::new(move |()| items::focus_tab(st, id))));
    }
    let unread = team_pages::unread(st);
    if unread > 0 {
        let s = if unread == 1 { "" } else { "s" };
        out.push((format!("{unread} new notification{s}"), Callback::new(move |()| items::open_tool(st, Tool::Notifications))));
    }
    for s in st.schedules.read().iter() {
        let last = st.runs.read().iter().find(|r| r.schedule_id() == Some(s.id)).cloned();
        if last.is_some_and(|r| !r.is_ok()) {
            let id = s.id;
            out.push((format!("The last run of “{}” failed", s.name), Callback::new(move |()| items::open(st, id))));
        }
    }
    if *st.server_status.read() == super::server_sync::ServerStatus::Conflict {
        out.push(("Two people changed the same thing. Choose a version.".into(), Callback::new(move |()| super::server_sync::sync_now(st))));
    }
    out
}

#[component]
pub fn HomePage(on_new: EventHandler<()>) -> Element {
    let st = use_context::<WorkbenchState>();
    let changed = st.app_settings.read().shortcuts.clone();
    let shown = |a: Action| crate::core::shortcuts::shown(&changed, a);
    let mut ask = use_signal(String::new);
    let mut start = move || {
        let text = ask().trim().to_string();
        if !text.is_empty() {
            st.agent_ask.clone().set(Some(text));
            ask.set(String::new());
            items::open_tool(st, Tool::Agent);
        }
    };
    let here = active_workspace(st);
    let current = here.as_ref().map_or("My Workspace".to_string(), |w| w.name.clone());
    let current_id = here.map(|w| w.id).unwrap_or_default();
    let mut others: Vec<(String, String)> = st.server_account.read().iter().flat_map(|a| &a.workspaces).map(|w| (w.id.clone(), w.name.clone())).collect();
    others.insert(0, (String::new(), "My Workspace".into()));
    others.retain(|(id, _)| *id != current_id);
    let waiting = attention(st);
    let recent = recent(st);
    let others: Vec<(&'static str, String, String)> = others.into_iter().map(|(id, n)| (if id.is_empty() { "layers" } else { "users" }, id, n)).collect();
    rsx! {
        div { class: "item-page ws-page home",
            div { class: "home-ask",
                h2 { "{current}" }
                div { class: "ws-row",
                    textarea {
                        rows: 2, class: "grow", aria_label: "Ask Agent Mode", placeholder: "Ask Agent Mode to find, test or change something in this workspace",
                        value: "{ask}",
                        oninput: move |e| ask.set(e.value()),
                        onkeydown: move |e: Event<KeyboardData>| if e.key() == Key::Enter && !e.modifiers().shift() { e.prevent_default(); start(); },
                    }
                    button { class: "btn btn-send", disabled: ask().trim().is_empty(), onclick: move |_| start(), "Ask" }
                }
                div { class: "ws-row wrap",
                    button { class: "btn btn-primary", onclick: move |_| on_new.call(()), ActionIcon { name: "add", size: 13 } "New request" kbd { "{shown(Action::NewTab)}" } }
                    button { class: "btn btn-ghost", onclick: move |_| st.impex_modal.clone().set(Some(ImpexModal::Import { text: String::new() })), "Import" kbd { "{shown(Action::Import)}" } }
                    button { class: "btn btn-ghost", onclick: move |_| st.show_palette.clone().set(true), "Search" kbd { "{shown(Action::Search)}" } }
                    button { class: "btn btn-ghost", onclick: move |_| items::open_tool(st, Tool::Overview), "Workspace overview" }
                    button { class: "btn btn-ghost", onclick: move |_| items::open_tool(st, Tool::Network), "API Network" }
                }
            }
            if !waiting.is_empty() {
                section {
                    h3 { "Needs your attention" }
                    for (i, (text, go)) in waiting.into_iter().enumerate() {
                        button { key: "{i}", class: "home-row", onclick: move |_| go.call(()), ActionIcon { name: "warn", size: 14 } span { class: "side-row-label", "{text}" } }
                    }
                }
            }
            div { class: "home-columns",
                section { h3 { "Recent" } Rows { rows: recent, empty: "Requests you send and items you change show up here." } }
                section { h3 { "Workspaces" }
                    div { class: "home-row", ActionIcon { name: "check", size: 14 } span { "{current}" } span { class: "hint ws-push", "Open now" } }
                    for (icon, id, name) in others {
                        button { key: "{id}", class: "home-row", onclick: { let id = id.clone(); move |_| open_elsewhere(st, &id, None) },
                            ActionIcon { name: icon, size: 14 }
                            span { class: "side-row-label", "{name}" }
                        }
                    }
                    button { class: "link-btn", onclick: move |_| st.show_server.clone().set(true), "Manage workspaces" }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ Overview

fn overview(st: WorkbenchState) -> Overview {
    items::single(st, |b| if let ItemBody::Overview(o) = b { Some(o) } else { None })
}

fn change(st: WorkbenchState, f: impl FnOnce(&mut Overview)) {
    items::edit_single(st, "Overview", ItemBody::Overview(Overview::default()), |b| {
        if let ItemBody::Overview(o) = b {
            f(o);
        }
    });
}

/// Pins or unpins something on the Overview page.
pub fn toggle_pin(st: WorkbenchState, id: Uuid) {
    change(st, |o| if o.pinned.contains(&id) { o.pinned.retain(|p| *p != id) } else { o.pinned.push(id) });
}

/// Everything that can be pinned, or is.
fn named(st: WorkbenchState, id: Uuid) -> Option<Row> {
    let cols = st.collections.read();
    if let Some(c) = cols.iter().find(|c| c.id == id) {
        return Some(Row { icon: "layers", name: c.name.clone(), hint: format!("{} requests", c.request_count()), id, is_request: false });
    }
    if let Some((_, r)) = crate::core::find_request_across(&cols, id) {
        return Some(Row { icon: "send", name: r.name.clone(), hint: crate::core::request_path_names(&cols, id).first().cloned().unwrap_or_default(), id, is_request: true });
    }
    if let Some(e) = st.environments.read().iter().find(|e| e.id == id) {
        return Some(Row { icon: "variable", name: e.name.clone(), hint: "Environment".into(), id, is_request: false });
    }
    let items = st.items.read();
    let i = items.iter().find(|i| i.id == id)?;
    let kind: ItemKind = i.kind()?;
    Some(Row { icon: kind.icon(), name: i.name.clone(), hint: kind.label().into(), id, is_request: false })
}

/// Who changed what, newest first.
fn activity(st: WorkbenchState) -> Vec<(chrono::DateTime<chrono::Utc>, String, Uuid)> {
    let root = items::root_of(st);
    let mut out: Vec<_> = Vec::new();
    for c in st.collections.read().iter() {
        for e in crate::core::changelog::local_entries(&root, c.id).into_iter().take(20) {
            let who = if e.author.is_empty() { items::me(st) } else { e.author };
            let what: Vec<String> = e.changes.iter().take(3).map(|x| format!("{} ({})", x.name, x.detail())).collect();
            let more = e.changes.len().saturating_sub(3);
            let more = if more > 0 { format!(" and {more} more") } else { String::new() };
            out.push((e.at, format!("{who} changed {} in {}{more}", what.join(", "), c.name), c.id));
        }
    }
    for i in st.items.read().iter().filter(|i| i.kind().is_some()) {
        out.push((i.updated_at, format!("{} changed {}", i.owner, i.name), i.id));
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.0));
    out.truncate(25);
    out
}

#[component]
pub fn OverviewPage() -> Element {
    let st = use_context::<WorkbenchState>();
    let o = overview(st);
    let mut editing = use_signal(|| false);
    let tag = use_signal(String::new);
    let mut picking = use_signal(|| false);
    let mut needle = use_signal(String::new);
    let name = active_workspace(st).map_or("My Workspace".to_string(), |w| w.name);
    let pinned: Vec<Row> = o.pinned.iter().filter_map(|id| named(st, *id)).collect();
    let choices: Vec<Row> = if picking() {
        let cols: Vec<Uuid> = st.collections.read().iter().map(|c| c.id).collect();
        let envs: Vec<Uuid> = st.environments.read().iter().map(|e| e.id).collect();
        let rest: Vec<Uuid> = st.items.read().iter().map(|i| i.id).collect();
        let n = needle().to_lowercase();
        cols.into_iter().chain(envs).chain(rest).filter(|id| !o.pinned.contains(id)).filter_map(|id| named(st, id)).filter(|r| r.name.to_lowercase().contains(&n)).take(12).collect()
    } else {
        Vec::new()
    };
    let add_tag = move || {
        let mut tag = tag;
        let t = crate::core::normalize_tag(&tag.take());
        if !t.is_empty() {
            change(st, |o| if !o.tags.contains(&t) { o.tags.push(t) });
        }
    };
    let changed = activity(st);
    rsx! {
        ToolPage { tool: Tool::Overview,
            actions: rsx! { button { class: "btn btn-ghost", aria_pressed: if editing() { "true" } else { "false" }, onclick: move |_| editing.toggle(), if editing() { "Done" } else { "Edit" } } },
            h2 { "{name}" }
            if editing() {
                items::Field { label: "Summary", input { r#type: "text", placeholder: "One line about this workspace", value: "{o.summary}", oninput: move |e| change(st, |o| o.summary = e.value()) } }
                items::Field { label: "Description", hint: "Markdown works here.", textarea { rows: 10, value: "{o.description}", oninput: move |e| change(st, |o| o.description = e.value()) } }
            } else {
                if o.summary.is_empty() && o.description.is_empty() { p { class: "hint", "Say what this workspace is for with “Edit”." } }
                if !o.summary.is_empty() { p { class: "overview-summary", "{o.summary}" } }
                crate::ui::markdown::Markdown { text: o.description.clone() }
            }
            div { class: "ws-row wrap", aria_label: "Tags", role: "group",
                for t in o.tags.clone() {
                    span { key: "{t}", class: "ws-pill", "{t}"
                        if editing() { button { class: "btn-icon", title: "Remove {t}", aria_label: "Remove {t}", onclick: { let t = t.clone(); move |_| { let t = t.clone(); change(st, |o| o.tags.retain(|x| *x != t)) } }, ActionIcon { name: "close", size: 11 } } }
                    }
                }
                if editing() {
                    input { r#type: "text", placeholder: "Add a tag", aria_label: "Add a tag", value: "{tag}", oninput: move |e| tag.clone().set(e.value()), onkeydown: move |e: Event<KeyboardData>| if e.key() == Key::Enter { add_tag() }, onblur: move |_| add_tag() }
                }
            }
            div { class: "home-columns",
                section {
                    div { class: "ws-row", h3 { "Pinned" } button { class: "link-btn ws-push", onclick: move |_| picking.toggle(), if picking() { "Done" } else { "Add" } } }
                    if picking() {
                        input { r#type: "text", placeholder: "Find something to pin", aria_label: "Find something to pin", value: "{needle}", oninput: move |e| needle.set(e.value()) }
                        for r in choices {
                            button { key: "{r.id}", class: "home-row", onclick: move |_| toggle_pin(st, r.id), ActionIcon { name: "pin", size: 13 } span { class: "side-row-label", "{r.name}" } span { class: "hint ws-push", "{r.hint}" } }
                        }
                    }
                    if pinned.is_empty() && !picking() { p { class: "hint", "Pin what people should find first." } }
                    for r in pinned {
                        div { key: "p-{r.id}", class: "ws-row",
                            button { class: "home-row grow", onclick: { let r = r.clone(); move |_| open_row(st, &r) }, ActionIcon { name: r.icon, size: 14 } span { class: "side-row-label", "{r.name}" } span { class: "hint ws-push", "{r.hint}" } }
                            button { class: "btn-icon", title: "Unpin", aria_label: "Unpin {r.name}", onclick: move |_| toggle_pin(st, r.id), ActionIcon { name: "close", size: 12 } }
                        }
                    }
                }
                section {
                    h3 { "Recent activity" }
                    if changed.is_empty() { p { class: "hint", "No changes yet." } }
                    for (i, (at, text, id)) in changed.into_iter().enumerate() {
                        button { key: "{i}", class: "home-row", onclick: move |_| items::open(st, id), span { class: "activity-text", "{text}" } span { class: "hint ws-push", "{super::item_pages::when(at)}" } }
                    }
                }
            }
        }
    }
}
