//! AI requests: one prompt or a whole conversation with a model, kept with the workspace.

use std::collections::HashMap;
use std::time::Instant;

use dioxus::core::{spawn_forever, Task};
use dioxus::prelude::*;
use uuid::Uuid;

use super::agent;
use super::items::{edit, get, Field, ItemPage, PageSwitch};
use super::state::WorkbenchState;
use crate::core::ai::{self, Call, Delta, Provider, Stop, Turn};
use crate::core::items::{AiMessage, AiRequest, ItemBody};
use crate::ui::icons::ActionIcon;
use crate::ui::markdown::Markdown;
use crate::ui::{SelectMenu, SelectOption, ToastLevel};

/// An answer that is being written.
#[derive(Clone, Default, PartialEq)]
pub struct Live {
    text: String,
    thinking: String,
    task: Option<Task>,
}

/// Models of each provider, once they were asked for.
pub type Models = HashMap<&'static str, Vec<String>>;

fn change(st: WorkbenchState, id: Uuid, f: impl FnOnce(&mut AiRequest)) {
    edit(st, id, |i| {
        if let ItemBody::AiRequest(r) = &mut i.body {
            f(r);
        }
    });
}

/// The call this request makes, with variables filled in.
fn call(st: WorkbenchState, r: &AiRequest) -> Call {
    let vars = st.effective_vars_for_request(&st.draft.peek());
    let f = |s: &str| vars.resolve_string(s);
    let p = Provider::from_key(&r.provider);
    let mut turns: Vec<Turn> = Vec::new();
    for m in r.messages.iter().filter(|m| !m.text.trim().is_empty()) {
        let user = m.role == "user";
        match turns.last_mut() {
            // Two messages of one side, after one between them was deleted.
            Some(t) if t.user == user => t.parts.push(ai::Part::Text(f(&m.text))),
            _ => turns.push(Turn::text(user, f(&m.text))),
        }
    }
    Call {
        system: f(&r.system),
        turns,
        max_tokens: r.max_tokens.max(1),
        temperature: r.temperature.filter(|_| p != Provider::Anthropic),
        effort: r.effort.clone(),
        ..agent::call_of(st, p, f(&r.model).trim().to_string())
    }
}

fn stop(st: WorkbenchState, id: Uuid) {
    let Some(live) = st.ai_live.clone().write().remove(&id) else { return };
    if let Some(t) = live.task {
        t.cancel();
    }
    if !live.text.trim().is_empty() {
        change(st, id, |r| r.messages.push(AiMessage { role: "assistant".into(), text: live.text, note: "Stopped".into() }));
    }
}

/// Asks for an answer to what the conversation ends with.
fn answer(st: WorkbenchState, id: Uuid) {
    let mut all = st.ai_live;
    if all.peek().contains_key(&id) {
        return;
    }
    let Some(ItemBody::AiRequest(r)) = get(st, id).map(|i| i.body) else { return };
    let call = call(st, &r);
    all.write().insert(id, Live::default());
    let task = spawn_forever(async move {
        let began = Instant::now();
        let done = ai::run(&call, |d| {
            if let Some(l) = all.write().get_mut(&id) {
                match d {
                    Delta::Text(t) => l.text.push_str(&t),
                    Delta::Thinking(t) => l.thinking.push_str(&t),
                }
            }
        })
        .await;
        all.write().remove(&id);
        match done {
            Ok(reply) => {
                let mut note = format!("{} · {} tokens in, {} out · {:.1} s", reply.model, reply.tokens_in, reply.tokens_out, began.elapsed().as_secs_f32());
                if let Some(why) = reply.stop.note() {
                    note = format!("{why} · {note}");
                }
                let text = reply.turn.words();
                if text.is_empty() && reply.stop == Stop::Done {
                    st.notify("The model gave an empty answer.", ToastLevel::Info);
                    return;
                }
                change(st, id, |r| r.messages.push(AiMessage { role: "assistant".into(), text, note }));
            }
            Err(e) => st.notify(e, ToastLevel::Error),
        }
    });
    let mut lives = all.write();
    if let Some(l) = lives.get_mut(&id) {
        l.task = Some(task);
    }
}

/// Fills the list of models of a provider.
pub fn load_models(st: WorkbenchState, p: Provider) {
    let url = st.app_settings.peek().ai.url(p);
    let key = agent::key_of(st, p);
    spawn_forever(async move {
        match ai::models(p, &url, &key).await {
            Ok(list) if list.is_empty() => st.notify("The provider lists no models.", ToastLevel::Info),
            Ok(list) => {
                st.notify(format!("{} models found", list.len()), ToastLevel::Success);
                st.ai_models.clone().write().insert(p.key(), list);
            }
            Err(e) => st.notify(e, ToastLevel::Error),
        }
    });
}

/// Name of a model, with those known as suggestions.
#[component]
pub fn ModelInput(provider: String, model: String, on_change: EventHandler<String>) -> Element {
    let st = use_context::<WorkbenchState>();
    let p = Provider::from_key(&provider);
    let list = use_hook(|| format!("models-{}", Uuid::new_v4().simple()));
    let known: Vec<String> = st.ai_models.read().get(p.key()).cloned().unwrap_or_else(|| p.known_models().iter().map(|m| m.to_string()).collect());
    rsx! {
        div { class: "ws-row",
            input { class: "ws-grow ws-mono", r#type: "text", aria_label: "Model", placeholder: "Model", list: "{list}", value: "{model}", oninput: move |e| on_change.call(e.value()) }
            datalist { id: "{list}", for m in known { option { key: "{m}", value: "{m}" } } }
            button { class: "btn btn-ghost", r#type: "button", title: "Ask the provider which models there are", onclick: move |_| load_models(st, p), "Load models" }
        }
    }
}

pub fn provider_options() -> Vec<SelectOption> {
    Provider::ALL.iter().map(|p| SelectOption::new(p.key(), p.label())).collect()
}

pub fn effort_options() -> Vec<SelectOption> {
    ai::EFFORTS.iter().map(|(k, l)| SelectOption::new(*k, *l)).collect()
}

#[component]
pub fn AiRequestPage(id: Uuid) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut tab = use_signal(|| "prompt".to_string());
    let Some(ItemBody::AiRequest(req)) = get(st, id).map(|i| i.body) else { return rsx! {} };
    let live = st.ai_live.read().get(&id).cloned();
    let busy = live.is_some();
    let p = Provider::from_key(&req.provider);
    let ends_with_user = req.messages.last().is_some_and(|m| m.role == "user");
    let can_send = !req.prompt.trim().is_empty() || ends_with_user;
    let send = move || {
        change(st, id, |r| {
            let text = std::mem::take(&mut r.prompt);
            if !text.trim().is_empty() {
                r.messages.push(AiMessage { role: "user".into(), text, note: String::new() });
            }
        });
        answer(st, id);
    };
    let count = req.messages.len();
    let code = (tab() == "code").then(|| {
        let mut shown = req.clone();
        if !shown.prompt.trim().is_empty() {
            shown.messages.push(AiMessage { role: "user".into(), text: shown.prompt.clone(), note: String::new() });
        }
        let (url, body) = ai::preview(&call(st, &shown));
        format!("POST {url}\n\n{}", serde_json::to_string_pretty(&body).unwrap_or_default())
    });
    let tabs = [("prompt", "Prompt"), ("settings", "Settings"), ("code", "Request")].map(|(a, b)| (a.to_string(), b.to_string())).to_vec();
    rsx! {
        ItemPage { id,
            actions: rsx! {
                if busy {
                    button { class: "btn btn-secondary", onclick: move |_| stop(st, id), "Stop" }
                } else {
                    button { class: "btn btn-send", disabled: !can_send, onclick: move |_| send(), "Send" }
                }
            },
            div { class: "ws-bar",
                SelectMenu {
                    value: p.key(), aria_label: "Provider".to_string(), options: provider_options(),
                    on_change: move |v: String| {
                        let p = Provider::from_key(&v);
                        let model = st.app_settings.peek().ai.model(p);
                        change(st, id, |r| { r.provider = v; r.model = model; });
                    },
                }
                div { class: "ws-grow", ModelInput { key: "{p.key()}", provider: p.key(), model: req.model.clone(), on_change: move |m: String| change(st, id, |r| r.model = m) } }
            }
            div { class: "ws-split",
                div { class: "ws-pane",
                    PageSwitch { value: tab(), options: tabs, on_change: move |t| tab.set(t) }
                    match tab().as_str() {
                        "settings" => rsx! {
                            Field { label: "System prompt", hint: "What the model should always keep to.",
                                textarea { rows: 6, value: "{req.system}", oninput: move |e| change(st, id, |r| r.system = e.value()) }
                            }
                            Field { label: "Maximum length of the answer, in tokens", hint: "Includes what the model thinks.",
                                input { r#type: "number", min: "1", value: "{req.max_tokens}", onchange: move |e| if let Ok(n) = e.value().parse() { change(st, id, |r| r.max_tokens = n) } }
                            }
                            if matches!(p, Provider::Anthropic | Provider::OpenAi) {
                                Field { label: "Effort", hint: "How much the model thinks before it answers.",
                                    SelectMenu { value: req.effort.clone(), aria_label: "Effort".to_string(), options: effort_options(), on_change: move |v: String| change(st, id, |r| r.effort = v) }
                                }
                            }
                            if p != Provider::Anthropic {
                                Field { label: "Temperature", hint: "Empty uses the default. Some models do not take one.",
                                    input { r#type: "number", min: "0", max: "2", step: "0.1", value: req.temperature.map(|t| t.to_string()).unwrap_or_default(), onchange: move |e| change(st, id, |r| r.temperature = e.value().parse().ok()) }
                                }
                            }
                            button { class: "link-btn", onclick: move |_| agent::open_settings(st), "Keys and addresses are in Settings, AI" }
                        },
                        "code" => rsx! { pre { class: "ws-output", {code.clone().unwrap_or_default()} } },
                        _ => rsx! {
                            textarea {
                                class: "ws-area ai-prompt", aria_label: "Prompt", placeholder: "Write a prompt. {{{{variables}}}} are filled in.",
                                value: "{req.prompt}",
                                oninput: move |e| change(st, id, |r| r.prompt = e.value()),
                                onkeydown: move |e: Event<KeyboardData>| if e.key() == Key::Enter && (e.modifiers().meta() || e.modifiers().ctrl()) && !busy {
                                    e.prevent_default();
                                    e.stop_propagation();
                                    send();
                                },
                            }
                            p { class: "hint", "{crate::ui::sidebar_shortcuts::mod_prefix()}Enter sends. The whole conversation is sent each time." }
                        },
                    }
                }
                div { class: "ws-pane",
                    div { class: "ws-row",
                        span { class: "ws-field-label", "Conversation" }
                        if count > 0 && !busy {
                            button { class: "btn btn-ghost ws-push", onclick: move |_| change(st, id, |r| r.messages.clear()), "Clear" }
                        }
                    }
                    if count == 0 && !busy { p { class: "ws-empty", "The answer appears here." } }
                    for (i, m) in req.messages.iter().cloned().enumerate() {
                        Message { key: "{i}", id, at: i, message: m, last: i + 1 == count, busy }
                    }
                    if let Some(l) = live {
                        div { class: "ai-message",
                            if l.text.is_empty() {
                                p { class: "hint agent-busy", {l.thinking.trim().lines().last().unwrap_or("Waiting for the model…").to_string()} }
                            } else { Markdown { text: l.text } }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn Message(id: Uuid, at: usize, message: AiMessage, last: bool, busy: bool) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut raw = use_signal(|| false);
    let user = message.role == "user";
    let who = if user { "You" } else { "Model" };
    let text = message.text.clone();
    rsx! {
        div { class: if user { "ai-message user" } else { "ai-message" },
            div { class: "ws-row",
                strong { "{who}" }
                span { class: "hint", "{message.note}" }
                span { class: "ws-push" }
                if !user { button { class: "link-btn", onclick: move |_| raw.toggle(), if raw() { "Formatted" } else { "Raw" } } }
                button { class: "btn-icon", title: "Copy", aria_label: "Copy message", onclick: move |_| { crate::ui::copy_to_clipboard(&text); st.notify("Copied", ToastLevel::Success); }, ActionIcon { name: "copy", size: 12 } }
                if last && !user && !busy {
                    button {
                        class: "btn-icon", title: "Answer again", aria_label: "Answer again",
                        onclick: move |_| { change(st, id, |r| { r.messages.truncate(at); }); answer(st, id); },
                        ActionIcon { name: "refresh", size: 12 }
                    }
                }
                if !busy { button { class: "btn-icon", title: "Delete", aria_label: "Delete message", onclick: move |_| change(st, id, |r| if at < r.messages.len() { r.messages.remove(at); }), ActionIcon { name: "delete", size: 12 } } }
            }
            if user || raw() { pre { class: "ai-raw", "{message.text}" } } else { Markdown { text: message.text.clone() } }
        }
    }
}
