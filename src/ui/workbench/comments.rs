//! Comments on collections, folders, requests, examples and items. A thread is one workspace item,
//! so comments sync like everything else.

use dioxus::prelude::*;
use uuid::Uuid;

use super::items;
use super::right_sidebar::RightPanel;
use super::state::WorkbenchState;
use super::team_pages::SureButton;
use crate::core::items::{Comment, ItemBody, Thread};
use crate::core::sync_server as api;
use crate::ui::icons::ActionIcon;

/// Whether `text` addresses a person as `@Name`.
pub fn mentions(text: &str, name: &str) -> bool {
    let (text, tag) = (text.to_lowercase(), format!("@{}", name.trim().to_lowercase()));
    tag.len() > 1
        && text.match_indices(&tag).any(|(i, _)| text[i + tag.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric()))
}

/// The word being typed after the last `@`, when it may still become a name.
fn typed_mention(text: &str) -> Option<&str> {
    let (before, word) = text.rsplit_once('@')?;
    let starts = before.chars().last().is_none_or(char::is_whitespace);
    (starts && word.chars().count() <= 40 && !word.contains('\n')).then_some(word)
}

/// Element the comments panel is about: a folder picked from the tree, the open page, or the open request.
pub fn target(st: WorkbenchState) -> Option<Uuid> {
    if let Some(id) = (st.comments_on)() {
        return Some(id);
    }
    match super::nav_history::current_page(st) {
        super::nav_history::NavEntry::Collection(id) => Some(id),
        _ => (!st.open_tabs.read().is_empty()).then(|| st.draft.read().id),
    }
}

pub fn open_count(st: WorkbenchState, target: Uuid) -> usize {
    st.items.read().iter().filter(|i| matches!(&i.body, ItemBody::Thread(t) if t.target == target && !t.resolved)).count()
}

/// Opens an element with its comments next to it.
pub fn show(mut st: WorkbenchState, id: Uuid) {
    st.comments_on.set(None);
    let is_request = crate::core::find_request_across(&st.collections.peek(), id).is_some();
    if is_request {
        items::open_request(st, id);
    } else if st.page_kind(id).is_some() {
        items::open(st, id);
    } else {
        st.comments_on.set(Some(id));
    }
    st.right_panel.set(Some(RightPanel::Comments));
}

fn new_comment(st: WorkbenchState, text: String) -> Comment {
    Comment { id: Uuid::new_v4(), author: items::me(st), at: chrono::Utc::now(), text, edited: false }
}

fn change(st: WorkbenchState, id: Uuid, f: impl FnOnce(&mut Thread)) {
    items::edit(st, id, |i| {
        if let ItemBody::Thread(t) = &mut i.body {
            f(t);
        }
    });
}

/// Text box with name suggestions after `@`.
#[component]
fn Composer(label: String, #[props(default)] start: String, people: Vec<String>, on_send: EventHandler<String>, #[props(default)] on_cancel: Option<EventHandler<()>>) -> Element {
    let mut text = use_signal(|| start);
    let word = typed_mention(&text()).map(str::to_lowercase);
    let found: Vec<String> = match &word {
        Some(w) => people.iter().filter(|p| p.to_lowercase().starts_with(w) && p.to_lowercase() != *w).take(5).cloned().collect(),
        None => Vec::new(),
    };
    let mut send = move || {
        let t = text().trim().to_string();
        if !t.is_empty() {
            text.set(String::new());
            on_send.call(t);
        }
    };
    rsx! {
        div { class: "comment-box",
            textarea {
                rows: 2, placeholder: "{label}", aria_label: "{label}", value: "{text}",
                oninput: move |e| text.set(e.value()),
                onkeydown: move |e: Event<KeyboardData>| if e.key() == Key::Enter && (e.modifiers().meta() || e.modifiers().ctrl()) {
                    e.prevent_default();
                    e.stop_propagation();
                    send();
                },
            }
            if !found.is_empty() {
                div { class: "ws-row wrap", role: "listbox", aria_label: "People",
                    for name in found {
                        button { key: "{name}", class: "ws-pill", r#type: "button", role: "option",
                            onclick: { let name = name.clone(); move |_| {
                                let now = text();
                                let cut = now.rfind('@').unwrap_or(now.len());
                                text.set(format!("{}@{name} ", &now[..cut]));
                            } },
                            "@{name}"
                        }
                    }
                }
            }
            if !text().trim().is_empty() || on_cancel.is_some() {
                div { class: "ws-row",
                    button { class: "btn btn-send", r#type: "button", disabled: text().trim().is_empty(), title: "⌘Enter", onclick: move |_| send(), "Send" }
                    if let Some(cancel) = on_cancel { button { class: "btn btn-ghost", r#type: "button", onclick: move |_| cancel.call(()), "Cancel" } }
                }
            }
        }
    }
}

#[component]
pub fn CommentsPanel() -> Element {
    let st = use_context::<WorkbenchState>();
    let mut done = use_signal(|| false);
    let mut quote = use_signal(String::new);
    let ws = super::server_sync::active_workspace(st).map(|w| w.id).unwrap_or_default();
    let people = use_resource(use_reactive!(|(ws,)| async move {
        let list = if ws.is_empty() { Vec::new() } else { api::members(&ws).await.unwrap_or_default() };
        list.into_iter().map(|m| m.name).collect::<Vec<String>>()
    }));
    let people = people().unwrap_or_default();
    let Some(target) = target(st) else { return rsx! { div { class: "side-empty", p { "Open something to comment on it." } } } };
    let folder = (st.comments_on)().and_then(|id| Some(crate::ui::sidebar::tree_row_name(&st.collections.read(), id)));
    let mut threads: Vec<(Uuid, Thread)> = st
        .items
        .read()
        .iter()
        .filter_map(|i| match &i.body {
            ItemBody::Thread(t) if t.target == target => Some((i.id, t.clone())),
            _ => None,
        })
        .collect();
    threads.sort_by_key(|(_, t)| t.messages.first().map(|m| m.at));
    let resolved = threads.iter().filter(|(_, t)| t.resolved).count();
    threads.retain(|(_, t)| t.resolved == done());
    let quoted = quote();
    rsx! {
        div { class: "right-panel-body comments",
            if let Some(name) = folder {
                div { class: "ws-row", span { class: "hint", "Folder {name}" }
                    button { class: "link-btn", onclick: move |_| st.comments_on.clone().set(None), "Back to the open tab" }
                }
            }
            items::PageSwitch {
                value: if done() { "done" } else { "open" },
                options: vec![("open".to_string(), "Open".to_string()), ("done".to_string(), format!("Resolved ({resolved})"))],
                on_change: move |v| done.set(v == "done"),
            }
            if threads.is_empty() { p { class: "hint", if done() { "No resolved comments." } else { "No comments yet." } } }
            for (id, t) in threads { ThreadView { key: "{id}", id, thread: t, people: people.clone() } }
            if !done() {
                if !quoted.is_empty() {
                    blockquote { "{quoted}" button { class: "btn-icon", title: "Remove the quote", aria_label: "Remove the quote", onclick: move |_| quote.set(String::new()), ActionIcon { name: "close", size: 12 } } }
                }
                Composer {
                    label: "Comment. Use @ to mention someone.", people,
                    on_send: move |text: String| {
                        let thread = Thread { target, quote: quote.take(), messages: vec![new_comment(st, text)], resolved: false };
                        items::add(st, "Comment", ItemBody::Thread(thread));
                    },
                }
                button {
                    class: "link-btn", r#type: "button", title: "Select text on the page first",
                    // Before the click moves the focus and the selection is lost.
                    onmousedown: move |e| {
                        e.prevent_default();
                        spawn(async move {
                            let js = "const a = document.activeElement; const s = String(window.getSelection() || '') || (a && a.selectionStart !== undefined ? a.value.slice(a.selectionStart, a.selectionEnd) : ''); return s.slice(0, 300);";
                            if let Ok(v) = document::eval(js).await {
                                quote.set(v.as_str().unwrap_or_default().trim().to_string());
                            }
                        });
                    },
                    "Quote the selected text"
                }
            }
        }
    }
}

#[component]
fn ThreadView(id: Uuid, thread: Thread, people: Vec<String>) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut replying = use_signal(|| false);
    let mut editing = use_signal(|| None::<Uuid>);
    let me = items::me(st);
    rsx! {
        div { class: "ws-card thread",
            if !thread.quote.is_empty() { blockquote { "{thread.quote}" } }
            for m in thread.messages.clone() {
                div { key: "{m.id}", class: "comment",
                    div { class: "ws-row", strong { "{m.author}" } span { class: "hint", "{super::item_pages::when(m.at)}" if m.edited { ", edited" } } }
                    if editing() == Some(m.id) {
                        Composer {
                            label: "Edit the comment", start: m.text.clone(), people: people.clone(),
                            on_cancel: move |()| editing.set(None),
                            on_send: move |text: String| {
                                editing.set(None);
                                change(st, id, |t| if let Some(c) = t.messages.iter_mut().find(|c| c.id == m.id) { c.text = text; c.edited = true; });
                            },
                        }
                    } else {
                        p { class: "comment-text", "{m.text}" }
                        if m.author == me {
                            div { class: "ws-row",
                                button { class: "link-btn", onclick: move |_| editing.set(Some(m.id)), "Edit" }
                                SureButton { label: "Delete", sure: "Delete it?", on_yes: {
                                    let last = thread.messages.len() == 1;
                                    move |()| if last { items::delete(st, id) } else { change(st, id, |t| t.messages.retain(|c| c.id != m.id)) }
                                } }
                            }
                        }
                    }
                }
            }
            div { class: "ws-row",
                button { class: "btn btn-ghost", onclick: move |_| replying.toggle(), "Reply" }
                button { class: "btn btn-ghost", onclick: move |_| change(st, id, |t| t.resolved = !t.resolved), if thread.resolved { "Reopen" } else { "Resolve" } }
            }
            if replying() {
                Composer {
                    label: "Reply", people,
                    on_cancel: move |()| replying.set(false),
                    on_send: move |text: String| { replying.set(false); let c = new_comment(st, text); change(st, id, |t| t.messages.push(c)); },
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mention_needs_the_whole_name() {
        assert!(mentions("Hi @Ann Lee, look", "Ann Lee"));
        assert!(mentions("@ann lee", "Ann Lee"));
        assert!(!mentions("@Annette", "Ann"));
        assert!(!mentions("mail ann@example.com", "Bob"));
        assert_eq!(typed_mention("hello @An"), Some("An"));
        assert_eq!(typed_mention("a@b"), None);
    }
}
