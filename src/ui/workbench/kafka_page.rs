//! Kafka requests: broker, sign-in and topic, then a producer or a consumer.

use dioxus::core::Task;
use dioxus::prelude::*;
use uuid::Uuid;

use super::items::{edit, get, Field, ItemPage, PageSwitch, PairTable};
use super::state::WorkbenchState;
use crate::core::items::{ItemBody, KafkaRequest};
use crate::core::kafka::{self, Message, Topic};
use crate::ui::icons::ActionIcon;
use crate::ui::{SelectMenu, SelectOption};

/// Messages kept on screen.
const KEEP: usize = 1000;

#[derive(Clone, PartialEq)]
struct Row {
    sent: bool,
    message: Message,
}

fn edit_kafka(st: WorkbenchState, id: Uuid, change: impl FnOnce(&mut KafkaRequest)) {
    edit(st, id, |i| {
        if let ItemBody::Kafka(k) = &mut i.body {
            change(k);
        }
    });
}

#[component]
pub fn KafkaPage(id: Uuid) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut rows = use_signal(Vec::<Row>::new);
    let mut task = use_signal(|| None::<Task>);
    let mut ready = use_signal(|| false);
    let mut problem = use_signal(|| None::<String>);
    let mut topics = use_signal(|| None::<Vec<Topic>>);
    let mut open = use_signal(|| None::<usize>);
    let mut find = use_signal(String::new);
    let Some(ItemBody::Kafka(req)) = get(st, id).map(|i| i.body) else { return rsx! {} };
    let busy = task().is_some();
    let ask = req.clone();
    let filled = move || {
        let vars = st.effective_vars_for_request(&st.draft.peek());
        let f = |s: &String| vars.resolve_string(s);
        KafkaRequest {
            brokers: f(&ask.brokers),
            user: f(&ask.user),
            password: f(&ask.password),
            topic: f(&ask.topic),
            key: f(&ask.key),
            value: f(&ask.value),
            headers: ask.headers.iter().map(|(k, v)| (f(k), f(v))).collect(),
            ..ask.clone()
        }
    };
    let (for_run, for_topics) = (filled.clone(), filled);
    let mut push = move |new: Vec<Row>| {
        rows.with_mut(|r| {
            r.extend(new);
            let extra = r.len().saturating_sub(KEEP);
            r.drain(..extra);
        })
    };
    let run = move |_| {
        let req = for_run();
        problem.set(None);
        ready.set(false);
        task.set(Some(spawn(async move {
            let done = if req.consume {
                kafka::consume(&req, move |batch| {
                    ready.set(true);
                    if !batch.is_empty() {
                        push(batch.into_iter().map(|message| Row { sent: false, message }).collect());
                    }
                })
                .await
            } else {
                kafka::produce(&req).await.map(|message| push(vec![Row { sent: true, message }]))
            };
            if let Err(e) = done {
                problem.set(Some(e));
            }
            ready.set(false);
            task.set(None);
        })));
    };
    let needle = find().to_lowercase();
    let shown: Vec<(usize, Row)> = rows
        .read()
        .iter()
        .cloned()
        .enumerate()
        .filter(|(_, r)| {
            let has = |t: &Option<String>| t.as_ref().is_some_and(|t| t.to_lowercase().contains(&needle));
            needle.is_empty() || has(&r.message.key) || has(&r.message.value)
        })
        .collect();

    let mode = if req.consume { "consume" } else { "produce" };
    let partition_hint = if req.consume { "Empty reads all partitions." } else { "Empty lets the key decide." };
    rsx! {
        ItemPage { id,
            actions: rsx! {
                PageSwitch {
                    value: mode,
                    options: vec![("produce".to_string(), "Producer".to_string()), ("consume".to_string(), "Consumer".to_string())],
                    on_change: move |v: String| {
                        if let Some(t) = task.take() { t.cancel() }
                        edit_kafka(st, id, |k| k.consume = v == "consume");
                    },
                }
                if busy {
                    button { class: "btn btn-secondary", onclick: move |_| if let Some(t) = task.take() { t.cancel(); ready.set(false) }, if req.consume { "Stop" } else { "Cancel" } }
                } else {
                    button { class: "btn btn-primary", onclick: run, if req.consume { "Start consuming" } else { "Send" } }
                }
            },
            div { class: "ws-bar",
                input { class: "ws-grow ws-mono", r#type: "text", aria_label: "Brokers", placeholder: "localhost:9092, second:9092", value: "{req.brokers}", oninput: move |e| edit_kafka(st, id, |k| k.brokers = e.value()) }
                input { r#type: "text", aria_label: "Topic", placeholder: "Topic", list: "kafka-topics-{id}", value: "{req.topic}", oninput: move |e| edit_kafka(st, id, |k| k.topic = e.value()) }
                datalist { id: "kafka-topics-{id}", for t in topics().unwrap_or_default() { option { key: "{t.name}", value: "{t.name}", "{t.partitions} partition(s)" } } }
                button {
                    class: "btn btn-ghost",
                    title: "Ask the broker for its topics",
                    onclick: move |_| {
                        let req = for_topics();
                        spawn(async move {
                            match kafka::topics(&req).await {
                                Ok(t) => { problem.set(None); topics.set(Some(t)) }
                                Err(e) => problem.set(Some(e)),
                            }
                        });
                    },
                    "Load topics"
                }
            }
            div { class: "ws-split",
                div { class: "ws-pane",
                    if let Some(t) = topics() {
                        div { class: "ws-row wrap kafka-topics",
                            if t.is_empty() { span { class: "hint", "The broker has no topics." } }
                            for t in t.into_iter().take(60) {
                                button { key: "{t.name}", class: "ws-tag", title: "{t.partitions} partition(s)", onclick: move |_| edit_kafka(st, id, |k| k.topic = t.name.clone()), "{t.name}" }
                            }
                        }
                    }
                    if req.consume {
                        label { class: "ws-row", input { r#type: "checkbox", checked: req.from_start, onchange: move |e| edit_kafka(st, id, |k| k.from_start = e.checked()) } "Read from the beginning of the topic" }
                    } else {
                        Field { label: "Key", hint: "Messages with the same key go to the same partition.", input { class: "ws-mono", r#type: "text", value: "{req.key}", oninput: move |e| edit_kafka(st, id, |k| k.key = e.value()) } }
                        Field { label: "Message", textarea { class: "ws-area mono", rows: "8", spellcheck: "false", value: "{req.value}", oninput: move |e| edit_kafka(st, id, |k| k.value = e.value()) } }
                        Field { label: "Headers", PairTable { pairs: req.headers.clone(), on_change: move |p| edit_kafka(st, id, |k| k.headers = p) } }
                    }
                    Field { label: "Partition", hint: partition_hint,
                        input { r#type: "number", min: "0", value: req.partition.map(|p| p.to_string()).unwrap_or_default(), oninput: move |e| edit_kafka(st, id, |k| k.partition = e.value().parse().ok()) }
                    }
                    h3 { "Connection" }
                    Field { label: "Authorization",
                        SelectMenu {
                            aria_label: "Authorization".to_string(),
                            value: req.auth.clone(),
                            on_change: move |v: String| edit_kafka(st, id, |k| k.auth = v),
                            options: [("none", "No auth"), ("plain", "SASL PLAIN"), ("scram-sha-256", "SASL SCRAM-SHA-256"), ("scram-sha-512", "SASL SCRAM-SHA-512")].map(|(a, b)| SelectOption::new(a, b)).to_vec(),
                        }
                    }
                    if req.auth != "none" {
                        Field { label: "User", input { r#type: "text", value: "{req.user}", oninput: move |e| edit_kafka(st, id, |k| k.user = e.value()) } }
                        Field { label: "Password", hint: "Never synced. A variable such as {{{{password}}}} is.", input { r#type: "password", value: "{req.password}", oninput: move |e| edit_kafka(st, id, |k| k.password = e.value()) } }
                    }
                    label { class: "ws-row", input { r#type: "checkbox", checked: req.tls, onchange: move |e| edit_kafka(st, id, |k| k.tls = e.checked()) } "Use TLS" }
                }
                div { class: "ws-pane",
                    div { class: "ws-row",
                        if ready() { span { class: "ws-tag ok", "Listening" } } else if busy { span { class: "ws-tag", "Connecting…" } }
                        input { class: "ws-grow", r#type: "text", placeholder: "Find in messages", aria_label: "Find in messages", value: "{find}", oninput: move |e| find.set(e.value()) }
                        button { class: "btn btn-ghost", disabled: rows.read().is_empty(), onclick: move |_| { rows.set(Vec::new()); open.set(None) }, "Clear" }
                    }
                    if let Some(e) = problem() { p { class: "ws-error", role: "alert", "{e}" } }
                    if shown.is_empty() { div { class: "side-empty", p { if req.consume { "Messages of the topic show up here." } else { "Sent messages show up here with their offset." } } } }
                    div { class: "ws-list",
                        for (i, r) in shown.into_iter().rev().take(300) {
                            div { key: "{i}",
                                button { class: "ws-list-row", onclick: move |_| open.set(if open() == Some(i) { None } else { Some(i) }),
                                    if r.sent { ActionIcon { name: "arrow-up", size: 13 } } else { ActionIcon { name: "arrow-down", size: 13 } }
                                    if let Some(k) = &r.message.key { span { class: "ws-tag", "{k}" } }
                                    span { class: "ws-clip ws-mono", {r.message.value.clone().unwrap_or_else(|| "(empty)".into())} }
                                    span { class: "ws-push", "{r.message.partition}:{r.message.offset} · {time(r.message.timestamp)}" }
                                }
                                if open() == Some(i) {
                                    pre { class: "ws-output", {body(&r.message)} }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(super::item_pages::when).unwrap_or_default()
}

fn body(m: &Message) -> String {
    let value = m.value.clone().unwrap_or_default();
    let pretty = serde_json::from_str::<serde_json::Value>(&value).ok().and_then(|v| serde_json::to_string_pretty(&v).ok()).unwrap_or(value);
    let headers: String = m.headers.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
    if headers.is_empty() { pretty } else { format!("{headers}\n{pretty}") }
}
