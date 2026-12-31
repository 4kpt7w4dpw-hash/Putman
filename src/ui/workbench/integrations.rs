//! Integrations page, and sending events to the connected services.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use uuid::Uuid;

use super::items::{self, Field, Tool, ToolPage};
use super::state::WorkbenchState;
use super::team_pages::SureButton;
use crate::core::integrations::{self as core, Message, EVENTS, SERVICES};
use crate::core::items::{Integration, ItemBody};
use crate::ui::{SelectMenu, SelectOption, ToastLevel};

/// Last message of an integration since the app started.
#[derive(Clone, Debug, PartialEq)]
pub struct Delivery {
    pub at: DateTime<Utc>,
    pub title: String,
    pub result: Result<(), String>,
}

pub fn all(st: WorkbenchState) -> Vec<(Uuid, String, Integration)> {
    items::list(st, |b| if let ItemBody::Integration(i) = b { Some(i) } else { None })
}

/// Sends an event. `only` limits it to chosen integrations; empty means all that want it.
pub fn fire(st: WorkbenchState, message: Message, only: &[Uuid]) {
    let targets: Vec<(Uuid, String, Integration)> = st
        .items
        .peek()
        .iter()
        .filter_map(|i| match &i.body {
            ItemBody::Integration(x) if x.wants(message.event) && (only.is_empty() || only.contains(&i.id)) => Some((i.id, i.name.clone(), x.clone())),
            _ => None,
        })
        .collect();
    for (id, name, target) in targets {
        let message = message.clone();
        spawn_forever(async move {
            deliver(st, id, name, target, message).await;
        });
    }
}

async fn deliver(mut st: WorkbenchState, id: Uuid, name: String, i: Integration, m: Message) -> bool {
    let (url, secret) = {
        let vars = st.vars.peek();
        (vars.resolve_string(&i.url), vars.resolve_string(&i.secret))
    };
    let result = match i.problem() {
        Some(p) => Err(p.to_string()),
        None if url.contains("{{") || secret.contains("{{") => Err("A variable in its settings has no value.".into()),
        None => core::send(&i, &url, &secret, &m).await,
    };
    if let Err(e) = &result {
        st.notify(format!("{name} did not get the message: {e}"), ToastLevel::Warn);
    }
    let ok = result.is_ok();
    st.deliveries.write().insert(id, Delivery { at: Utc::now(), title: m.title, result });
    ok
}

#[component]
pub fn IntegrationsPage() -> Element {
    let st = use_context::<WorkbenchState>();
    let list = all(st);
    let mut open = use_signal(|| None::<Uuid>);
    let mut adding = use_signal(|| false);
    rsx! {
        ToolPage { tool: Tool::Integrations,
            actions: rsx! { button { class: "btn btn-send", onclick: move |_| adding.toggle(), "Add integration" } },
            if adding() || list.is_empty() {
                p { class: "hint", "Choose where PutMan sends results of runs, monitors and syncs." }
                div { class: "ws-cards",
                    for s in SERVICES.iter() {
                        button { key: "{s.key}", class: "ws-card", onclick: move |_| {
                                let body = Integration { service: s.key.into(), enabled: true, events: BTreeSet::from(["run_failed".to_string(), "monitor_failed".into(), "monitor_recovered".into()]), ..Default::default() };
                                open.set(Some(items::add(st, s.label, ItemBody::Integration(body))));
                                adding.set(false);
                            },
                            strong { "{s.label}" }
                            span { class: "hint", "{s.url_label}" }
                        }
                    }
                }
            }
            for (id, name, i) in list {
                IntegrationRow { key: "{id}", id, name, value: i, is_open: open() == Some(id), on_toggle: move |()| open.set(if open() == Some(id) { None } else { Some(id) }) }
            }
        }
    }
}

#[component]
fn IntegrationRow(id: Uuid, name: String, value: Integration, is_open: bool, on_toggle: EventHandler<()>) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut busy = use_signal(|| false);
    let service = core::service(&value.service);
    let last = st.deliveries.read().get(&id).cloned();
    let change = move |f: &dyn Fn(&mut Integration)| {
        items::edit(st, id, |item| {
            if let ItemBody::Integration(i) = &mut item.body {
                f(i);
            }
        });
    };
    let (class, state) = match (&last, value.problem()) {
        _ if !value.enabled => ("run-verdict", "Off".to_string()),
        (_, Some(p)) => ("run-verdict fail", p.to_string()),
        (Some(Delivery { result: Err(_), .. }), _) => ("run-verdict fail", "Needs attention".into()),
        (Some(_), _) => ("run-verdict ok", "Working".into()),
        (None, _) => ("run-verdict", "Ready".into()),
    };
    let failed = last.as_ref().and_then(|d| d.result.clone().err());
    let test = {
        let (value, name) = (value.clone(), name.clone());
        move |_| {
            let (value, name) = (value.clone(), name.clone());
            busy.set(true);
            spawn(async move {
                let m = Message { event: "test", title: "PutMan is connected".into(), text: "This is a test message.".into(), about: format!("test-{id}") };
                if deliver(st, id, name, value, m).await {
                    st.notify("The test message was sent", ToastLevel::Success);
                }
                busy.set(false);
            });
        }
    };
    let reconnect = failed.is_some();
    rsx! {
        div { class: "ws-card",
            div { class: "ws-row",
                button { class: "link-btn", aria_expanded: if is_open { "true" } else { "false" }, onclick: move |_| on_toggle.call(()), "{name}" }
                span { class: "hint", "{service.label}" }
                span { class: "{class} ws-push", "{state}" }
                label { class: "ws-check", input { r#type: "checkbox", checked: value.enabled, onchange: move |e| { let on = e.checked(); change(&|i| i.enabled = on) } } "On" }
            }
            if let Some(e) = failed {
                div { class: "ws-row", role: "alert", p { class: "field-error", "{e}" }
                    if !is_open { button { class: "btn btn-tag", onclick: move |_| on_toggle.call(()), "Connect again" } } }
            } else if let Some(d) = &last { p { class: "hint", "Sent “{d.title}” {super::item_pages::when(d.at)}" } }
            if is_open {
                Field { label: "Name", input { r#type: "text", value: "{name}", oninput: move |e| items::edit(st, id, |i| i.name = e.value()) } }
                Field { label: service.url_label, hint: "Variables work here, such as {{{{slack_url}}}}.",
                    input { r#type: "text", placeholder: service.url_hint, value: "{value.url}", oninput: move |e| { let v = e.value(); change(&|i| i.url = v.clone()) } } }
                if !service.secret_label.is_empty() {
                    Field { label: service.secret_label, hint: "Stays on this computer. Other people enter their own, or use a variable from the vault.",
                        input { r#type: "password", autocomplete: "off", value: "{value.secret}", oninput: move |e| { let v = e.value(); change(&|i| i.secret = v.clone()) } } }
                }
                fieldset { class: "ws-events", legend { "Send when" }
                    for (key, label) in EVENTS {
                        label { key: "{key}", class: "ws-check",
                            input { r#type: "checkbox", checked: value.events.contains(key), onchange: move |e| { let on = e.checked(); change(&|i| { if on { i.events.insert(key.to_string()); } else { i.events.remove(key); } }) } }
                            "{label}"
                        }
                    }
                }
                div { class: "ws-row",
                    button { class: "btn btn-send", disabled: busy() || value.problem().is_some(), onclick: test, if busy() { "Sending…" } else if reconnect { "Connect again" } else { "Send a test" } }
                    SureButton { label: "Delete", sure: "Delete it?", on_yes: move |()| items::delete(st, id) }
                }
            }
        }
    }
}

/// Picks integrations. Nothing picked means all that want the event.
#[component]
pub fn IntegrationPicker(picked: Vec<Uuid>, on_change: EventHandler<Vec<Uuid>>) -> Element {
    let st = use_context::<WorkbenchState>();
    let list = all(st);
    let options: Vec<SelectOption> = std::iter::once(SelectOption::new("", "Every integration"))
        .chain(list.iter().map(|(id, name, _)| SelectOption::new(id.to_string(), name.clone())))
        .collect();
    rsx! {
        div { class: "ws-row wrap",
            if list.is_empty() {
                span { class: "hint", "No integration yet." }
            } else {
                SelectMenu { value: picked.first().map(Uuid::to_string).unwrap_or_default(), options, aria_label: "Send alerts to".to_string(),
                    on_change: move |v: String| on_change.call(Uuid::parse_str(&v).ok().into_iter().collect()) }
            }
            button { class: "link-btn", r#type: "button", onclick: move |_| items::open_tool(st, Tool::Integrations), "Integrations" }
        }
    }
}
