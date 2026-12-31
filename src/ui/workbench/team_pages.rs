//! Pages that need a sync server: links, shared vault, pull requests, notifications and usage.

use std::future::Future;

use dioxus::prelude::*;
use uuid::Uuid;

use super::items::{self, Field, Tool, ToolPage};
use super::server_sync::{active_workspace, open_elsewhere, open_workspace, sync_now};
use super::state::WorkbenchState;
use crate::core::sync_server::{self as api, Member, Result, Role, ServerError};
use crate::core::sync_team::{self as team, Link, LinkContent, Pull, SharedSecret};
use crate::core::{RequestDraft, ResponseView};
use crate::ui::icons::ActionIcon;
use crate::ui::patch_view::PatchView;
use crate::ui::{ModalShell, SelectMenu, SelectOption, ToastLevel};

pub fn date(epoch: i64) -> String {
    chrono::DateTime::from_timestamp(epoch, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%b %-d, %Y, %H:%M").to_string())
        .unwrap_or_default()
}

/// Runs a call, reports what went wrong, and carries on when it worked.
pub fn act<T: 'static>(mut st: WorkbenchState, work: impl Future<Output = Result<T>> + 'static, then: impl FnOnce(T) + 'static) {
    spawn(async move {
        match work.await {
            Ok(value) => then(value),
            Err(e) => {
                if e == ServerError::SignedOut {
                    st.server_account.set(None);
                }
                st.notify(e.to_string(), ToastLevel::Error);
            }
        }
    });
}

/// Shown instead of a page that needs an account.
#[component]
pub fn SignInFirst(what: String) -> Element {
    let st = use_context::<WorkbenchState>();
    rsx! {
        div { class: "ws-empty",
            p { "{what}" }
            button { class: "btn btn-send", onclick: move |_| st.show_server.clone().set(true), "Sign in to a server" }
        }
    }
}

#[component]
fn Loaded<T: Clone + PartialEq + 'static>(value: Resource<Result<T>>, view: Callback<T, Element>) -> Element {
    let mut value = value;
    let shown = match &*value.read() {
        None => rsx! { crate::ui::loading::SkeletonBars { n: 4 } },
        Some(Ok(v)) => view.call(v.clone()),
        Some(Err(e)) => rsx! {
            div { class: "ws-empty", role: "alert",
                p { "{e}" }
                button { class: "btn btn-ghost", onclick: move |_| value.restart(), "Try again" }
            }
        },
    };
    rsx! { {shown} }
}

/// Button that asks once more before it acts.
#[component]
pub fn SureButton(label: String, sure: String, on_yes: EventHandler<()>) -> Element {
    let mut asked = use_signal(|| false);
    rsx! {
        button {
            class: if asked() { "btn btn-ghost danger" } else { "btn btn-ghost" },
            r#type: "button",
            onclick: move |_| if asked() { asked.set(false); on_yes.call(()) } else { asked.set(true) },
            onblur: move |_| asked.set(false),
            if asked() { "{sure}" } else { "{label}" }
        }
    }
}

// ------------------------------------------------------------------ Share dialog

/// Something about to be shared.
#[derive(Clone, PartialEq)]
pub struct ShareAsk {
    /// "docs", "collection", "response" or "monitor".
    pub kind: &'static str,
    /// Identifies what it was made from, so a link can be updated later.
    pub source: String,
    pub title: String,
    pub content_type: &'static str,
    pub content: String,
    pub file_name: String,
}

const ENDS: [(&str, &str); 5] = [("7", "In 7 days"), ("30", "In 30 days"), ("90", "In 90 days"), ("365", "In a year"), ("0", "Never")];

/// Saves text to a file the user picks.
pub fn save_text(st: WorkbenchState, name: String, text: String) {
    spawn(async move {
        let Some(file) = rfd::AsyncFileDialog::new().set_file_name(&name).save_file().await else { return };
        match std::fs::write(file.path(), text) {
            Ok(()) => st.notify(format!("Saved {}", file.file_name()), ToastLevel::Success),
            Err(e) => st.notify(format!("Could not save the file: {e}"), ToastLevel::Error),
        }
    });
}

/// Collection as a file for a link: without the values of secrets.
pub fn share_collection(mut st: WorkbenchState, id: Uuid) {
    let Some(col) = st.collections.peek().iter().find(|c| c.id == id).cloned() else { return };
    match crate::core::export_collection_v21(&crate::core::collection_without_secrets(&col)) {
        Ok(content) => st.share.set(Some(ShareAsk {
            kind: "collection",
            source: id.to_string(),
            file_name: format!("{}.postman_collection.json", col.name),
            title: col.name,
            content_type: "application/json",
            content,
        })),
        Err(e) => st.notify(format!("Could not export the collection: {e}"), ToastLevel::Error),
    }
}

/// Page with one response. Credentials do not belong on it: the values of headers and of query
/// parameters that look like one are hidden, and cookies are left out.
fn response_html(draft: &RequestDraft, view: &ResponseView) -> String {
    use crate::core::cloud_sync::looks_like_secret_key as secret;
    let esc = crate::core::doc_gen::html_escape;
    let sent = if view.resolved_url.is_empty() { &draft.url } else { &view.resolved_url };
    let url = match url::Url::parse(sent) {
        Ok(mut u) => {
            let _ = u.set_password(None);
            let _ = u.set_username("");
            if u.query().is_some() {
                let rest: Vec<(String, String)> = u.query_pairs().map(|(k, v)| (k.to_string(), if secret(&k) || k.eq_ignore_ascii_case("key") { "hidden".into() } else { v.to_string() })).collect();
                u.query_pairs_mut().clear().extend_pairs(rest);
            }
            u.to_string()
        }
        Err(_) => draft.url.clone(),
    };
    let headers: String = view
        .headers
        .iter()
        .filter(|(k, _)| !k.eq_ignore_ascii_case("set-cookie"))
        .map(|(k, v)| format!("<tr><td>{}</td><td>{}</td></tr>", esc(k), if secret(k) { "hidden".into() } else { esc(v) }))
        .collect();
    let body = crate::core::beautify_json_body(&view.body).unwrap_or_else(|| view.body.clone());
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"UTF-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{name}</title><style>:root{{color-scheme:light dark}}body{{font:14px/1.5 system-ui,sans-serif;max-width:1000px;margin:0 auto;padding:24px}}pre{{overflow:auto;padding:12px;border:1px solid #8884;border-radius:4px;font-size:12px}}td{{padding:4px 12px 4px 0;vertical-align:top;overflow-wrap:anywhere}}code{{overflow-wrap:anywhere}}</style></head><body><h1>{name}</h1><p><b>{method}</b> <code>{url}</code></p><p><b>{status} {text}</b> · {ms} ms · {size} bytes</p><h2>Body</h2><pre>{body}</pre><details><summary>Headers</summary><table>{headers}</table></details></body></html>\n",
        name = esc(&draft.name),
        method = draft.method.as_str(),
        url = esc(&url),
        status = view.status,
        text = esc(&view.status_text),
        ms = view.elapsed_ms,
        size = view.body.len(),
        body = esc(&body),
    )
}

pub fn share_response(st: WorkbenchState, draft: &RequestDraft, view: &ResponseView) {
    st.share.clone().set(Some(ShareAsk {
        kind: "response",
        source: draft.id.to_string(),
        title: format!("{} - {} response", draft.name, view.status),
        content_type: "text/html",
        content: response_html(draft, view),
        file_name: format!("{} response.html", draft.name),
    }));
}

#[component]
pub fn ShareDialog(ask: ShareAsk) -> Element {
    let st = use_context::<WorkbenchState>();
    let close = move || st.share.clone().set(None);
    let signed_in = st.server_account.read().is_some();
    let ws = active_workspace(st);
    let scope = ws.as_ref().map(|w| w.id.clone()).unwrap_or_default();
    let mut title = use_signal(|| ask.title.clone());
    let mut days = use_signal(|| "30".to_string());
    let mut made = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let existing = use_resource({
        let (scope, kind, source) = (scope.clone(), ask.kind, ask.source.clone());
        move || {
            let (scope, source) = (scope.clone(), source.clone());
            async move {
                if !signed_in {
                    return Vec::new();
                }
                let all = team::links(&scope).await.unwrap_or_default();
                all.into_iter().filter(|l| l.kind == kind && l.source == source).collect::<Vec<Link>>()
            }
        }
    });
    let content = {
        let ask = ask.clone();
        move || LinkContent { title: title(), content_type: ask.content_type, content: ask.content.clone(), days: days().parse().unwrap_or(30) }
    };
    let create = {
        let (content, ask, scope) = (content.clone(), ask.clone(), scope.clone());
        move |_| {
            let (c, scope, kind, source) = (content(), scope.clone(), ask.kind, ask.source.clone());
            busy.set(true);
            act(st, async move { let r = team::create_link(&scope, kind, &source, &c).await; busy.set(false); r }, move |url| made.set(Some(url)));
        }
    };
    let (file_name, text) = (ask.file_name.clone(), ask.content.clone());
    let size = (ask.content.len() / 1024).max(1);
    rsx! {
        ModalShell { title: format!("Share {}", ask.title), z_index: 2400, on_close: move |_| close(),
            div { class: "modal-body ws-form",
                if let Some(url) = made() {
                    p { "Anyone with this link can open it:" }
                    div { class: "srv-code",
                        code { "{url}" }
                        button { class: "btn btn-tag", onclick: { let url = url.clone(); move |_| { crate::ui::copy_to_clipboard(&url); st.notify("Link copied", ToastLevel::Success); } }, "Copy" }
                        button { class: "btn btn-tag", onclick: move |_| crate::core::open_browser_url(&url), "Open" }
                    }
                } else if signed_in {
                    p { class: "hint", "The link shows a copy ({size} KB) of what you have now. Look through it for private data first: everyone with the link can read it." }
                    Field { label: "Title",
                        input { r#type: "text", value: "{title}", oninput: move |e| title.set(e.value()) }
                    }
                    Field { label: "Link ends",
                        SelectMenu { value: days(), aria_label: "Link ends".to_string(), on_change: move |v| days.set(v), options: ENDS.iter().map(|(v, l)| SelectOption::new(*v, *l)).collect::<Vec<_>>() }
                    }
                    for l in existing().unwrap_or_default() {
                        div { key: "{l.id}", class: "ws-row wrap",
                            span { class: "hint", "Shared on {date(l.updated_at)}, opened {l.views} times" }
                            button {
                                class: "btn btn-ghost", disabled: busy(),
                                onclick: {
                                    let (content, l) = (content.clone(), l.clone());
                                    move |_| {
                                        let (c, id, url) = (content(), l.id.clone(), l.url());
                                        act(st, async move { team::update_link(&id, &c).await }, move |()| made.set(Some(url)));
                                    }
                                },
                                "Update this link"
                            }
                        }
                    }
                } else {
                    p { "Links need a PutMan Server. You can save a file and send it yourself." }
                }
            }
            div { class: "modal-actions",
                button { class: "btn btn-ghost", onclick: move |_| save_text(st, file_name.clone(), text.clone()), "Save as file" }
                if made().is_some() {
                    button { class: "btn btn-send", onclick: move |_| close(), "Done" }
                } else if signed_in {
                    button { class: "btn btn-send", disabled: busy() || title().trim().is_empty(), onclick: create, "Create link" }
                } else {
                    button { class: "btn btn-send", onclick: move |_| st.show_server.clone().set(true), "Sign in to a server" }
                }
            }
        }
    }
}

/// All links of this workspace.
#[component]
pub fn SharingPage() -> Element {
    let st = use_context::<WorkbenchState>();
    let signed_in = st.server_account.read().is_some();
    let scope = active_workspace(st).map(|w| w.id).unwrap_or_default();
    let mut links = use_resource(use_reactive!(|(scope, signed_in)| async move {
        if signed_in { team::links(&scope).await } else { Err(ServerError::SignedOut) }
    }));
    rsx! {
        ToolPage { tool: Tool::Sharing,
            if !signed_in {
                SignInFirst { what: "Links to documentation, collections and responses are kept on a PutMan Server." }
            } else {
                p { class: "hint", "Share from the menu of a collection, from its documentation, or from a response. A link opens without an account until it ends or you remove it." }
                Loaded { value: links, view: move |list: Vec<Link>| rsx! {
                    if list.is_empty() { p { class: "ws-empty", "Nothing is shared yet." } }
                    else {
                        table { class: "ws-table",
                            thead { tr { th { "Title" } th { "Kind" } th { "Shared by" } th { "Updated" } th { "Ends" } th { "Opened" } th {} } }
                            tbody {
                                for l in list {
                                    tr { key: "{l.id}",
                                        td { "{l.title}" }
                                        td { "{l.kind}" }
                                        td { "{l.user}" }
                                        td { "{date(l.updated_at)}" }
                                        td { if l.expires_at == 0 { "Never" } else if l.expires_at < chrono::Utc::now().timestamp() { "Ended" } else { "{date(l.expires_at)}" } }
                                        td { "{l.views}" }
                                        td { class: "ws-row",
                                            button { class: "btn btn-ghost", onclick: { let url = l.url(); move |_| { crate::ui::copy_to_clipboard(&url); st.notify("Link copied", ToastLevel::Success); } }, "Copy link" }
                                            button { class: "btn btn-ghost", onclick: { let url = l.url(); move |_| crate::core::open_browser_url(&url) }, "Open" }
                                            SureButton { label: "Remove", sure: "Remove the link?", on_yes: { let id = l.id.clone(); move |()| { let id = id.clone(); act(st, async move { team::delete_link(&id).await }, move |()| links.restart()); } } }
                                        }
                                    }
                                }
                            }
                        }
                    }
                } }
            }
        }
    }
}

// ------------------------------------------------------------------ Shared vault

#[component]
pub fn SharedVaultPage() -> Element {
    let st = use_context::<WorkbenchState>();
    let ws = active_workspace(st);
    let id = ws.as_ref().map(|w| w.id.clone()).unwrap_or_default();
    let can_add = ws.as_ref().is_some_and(|w| w.role.can_edit());
    let scope = id.clone();
    let mut list = use_resource(use_reactive!(|(scope,)| async move { if scope.is_empty() { Ok(Vec::new()) } else { team::secrets(&scope).await } }));
    let mut adding = use_signal(|| false);
    rsx! {
        ToolPage { tool: Tool::SharedVault,
            actions: rsx! { if can_add { button { class: "btn btn-send", onclick: move |_| adding.toggle(), "Add secret" } } },
            if id.is_empty() {
                SignInFirst { what: "A shared vault belongs to a workspace on a PutMan Server. Your own vault stays on this computer." }
            } else {
                p { class: "hint", "Everyone in the workspace sees the names. A value opens only after its owner allows it, and every opening is written to the activity log." }
                if adding() {
                    SecretForm { workspace: id.clone(), on_done: move |saved: bool| { adding.set(false); if saved { list.restart(); } } }
                }
                Loaded { value: list, view: move |all: Vec<SharedSecret>| rsx! {
                    if all.is_empty() { p { class: "ws-empty", "No shared secrets yet." } }
                    for s in all { SecretRow { key: "{s.id}", secret: s, on_change: move |()| list.restart() } }
                } }
            }
        }
    }
}

#[component]
fn SecretForm(#[props(default)] workspace: String, #[props(default)] secret: Option<SharedSecret>, on_done: EventHandler<bool>) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut name = use_signal(|| secret.as_ref().map(|s| s.name.clone()).unwrap_or_default());
    let mut note = use_signal(|| secret.as_ref().map(|s| s.note.clone()).unwrap_or_default());
    let mut value = use_signal(String::new);
    let editing = secret.is_some();
    let hint = if editing { "Leave empty to keep the value" } else { "" };
    let save = move |_| {
        let (ws, secret) = (workspace.clone(), secret.clone());
        act(
            st,
            async move {
                let v = value();
                match secret {
                    Some(s) => team::update_secret(&s.id, &name(), &note(), Some(v.as_str()).filter(|v| !v.is_empty())).await,
                    None => team::add_secret(&ws, &name(), &note(), &v).await,
                }
            },
            move |()| on_done.call(true),
        );
    };
    rsx! {
        div { class: "ws-card ws-form",
            Field { label: "Name", input { r#type: "text", value: "{name}", oninput: move |e| name.set(e.value()) } }
            Field { label: "Value", hint, input { r#type: "password", autocomplete: "off", value: "{value}", oninput: move |e| value.set(e.value()) } }
            Field { label: "What it is for", input { r#type: "text", value: "{note}", oninput: move |e| note.set(e.value()) } }
            div { class: "ws-row",
                button { class: "btn btn-send", disabled: name().trim().is_empty() || (!editing && value().is_empty()), onclick: save, "Save" }
                button { class: "btn btn-ghost", onclick: move |_| on_done.call(false), "Cancel" }
            }
        }
    }
}

#[component]
fn SecretRow(secret: SharedSecret, on_change: EventHandler<()>) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut shown = use_signal(|| None::<String>);
    let mut asking = use_signal(|| false);
    let mut editing = use_signal(|| false);
    let mut reason = use_signal(String::new);
    let id = secret.id.clone();
    let waiting = secret.people.iter().filter(|p| p.status == "pending").count();
    let state = match secret.status.as_str() {
        "granted" => "You have access",
        "pending" => "Waiting for approval",
        "denied" => "Access refused",
        _ => "No access",
    };
    let fetch = {
        let id = id.clone();
        move |then: Callback<String>| {
            let id = id.clone();
            act(st, async move { team::secret_value(&id).await }, move |v| then.call(v));
        }
    };
    let name = secret.name.clone();
    rsx! {
        div { class: "ws-card",
            div { class: "ws-row wrap",
                ActionIcon { name: "key", size: 13 }
                strong { "{secret.name}" }
                span { class: "hint", "{secret.note}" }
                span { class: "hint ws-push", "Added by {secret.owner} · {state}" }
            }
            div { class: "ws-row wrap",
                if secret.status == "granted" {
                    button { class: "btn btn-ghost", onclick: { let fetch = fetch.clone(); move |_| if shown().is_some() { shown.set(None) } else { fetch(Callback::new(move |v| shown.set(Some(v)))) } }, if shown().is_some() { "Hide" } else { "Show" } }
                    button { class: "btn btn-ghost", onclick: { let fetch = fetch.clone(); move |_| fetch(Callback::new(move |v: String| { crate::ui::copy_to_clipboard(&v); st.notify("Value copied", ToastLevel::Success); })) }, "Copy" }
                    button {
                        class: "btn btn-ghost", title: "Use it in requests as {{{{vault:{name}}}}}",
                        onclick: move |_| { let name = name.clone(); fetch(Callback::new(move |v: String| super::vault_page::keep(st, &name, &v))) },
                        "Add to my vault"
                    }
                } else if secret.status != "pending" {
                    button { class: "btn btn-send", onclick: move |_| asking.set(true), "Ask for access" }
                }
                if secret.manages {
                    button { class: "btn btn-ghost", onclick: move |_| editing.toggle(), "Edit" }
                    SureButton { label: "Delete", sure: "Delete for everyone?", on_yes: { let id = id.clone(); move |()| { let id = id.clone(); act(st, async move { team::delete_secret(&id).await }, move |()| on_change.call(())); } } }
                }
            }
            if let Some(v) = shown() { pre { class: "ws-code", "{v}" } }
            if asking() {
                div { class: "ws-row",
                    input { r#type: "text", class: "grow", placeholder: "Why do you need it?", aria_label: "Reason", value: "{reason}", oninput: move |e| reason.set(e.value()) }
                    button { class: "btn btn-send", onclick: { let id = id.clone(); move |_| { let id = id.clone(); act(st, async move { team::ask_secret(&id, &reason()).await }, move |()| { asking.set(false); on_change.call(()) }); } }, "Send" }
                    button { class: "btn btn-ghost", onclick: move |_| asking.set(false), "Cancel" }
                }
            }
            if editing() { SecretForm { secret: secret.clone(), on_done: move |saved: bool| { editing.set(false); if saved { on_change.call(()); } } } }
            if !secret.people.is_empty() {
                details { open: waiting > 0,
                    summary { "People ({secret.people.len()}" if waiting > 0 { ", {waiting} waiting" } ")" }
                    for p in secret.people.clone() {
                        div { key: "{p.id}", class: "ws-row wrap",
                            span { "{p.name}" }
                            span { class: "hint", "{p.status}" if !p.reason.is_empty() { ": {p.reason}" } }
                            for (allow, label) in [(true, "Allow"), (false, "Refuse")] {
                                if (p.status == "granted") != allow && !(p.status == "denied" && !allow) {
                                    button { key: "{label}", class: "btn btn-ghost", onclick: { let (id, user) = (id.clone(), p.id.clone()); move |_| { let (id, user) = (id.clone(), user.clone()); act(st, async move { team::answer_secret(&id, &user, allow).await }, move |()| on_change.call(())); } }, if allow { "Allow" } else if p.status == "granted" { "Take away" } else { "Refuse" } }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ Pull requests

#[component]
pub fn PullsPage() -> Element {
    let st = use_context::<WorkbenchState>();
    let ws = active_workspace(st);
    let id = ws.as_ref().map(|w| w.id.clone()).unwrap_or_default();
    let source = ws.as_ref().map(|w| w.forked_from.clone()).unwrap_or_default();
    let mut tab = use_signal(|| if source.is_empty() { "in".to_string() } else { "fork".to_string() });
    let mut forking = use_signal(|| None::<String>);
    let mut opened = st.open_pull;
    let name = ws.as_ref().map(|w| w.name.clone()).unwrap_or_default();
    // From a fork, the pull requests that matter are those of the workspace it came from.
    let target = if tab() == "out" { source.clone() } else { id.clone() };
    let list = use_resource(use_reactive!(|(target,)| async move { if target.is_empty() { Ok(Vec::new()) } else { team::pulls(&target).await } }));
    let start_fork = {
        let id = id.clone();
        move |_| {
            let id = id.clone();
            let name = forking().unwrap_or_default();
            act(st, async move { team::fork(&id, &name).await }, move |ws| {
                forking.set(None);
                let mut st = st;
                st.server_account.set(api::account());
                if let Some(account) = api::account() {
                    open_workspace(st, &account, &ws, false);
                }
            });
        }
    };
    let tabs = if source.is_empty() { vec![("in", "Pull requests")] } else { vec![("fork", "Compare with source"), ("out", "Pull requests of the source"), ("in", "Pull requests to this fork")] };
    rsx! {
        ToolPage { tool: Tool::PullRequests,
            actions: rsx! { if !id.is_empty() { button { class: "btn btn-ghost", title: "Make your own copy of this workspace, change it, and send the changes back", onclick: move |_| forking.set(Some(format!("{name} copy"))), "Fork this workspace" } } },
            if let Some(n) = forking() {
                div { class: "ws-card ws-row wrap",
                    input { r#type: "text", class: "grow", aria_label: "Name of the fork", value: "{n}", oninput: move |e| forking.set(Some(e.value())) }
                    button { class: "btn btn-send", disabled: n.trim().is_empty(), onclick: start_fork, "Create fork" }
                    button { class: "btn btn-ghost", onclick: move |_| forking.set(None), "Cancel" }
                }
            }
            if id.is_empty() {
                GitHost {}
            } else if let Some(pull) = opened() {
                button { class: "link-btn", onclick: move |_| opened.set(None), "← All pull requests" }
                PullView { id: pull }
            } else {
                items::PageSwitch { value: tab(), options: tabs.into_iter().map(|(k, l)| (k.to_string(), l.to_string())).collect::<Vec<_>>(), on_change: move |v| tab.set(v) }
                if tab() == "fork" {
                    ForkView { fork: id.clone() }
                } else {
                    Loaded { value: list, view: move |all: Vec<Pull>| rsx! {
                        if all.is_empty() { p { class: "ws-empty", "No pull requests yet. Fork the workspace, change the fork, then open one from “Compare with source”." } }
                        for p in all {
                            button { key: "{p.id}", class: "ws-card pull-row", onclick: { let id = p.id.clone(); move |_| opened.set(Some(id.clone())) },
                                PullState { status: p.status.clone() }
                                strong { "{p.title}" }
                                span { class: "hint", "{p.author} from {p.source}, {date(p.created_at)}" }
                                span { class: "hint ws-push", "{p.notes_count} comments" }
                            }
                        }
                    } }
                }
            }
        }
    }
}

/// Workspaces that sync with GitHub or another host make their pull requests there.
#[component]
fn GitHost() -> Element {
    let st = use_context::<WorkbenchState>();
    let remote = st.app_settings.read().cloud_sync.remote_url.clone();
    let page = web_page(&remote);
    rsx! {
        if let Some(page) = page {
            div { class: "ws-empty",
                p { "This workspace syncs with {page}. Pull requests are made and reviewed there." }
                button { class: "btn btn-send", onclick: move |_| crate::core::open_browser_url(&format!("{page}/pulls")), "Open pull requests" }
            }
        } else {
            SignInFirst { what: "Pull requests need a workspace on a PutMan Server or a Git host." }
        }
    }
}

/// Web address of a GitHub remote.
fn web_page(remote: &str) -> Option<String> {
    let path = ["https://github.com/", "git@github.com:", "ssh://git@github.com/"].iter().find_map(|p| remote.trim().strip_prefix(p))?;
    let path = path.trim_end_matches('/').trim_end_matches(".git");
    (path.split('/').count() == 2).then(|| format!("https://github.com/{path}"))
}

#[component]
fn PullState(status: String) -> Element {
    rsx! { span { class: match status.as_str() { "open" => "ws-pill ok", "merged" => "ws-pill", _ => "ws-pill fail" }, "{status}" } }
}

#[component]
fn ReviewerPicker(workspace: String, picked: Vec<String>, #[props(default)] except: String, on_change: EventHandler<Vec<String>>) -> Element {
    let people = use_resource(use_reactive!(|(workspace,)| async move { team::reviewers_of(&workspace).await.unwrap_or_default() }));
    let list: Vec<Member> = people().unwrap_or_default().into_iter().filter(|m| m.id != except).collect();
    rsx! {
        div { class: "ws-row wrap", role: "group", aria_label: "Reviewers",
            if list.is_empty() { span { class: "hint", "Nobody else is in the workspace." } }
            for m in list {
                label { key: "{m.id}", class: "ws-check",
                    input {
                        r#type: "checkbox", checked: picked.contains(&m.id),
                        onchange: { let (picked, id) = (picked.clone(), m.id.clone()); move |e: Event<FormData>| {
                            let mut next: Vec<String> = picked.iter().filter(|p| **p != id).cloned().collect();
                            if e.checked() { next.push(id.clone()); }
                            on_change.call(next);
                        } },
                    }
                    "{m.name}"
                }
            }
        }
    }
}

/// Asks which version wins when both sides changed the same lines.
#[component]
fn MergeButtons(label: String, ours: String, theirs: String, on_merge: EventHandler<String>, conflict: bool) -> Element {
    rsx! {
        if conflict {
            span { class: "hint", "Both sides changed the same lines. For those lines:" }
            button { class: "btn btn-ghost", onclick: move |_| on_merge.call("ours".into()), "{ours}" }
            button { class: "btn btn-ghost", onclick: move |_| on_merge.call("theirs".into()), "{theirs}" }
        } else {
            button { class: "btn btn-send", onclick: move |_| on_merge.call("ask".into()), "{label}" }
        }
    }
}

fn is_conflict(e: &ServerError) -> bool {
    matches!(e, ServerError::Refused(m) if m.starts_with("Both sides changed"))
}

#[component]
fn ForkView(fork: String) -> Element {
    let st = use_context::<WorkbenchState>();
    let head = (st.server_head)();
    let mut state = use_resource({
        let fork = fork.clone();
        use_reactive!(|(fork, head)| async move { let _ = head; team::compare(&fork).await })
    });
    let me = st.server_account.read().as_ref().map(|a| a.id.clone()).unwrap_or_default();
    let mut title = use_signal(String::new);
    let mut description = use_signal(String::new);
    let mut reviewers = use_signal(Vec::<String>::new);
    let mut conflict = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let update = {
        let fork = fork.clone();
        move |prefer: String| {
            let fork = fork.clone();
            busy.set(true);
            spawn(async move {
                let result = team::update_fork(&fork, &prefer).await;
                busy.set(false);
                match result {
                    Ok(()) => {
                        conflict.set(false);
                        st.notify("The fork has the latest version", ToastLevel::Success);
                        sync_now(st);
                        state.restart();
                    }
                    Err(e) => {
                        conflict.set(is_conflict(&e));
                        st.notify(e.to_string(), ToastLevel::Error);
                    }
                }
            });
        }
    };
    let pending = (st.server_pending)();
    rsx! {
        Loaded { value: state, view: move |c: team::Comparison| {
            let target = c.source.id.clone();
            let send = {
                let (fork, target) = (fork.clone(), target.clone());
                move |_| {
                    let (fork, target) = (fork.clone(), target.clone());
                    busy.set(true);
                    act(st, async move { let r = team::open_pull(&target, &fork, &title(), &description(), &reviewers()).await; busy.set(false); r }, move |id| st.open_pull.clone().set(Some(id)));
                }
            };
            let behind = match c.behind { 0 => "has nothing new".to_string(), n => format!("has {n} new versions") };
            rsx! {
                div { class: "ws-row wrap",
                    span { "Forked from " strong { "{c.source.name}" } ". Your fork has {c.ahead} versions of its own; the source {behind}." }
                    if c.behind > 0 && !busy() {
                        MergeButtons { label: "Update from source", ours: "Keep mine", theirs: "Take the source", conflict: conflict(), on_merge: update.clone() }
                    }
                }
                if pending { p { class: "hint", "Your latest edits are still being synced and will show up here." } }
                if !c.changes.patch.is_empty() {
                    div { class: "ws-card ws-form",
                        strong { "Send the changes to {c.source.name}" }
                        Field { label: "Title", input { r#type: "text", value: "{title}", oninput: move |e| title.set(e.value()) } }
                        Field { label: "Description", textarea { rows: 3, value: "{description}", oninput: move |e| description.set(e.value()) } }
                        Field { label: "Reviewers", ReviewerPicker { workspace: target.clone(), picked: reviewers(), except: me.clone(), on_change: move |v| reviewers.set(v) } }
                        div { class: "ws-row", button { class: "btn btn-send", disabled: busy() || title().trim().is_empty(), onclick: send, "Open pull request" } }
                    }
                }
                if c.changes.cut { p { class: "hint", "Only the first part of the differences is shown." } }
                PatchView { patch: c.changes.patch.clone() }
            }
        } }
    }
}

#[component]
fn PullView(id: String) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut state = use_resource({
        let id = id.clone();
        move || { let id = id.clone(); async move { team::pull(&id).await } }
    });
    let (me, role_in) = {
        let account = st.server_account.read();
        let roles: Vec<(String, Role)> = account.iter().flat_map(|a| &a.workspaces).map(|w| (w.id.clone(), w.role)).collect();
        (account.as_ref().map(|a| a.id.clone()).unwrap_or_default(), roles)
    };
    let mut text = use_signal(String::new);
    let mut about = use_signal(String::new);
    let mut conflict = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let note = {
        let id = id.clone();
        move |verdict: &'static str| {
            let id = id.clone();
            act(st, async move { team::add_note(&id, &about(), &text(), verdict).await }, move |()| { text.set(String::new()); about.set(String::new()); state.restart(); });
        }
    };
    let merge = {
        let id = id.clone();
        move |prefer: String| {
            let id = id.clone();
            busy.set(true);
            spawn(async move {
                let result = team::merge_pull(&id, &prefer).await;
                busy.set(false);
                match result {
                    Ok(()) => { st.notify("Merged", ToastLevel::Success); sync_now(st); state.restart(); }
                    Err(e) => { conflict.set(is_conflict(&e)); st.notify(e.to_string(), ToastLevel::Error); }
                }
            });
        }
    };
    rsx! {
        Loaded { value: state, view: move |p: Pull| {
            let can_merge = role_in.iter().any(|(ws, r)| *ws == p.workspace.id && r.can_edit());
            let mine = p.author_id == me;
            let open = p.status == "open";
            // The latest review of each person counts, and only while it is about the current content.
            let mut verdicts: Vec<(String, String)> = Vec::new();
            for n in p.notes.iter().filter(|n| !n.verdict.is_empty() && n.current) {
                verdicts.retain(|(u, _)| *u != n.user);
                verdicts.push((n.user.clone(), n.verdict.clone()));
            }
            let blocked = verdicts.iter().any(|(_, v)| v == "changes");
            let set_status = { let p = p.clone(); move |status: &'static str| { let p = p.clone(); act(st, async move { team::edit_pull(&p, status).await }, move |()| state.restart()); } };
            let (n1, n2, n3) = (note.clone(), note.clone(), note.clone());
            let (s1, s2) = (set_status.clone(), set_status);
            rsx! {
                div { class: "ws-row wrap",
                    PullState { status: p.status.clone() }
                    h3 { "{p.title}" }
                    span { class: "hint", "{p.author} wants to bring {p.source} into {p.workspace.name}, {date(p.created_at)}" }
                }
                if !p.description.is_empty() { crate::ui::markdown::Markdown { text: p.description.clone() } }
                if open && (mine || can_merge) {
                    Field { label: "Reviewers", ReviewerPicker { workspace: p.workspace.id.clone(), picked: p.reviewers.clone(), except: p.author_id.clone(), on_change: { let id = p.id.clone(); move |v: Vec<String>| { let id = id.clone(); act(st, async move { team::set_reviewers(&id, &v).await }, move |()| state.restart()); } } } }
                }
                for (who, v) in verdicts { p { key: "{who}", class: if v == "approved" { "hint pull-ok" } else { "hint pull-no" }, "{who} " if v == "approved" { "approved" } else { "asked for changes" } } }
                PatchView { patch: p.changes.patch.clone(), on_comment: move |path: String| about.set(path) }
                if p.changes.cut { p { class: "hint", "Only the first part of the differences is shown." } }
                h4 { "Comments" }
                for n in p.notes.clone() {
                    div { key: "{n.id}", class: "ws-card",
                        div { class: "ws-row wrap", strong { "{n.user}" } span { class: "hint", "{date(n.at)}" }
                            if !n.path.is_empty() { code { "{n.path}" } }
                            if !n.verdict.is_empty() { span { class: if n.verdict == "approved" { "ws-pill ok" } else { "ws-pill fail" }, if n.verdict == "approved" { "Approved" } else { "Asked for changes" } } }
                            if !n.current { span { class: "hint", "before the latest changes" } }
                        }
                        if !n.text.is_empty() { p { class: "pull-text", "{n.text}" } }
                    }
                }
                div { class: "ws-form",
                    if !about().is_empty() { p { class: "hint", "About " code { "{about}" } " " button { class: "link-btn", onclick: move |_| about.set(String::new()), "Clear" } } }
                    textarea { rows: 3, aria_label: "Comment", placeholder: "Write a comment", value: "{text}", oninput: move |e| text.set(e.value()) }
                    div { class: "ws-row wrap",
                        button { class: "btn btn-ghost", disabled: text().trim().is_empty(), onclick: move |_| n1(""), "Comment" }
                        if open && !mine {
                            button { class: "btn btn-ghost", onclick: move |_| n2("approved"), "Approve" }
                            button { class: "btn btn-ghost", disabled: text().trim().is_empty(), title: "Write what should change first", onclick: move |_| n3("changes"), "Ask for changes" }
                        }
                    }
                }
                div { class: "ws-row wrap",
                    if open && can_merge && !busy() {
                        MergeButtons { label: "Merge", ours: "Keep the source workspace", theirs: "Take the pull request", conflict: conflict(), on_merge: merge.clone() }
                        if blocked { span { class: "hint", "Someone asked for changes." } }
                    }
                    if open && (mine || can_merge) { button { class: "btn btn-ghost", onclick: move |_| s1("closed"), "Close without merging" } }
                    if p.status == "closed" && (mine || can_merge) { button { class: "btn btn-ghost", onclick: move |_| s2("open"), "Reopen" } }
                }
            }
        } }
    }
}

// ------------------------------------------------------------------ Notifications

/// One line of the Notifications page.
#[derive(Clone, PartialEq)]
pub struct Notice {
    pub icon: &'static str,
    pub text: String,
    pub at: i64,
    go: Go,
}

#[derive(Clone, PartialEq)]
enum Go {
    Page(Uuid),
    /// Comments of a request or page.
    Thread(Uuid),
    Pull { workspace: String, id: String },
    SharedVault(String),
    Members,
}

/// Newest first: what the server holds for the person, mentions and answers in comments, failed runs.
pub fn notices(st: WorkbenchState) -> Vec<Notice> {
    let me = items::me(st);
    let week = (chrono::Utc::now() - chrono::Duration::days(14)).timestamp();
    let mut out: Vec<Notice> = st
        .server_notices
        .read()
        .iter()
        .map(|n| {
            let pull = || Go::Pull { workspace: n.workspace.clone(), id: n.id.clone() };
            let (icon, text, go) = match n.kind.as_str() {
                "review" => ("workflow", format!("{} asks you to review “{}”", n.user, n.title), pull()),
                "pull_note" => ("workflow", format!("{} commented on your pull request “{}”", n.user, n.title), pull()),
                "access" => ("users", format!("{} asks for access to {}", n.user, n.title), Go::Members),
                _ => ("key", format!("{} asks for the secret {}", n.user, n.title), Go::SharedVault(n.workspace.clone())),
            };
            Notice { icon, text, at: n.at, go }
        })
        .collect();
    for i in st.items.read().iter() {
        let crate::core::items::ItemBody::Thread(t) = &i.body else { continue };
        let mine = t.messages.iter().any(|m| m.author == me);
        let news = t.messages.iter().filter(|m| m.author != me && m.at.timestamp() > week);
        for m in news.filter(|m| mine || super::comments::mentions(&m.text, &me)) {
            let verb = if super::comments::mentions(&m.text, &me) { "mentioned you" } else { "answered" };
            let text = format!("{} {verb}: {}", m.author, m.text.chars().take(90).collect::<String>());
            out.push(Notice { icon: "comment", text, at: m.at.timestamp(), go: Go::Thread(t.target) });
        }
    }
    for r in st.runs.read().iter().filter(|r| !r.is_ok() && r.started_at.timestamp() > week && r.schedule_id().is_some()) {
        let text = format!("A scheduled run of {} failed: {} of {} requests", r.collection_name, r.failed_requests, r.requests);
        out.push(Notice { icon: "warn", text, at: r.started_at.timestamp(), go: Go::Page(r.id) });
    }
    out.sort_by_key(|n| -n.at);
    out.truncate(200);
    out
}

pub fn unread(st: WorkbenchState) -> usize {
    let seen = st.app_settings.read().notices_seen;
    notices(st).iter().filter(|n| n.at > seen).count()
}

fn follow(st: WorkbenchState, go: Go) {
    let in_workspace = |ws: &str| active_workspace(st).is_some_and(|w| w.id == ws);
    match go {
        Go::Page(id) => items::open(st, id),
        Go::Thread(id) => super::comments::show(st, id),
        Go::Pull { workspace, id } => {
            st.open_pull.clone().set(Some(id));
            if in_workspace(&workspace) { items::open_tool(st, Tool::PullRequests) } else { open_elsewhere(st, &workspace, Some((Tool::PullRequests.id(), false))) }
        }
        Go::SharedVault(ws) => {
            if in_workspace(&ws) { items::open_tool(st, Tool::SharedVault) } else { open_elsewhere(st, &ws, Some((Tool::SharedVault.id(), false))) }
        }
        Go::Members => st.show_server.clone().set(true),
    }
}

#[component]
pub fn NotificationsPage() -> Element {
    let st = use_context::<WorkbenchState>();
    // What was unread when the page opened stays marked while it is open.
    let seen = use_hook(|| {
        let mut st = st;
        let before = st.app_settings.peek().notices_seen;
        st.app_settings.with_mut(|s| s.notices_seen = chrono::Utc::now().timestamp());
        st.persist_local();
        before
    });
    let all = notices(st);
    rsx! {
        ToolPage { tool: Tool::Notifications,
            if all.is_empty() { p { class: "ws-empty", "Nothing new. Mentions, answers to your comments, reviews and failed scheduled runs show up here." } }
            for (i, n) in all.into_iter().enumerate() {
                button { key: "{i}", class: if n.at > seen { "ws-card notice unread" } else { "ws-card notice" }, onclick: { let go = n.go.clone(); move |_| follow(st, go.clone()) },
                    ActionIcon { name: n.icon, size: 14 }
                    span { class: "side-row-label", "{n.text}" }
                    span { class: "hint ws-push", "{date(n.at)}" }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ Usage

fn bytes(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{:.1} KB", n as f64 / 1024.0),
        1_048_576..=1_073_741_823 => format!("{:.1} MB", n as f64 / 1_048_576.0),
        _ => format!("{:.2} GB", n as f64 / 1_073_741_824.0),
    }
}

/// Size of a folder, without following links.
fn folder_size(path: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => folder_size(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

#[component]
pub fn UsagePage() -> Element {
    let st = use_context::<WorkbenchState>();
    let signed_in = st.server_account.read().is_some();
    let server = use_resource(use_reactive!(|(signed_in,)| async move { if signed_in { team::usage().await } else { Err(ServerError::SignedOut) } }));
    let disk = use_resource(move || {
        let root = items::root_of(st);
        async move { tokio::task::spawn_blocking(move || folder_size(&root)).await.unwrap_or_default() }
    });
    let requests: usize = st.collections.read().iter().map(|c| c.request_count()).sum();
    let month = chrono::Utc::now() - chrono::Duration::days(30);
    let sent = st.history.read().iter().filter(|h| h.at > month).count();
    let runs = st.runs.read().iter().filter(|r| r.started_at > month).count();
    let disk = disk().map_or("…".to_string(), bytes);
    let facts = [
        ("Collections", st.collections.read().len().to_string()),
        ("Requests", requests.to_string()),
        ("Items", st.items.read().len().to_string()),
        ("Requests sent, 30 days", sent.to_string()),
        ("Runs, 30 days", runs.to_string()),
        ("On this computer", disk),
    ];
    rsx! {
        ToolPage { tool: Tool::Usage,
            section { class: "ws-card",
                h3 { "Plan" }
                p { "PutMan is free and open source. There is no paid plan, no seat limit and no payment method to manage. The only limits are those of your own server." }
            }
            h3 { "This workspace" }
            div { class: "ws-stats",
                for (label, value) in facts { div { key: "{label}", class: "ws-stat", strong { "{value}" } span { class: "hint", "{label}" } } }
            }
            p { class: "hint", "Requests sent are counted from History, which keeps a limited number of calls." }
            h3 { "Server" }
            if !signed_in {
                SignInFirst { what: "Sign in to see what your workspaces use on a server." }
            } else {
                Loaded { value: server, view: move |u: team::Usage| {
                    let total: u64 = u.workspaces.iter().map(|w| w.bytes).sum();
                    rsx! {
                        table { class: "ws-table",
                            thead { tr { th { "Workspace" } th { "People" } th { "Syncs, 30 days" } th { "Links" } th { "Link views" } th { "Stored" } } }
                            tbody { for w in u.workspaces.iter() { tr { key: "{w.id}", td { "{w.name}" } td { "{w.members}" } td { "{w.syncs}" } td { "{w.links}" } td { "{w.views}" } td { "{bytes(w.bytes)}" } } } }
                        }
                        p { class: "hint", "{bytes(total)} in total. One sync can send up to {bytes(u.max_push_bytes)}." }
                    }
                } }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_remotes_have_a_web_page() {
        for r in ["https://github.com/a/b.git", "git@github.com:a/b.git", "https://github.com/a/b/"] {
            assert_eq!(web_page(r).as_deref(), Some("https://github.com/a/b"), "{r}");
        }
        assert_eq!(web_page("https://gitlab.com/a/b.git"), None);
        assert_eq!(web_page("https://github.com/a"), None);
        assert_eq!(bytes(1536), "1.5 KB");
    }

    #[test]
    fn a_shared_response_hides_credentials() {
        let d = RequestDraft { name: "Me <x>".into(), ..Default::default() };
        let v: ResponseView = serde_json::from_value(serde_json::json!({
            "status": 200, "status_text": "OK", "elapsed_ms": 3, "error": null, "pipeline_log": [],
            "body": "{\"a\":\"<b>\"}",
            "resolved_url": "https://u:pw@api.test/me?access_token=abc&page=2",
            "headers": [["Set-Cookie", "sid=1"], ["X-Auth-Token", "t0p"], ["Etag", "e1"]],
        }))
        .unwrap();
        let h = response_html(&d, &v);
        assert!(h.contains("page=2") && h.contains("e1") && h.contains("&lt;b&gt;") && h.contains("Me &lt;x&gt;"));
        assert!(!["abc", "sid=1", "t0p", "pw@"].iter().any(|s| h.contains(s)), "{h}");
    }
}
