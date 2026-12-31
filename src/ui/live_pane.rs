//! The message side of requests that keep a connection: composer, saved messages and the log.

use std::time::Duration;

use dioxus::prelude::*;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::code_editor::{EditorSyntax, MultilineCodeField};
use super::graphql_editor::GraphqlEditor;
use super::icons::ActionIcon;
use super::workbench::items::{Field, PageSwitch};
use super::workbench::live_actions as act;
use super::workbench::state::WorkbenchState;
use super::{ModalShell, SelectMenu, SelectOption, ToastLevel};
use crate::core::live::{self, Ask, LiveCmd, LiveFrame, LiveSettings, LiveState, LiveView, Watch, Way};
use crate::core::protocols::grpc;
use crate::core::{RequestDraft, RequestProtocol, VariableContext, WsPreset};

/// Follows the connection of a request.
pub fn use_live(id: Uuid) -> Signal<LiveView> {
    let mut shown = use_signal(|| live::view(id));
    use_future(move || async move {
        let mut last = live::version();
        loop {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let now = live::version();
            if now != last {
                last = now;
                let next = live::view(id);
                if *shown.peek() != next {
                    shown.set(next);
                }
            }
        }
    });
    shown
}

/// Connect or Disconnect, in place of Send.
#[component]
pub fn ConnectButton(draft: RequestDraft) -> Element {
    let st = use_context::<WorkbenchState>();
    let view = use_live(draft.id);
    let id = draft.id;
    let gql = draft.protocol == RequestProtocol::GraphqlWs;
    let state = view.read().state;
    let (label, class) = match state {
        LiveState::Closed => (if gql { "Subscribe" } else { "Connect" }, "btn btn-send"),
        LiveState::Connecting => ("Cancel", "btn btn-ghost btn-cancel"),
        LiveState::Open => (if gql { "Unsubscribe" } else { "Disconnect" }, "btn btn-ghost btn-cancel"),
    };
    rsx! {
        button {
            class: "{class}",
            r#type: "button",
            onclick: move |_| if state == LiveState::Closed { act::connect(st, &draft) } else { live::close(id) },
            if state == LiveState::Connecting { span { class: "loading-spinner-cancel" } }
            "{label}"
        }
    }
}

const FORMATS: [(&str, &str); 6] = [("text", "Text"), ("json", "JSON"), ("xml", "XML"), ("html", "HTML"), ("base64", "Binary (Base64)"), ("hex", "Binary (Hex)")];

fn formats() -> Vec<SelectOption> {
    FORMATS.iter().map(|(k, l)| SelectOption::new(*k, *l)).collect()
}

/// The Message tab.
#[component]
pub fn LivePane(draft: RequestDraft, vars: VariableContext, on_change: EventHandler<RequestDraft>, on_save: EventHandler<()>) -> Element {
    let st = use_context::<WorkbenchState>();
    let view = use_live(draft.id);
    let mut saved_open = use_signal(|| !draft.ws_presets.is_empty());
    let mut arg = use_signal(|| 0usize);
    let id = draft.id;
    let open = view.read().state == LiveState::Open;
    let p = draft.protocol;
    // The latest draft, so two quick changes do not undo each other.
    let mut live_draft = use_signal(|| draft.clone());
    if *live_draft.peek() != draft {
        live_draft.set(draft.clone());
    }
    let change = move |f: &dyn Fn(&mut RequestDraft)| {
        let mut live_draft = live_draft;
        let mut d = live_draft.peek().clone();
        f(&mut d);
        live_draft.set(d.clone());
        on_change.call(d);
    };
    if p == RequestProtocol::Mcp {
        return rsx! { McpPane { draft, vars, on_change } };
    }
    if p == RequestProtocol::GraphqlWs {
        let query = if draft.graphql_ws_query.is_empty() { draft.graphql_query.clone() } else { draft.graphql_ws_query.clone() };
        let url = vars.resolve_string(&draft.url);
        let url = match url.trim().split_once("://") {
            Some(("wss", r)) => format!("https://{r}"),
            Some(("ws", r)) => format!("http://{r}"),
            _ => url,
        };
        let headers = draft.headers.iter().filter(|h| h.enabled && !h.key.trim().is_empty() && !h.value.starts_with('<')).map(|h| (vars.resolve_string(&h.key), vars.resolve_string(&h.value))).collect::<Vec<_>>();
        return rsx! {
            div { class: "live",
                GraphqlEditor {
                    query,
                    variables: draft.graphql_variables.clone(),
                    operation: draft.graphql_operation.clone(),
                    url,
                    headers,
                    vars,
                    on_change: move |(q, v): (String, String)| change(&|d| {
                        d.graphql_ws_query = q.clone();
                        d.graphql_variables = v.clone();
                    }),
                    on_operation: move |o: String| change(&|d| d.graphql_operation = o.clone()),
                }
                LiveLog { id, view, on_use: None }
            }
        };
    }
    let sio = p == RequestProtocol::SocketIo;
    let mqtt = p == RequestProtocol::Mqtt;
    let l = draft.live.clone();
    let args = l.sio_args.len();
    let at = arg().min(args);
    let text = match (p, at) {
        (RequestProtocol::WebSocket, _) => draft.ws_message.clone(),
        (RequestProtocol::SocketIo, n) if n > 0 => l.sio_args[n - 1].clone(),
        _ => draft.body.clone(),
    };
    let write = move |d: &mut RequestDraft, text: String| match (p, at) {
        (RequestProtocol::WebSocket, _) => d.ws_message = text,
        (RequestProtocol::SocketIo, n) if n > 0 => {
            if let Some(a) = d.live.sio_args.get_mut(n - 1) {
                *a = text;
            }
        }
        _ => d.body = text,
    };
    let json = sio || l.format == "json";
    let wrong = (json && l.format == "json").then(|| crate::core::lint_json_body(&text).err()).flatten().filter(|_| !text.trim().is_empty());
    let send_label = if mqtt { "Publish" } else { "Send" };
    let syntax = if json { EditorSyntax::Json } else { EditorSyntax::Plain };
    let hint = if mqtt { "Message to publish" } else if sio { "JSON or text" } else { "Compose message" };
    let to_format = text.clone();
    rsx! {
        div { class: "live",
            div { class: "live-top",
                div { class: "live-composer",
                    if sio {
                        div { class: "ws-row wrap",
                            input { r#type: "text", class: "live-name", placeholder: "Event name", aria_label: "Event name", value: "{draft.socketio_event}", oninput: move |e| { let v = e.value(); change(&|d| d.socketio_event = v.clone()) } }
                            div { class: "segmented",
                                for n in 0..=args {
                                    button { key: "{n}", r#type: "button", class: if n == at { "segment active" } else { "segment" }, onclick: move |_| arg.set(n), "Arg {n + 1}" }
                                }
                            }
                            button { class: "btn-icon", r#type: "button", title: "Add argument", aria_label: "Add argument", onclick: move |_| { change(&|d| d.live.sio_args.push(String::new())); arg.set(args + 1); }, ActionIcon { name: "add", size: 13 } }
                            if at > 0 {
                                button { class: "btn-icon", r#type: "button", title: "Remove this argument", aria_label: "Remove this argument", onclick: move |_| { change(&|d| { if at <= d.live.sio_args.len() { d.live.sio_args.remove(at - 1); } }); arg.set(at - 1); }, ActionIcon { name: "close", size: 12 } }
                            }
                        }
                    }
                    if mqtt {
                        div { class: "ws-row wrap",
                            input { r#type: "text", class: "live-name", placeholder: "Topic", aria_label: "Topic to publish to", value: "{draft.mqtt_topic}", oninput: move |e| { let v = e.value(); change(&|d| d.mqtt_topic = v.clone()) } }
                            SelectMenu { aria_label: "Quality of service".to_string(), value: l.mqtt_qos.to_string(), options: qos_options(), on_change: move |v: String| change(&|d| d.live.mqtt_qos = v.parse().unwrap_or(0)) }
                            label { class: "ws-check", input { r#type: "checkbox", checked: l.mqtt_retain, onchange: move |e| { let on = e.checked(); change(&|d| d.live.mqtt_retain = on) } } "Retain" }
                        }
                    }
                    MultilineCodeField {
                        key: "live-{id}-{at}",
                        class: "body-editor".to_string(),
                        value: text.clone(),
                        placeholder: hint.to_string(),
                        rows: Some("6"),
                        vars: Some(vars.clone()),
                        syntax,
                        on_change: move |t: String| change(&|d| write(d, t.clone())),
                        on_submit: Some(EventHandler::new(move |()| {
                            let d = live_draft.peek().clone();
                            act::main_action(st, &d)
                        })),
                    }
                    if let Some((line, col, msg)) = wrong { p { class: "ws-error", "Line {line}, column {col}: {msg}" } }
                    div { class: "ws-row wrap",
                        if !sio {
                            SelectMenu { aria_label: "Message format".to_string(), value: l.format.clone(), options: formats(), on_change: move |v: String| change(&|d| d.live.format = v.clone()) }
                        }
                        button {
                            class: "btn btn-ghost",
                            r#type: "button",
                            onclick: move |_| match crate::core::beautify_json_body(&to_format) {
                                Some(nice) => change(&|d| write(d, nice.clone())),
                                None => st.notify("The message is not valid JSON".to_string(), ToastLevel::Error),
                            },
                            "Beautify"
                        }
                        if sio {
                            label { class: "ws-check", input { r#type: "checkbox", checked: l.sio_ack, onchange: move |e| { let on = e.checked(); change(&|d| d.live.sio_ack = on) } } "Ack" }
                        }
                        if p == RequestProtocol::WebSocket {
                            button { class: "btn btn-ghost", r#type: "button", disabled: !open, onclick: move |_| act::send_cmd(st, id, LiveCmd::Ping), "Ping" }
                        }
                        button { class: "btn btn-ghost ws-push", r#type: "button", aria_pressed: if saved_open() { "true" } else { "false" }, onclick: move |_| saved_open.toggle(), "Saved messages" }
                        button { class: "btn btn-send", r#type: "button", disabled: !open, title: if open { "Send (⌘↵)" } else { "Connect first" }, onclick: move |_| { let d = live_draft.peek().clone(); act::send(st, &d) }, "{send_label}" }
                    }
                }
                if saved_open() { Saved { draft: draft.clone(), text, on_change, on_save, on_pick: move |t: String| change(&|d| write(d, t.clone())) } }
            }
            LiveLog { id, view, on_use: Some(EventHandler::new(move |f: LiveFrame| change(&|d| {
                write(d, f.text.clone());
                if !f.label.is_empty() && f.label != "ack" {
                    if sio { d.socketio_event = f.label.clone(); }
                    if mqtt { d.mqtt_topic = f.label.clone(); }
                }
                if f.binary { d.live.format = "base64".into(); }
            }))) }
        }
    }
}

fn qos_options() -> Vec<SelectOption> {
    ["QoS 0 (at most once)", "QoS 1 (at least once)", "QoS 2 (exactly once)"].iter().enumerate().map(|(i, l)| SelectOption::new(i.to_string(), *l)).collect()
}

/// Messages kept with the request.
#[component]
fn Saved(draft: RequestDraft, text: String, on_change: EventHandler<RequestDraft>, on_save: EventHandler<()>, on_pick: EventHandler<String>) -> Element {
    let mut name = use_signal(String::new);
    let (for_add, for_edit) = (draft.clone(), draft.clone());
    let add = move |_| {
        let mut d = for_add.clone();
        let title = if name().trim().is_empty() { format!("Message {}", d.ws_presets.len() + 1) } else { name().trim().to_string() };
        d.ws_presets.push(WsPreset::new(title, text.clone()));
        name.set(String::new());
        on_change.call(d);
        on_save.call(());
    };
    rsx! {
        div { class: "live-saved",
            div { class: "ws-row",
                input { r#type: "text", placeholder: "Name of this message", aria_label: "Name of this message", value: "{name}", oninput: move |e| name.set(e.value()) }
                button { class: "btn btn-ghost", r#type: "button", onclick: add, "Save" }
            }
            for (i, p) in draft.ws_presets.iter().cloned().enumerate() {
                div { key: "{p.id}", class: "ws-row live-saved-row",
                    button { class: "link-btn ws-clip", r#type: "button", title: "{p.message}", onclick: move |_| on_pick.call(p.message.clone()), "{p.name}" }
                    button {
                        class: "btn-icon ws-push",
                        r#type: "button",
                        title: "Delete message",
                        aria_label: "Delete message",
                        onclick: {
                            let d = for_edit.clone();
                            move |_| {
                                let mut d = d.clone();
                                d.ws_presets.remove(i);
                                on_change.call(d);
                                on_save.call(());
                            }
                        },
                        ActionIcon { name: "delete", size: 12 }
                    }
                }
            }
            if draft.ws_presets.is_empty() { p { class: "hint", "Messages you save here stay with the request." } }
        }
    }
}

/// Text of a frame as the reader asked for it.
fn rendered(f: &LiveFrame, format: &str) -> String {
    use base64::Engine as _;
    let bytes = if f.binary { base64::engine::general_purpose::STANDARD.decode(&f.text).unwrap_or_default() } else { f.text.clone().into_bytes() };
    match format {
        "hex" => bytes.chunks(16).enumerate().map(|(i, c)| {
            let hex: Vec<String> = c.iter().map(|b| format!("{b:02x}")).collect();
            let text: String = c.iter().map(|b| if b.is_ascii_graphic() || *b == b' ' { *b as char } else { '.' }).collect();
            format!("{:08x}  {:<48} {text}", i * 16, hex.join(" "))
        }).collect::<Vec<_>>().join("\n"),
        "base64" => if f.binary { f.text.clone() } else { base64::engine::general_purpose::STANDARD.encode(&bytes) },
        "json" => crate::core::beautify_json_body(&f.text).unwrap_or_else(|| f.text.clone()),
        _ if f.binary => String::from_utf8(bytes).unwrap_or_else(|_| f.text.clone()),
        _ => f.text.clone(),
    }
}

/// Newest message first, with search and filters.
#[component]
pub fn LiveLog(id: Uuid, view: Signal<LiveView>, on_use: Option<EventHandler<LiveFrame>>) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut find = use_signal(String::new);
    let mut only = use_signal(|| "all".to_string());
    let mut opened = use_signal(Vec::<u64>::new);
    let mut format = use_signal(|| "json".to_string());
    let v = view.read();
    let mut labels: Vec<String> = v.frames.iter().filter(|f| matches!(f.way, Way::In | Way::Out)).map(|f| f.label.clone()).filter(|l| !l.is_empty()).collect();
    labels.sort();
    labels.dedup();
    let mut options = vec![SelectOption::new("all", "All messages"), SelectOption::new("in", "Received"), SelectOption::new("out", "Sent"), SelectOption::new("fault", "Errors")];
    options.extend(labels.iter().take(50).map(|l| SelectOption::new(format!("={l}"), l.clone()).in_group("By name")));
    let needle = find().trim().to_lowercase();
    let filter = only();
    let hits: Vec<LiveFrame> = v
        .frames
        .iter()
        .rev()
        .filter(|f| match filter.as_str() {
            "in" => f.way == Way::In,
            "out" => f.way == Way::Out,
            "fault" => f.way == Way::Fault,
            other => other.strip_prefix('=').is_none_or(|l| f.label == l),
        })
        .filter(|f| needle.is_empty() || f.text.to_lowercase().contains(&needle) || f.label.to_lowercase().contains(&needle))
        .take(400)
        .cloned()
        .collect();
    let (status, tone) = match v.state {
        LiveState::Open => ("Connected", "ws-tag ok"),
        LiveState::Connecting => ("Connecting…", "ws-tag warn"),
        LiveState::Closed => ("Disconnected", "ws-tag"),
    };
    let since = v.opened.filter(|_| v.state == LiveState::Open).map(|t| format!("since {}", t.with_timezone(&chrono::Local).format("%H:%M:%S"))).unwrap_or_default();
    let total = v.frames.len();
    let (sent, received) = (v.frames.iter().filter(|f| f.way == Way::Out).count(), v.frames.iter().filter(|f| f.way == Way::In).count());
    let export = move |_| async move {
        let all = view.peek().frames.clone();
        let Some(file) = rfd::AsyncFileDialog::new().set_file_name("messages.json").save_file().await else { return };
        let way = |w: Way| match w { Way::In => "received", Way::Out => "sent", Way::Info => "info", Way::Fault => "error" };
        let list: Vec<Value> = all.iter().map(|f| json!({ "at": f.at, "type": way(f.way), "name": f.label, "text": f.text, "base64": f.binary })).collect();
        match file.write(serde_json::to_string_pretty(&list).unwrap_or_default().as_bytes()).await {
            Ok(()) => st.notify(format!("{} messages saved", list.len()), ToastLevel::Success),
            Err(e) => st.notify(e.to_string(), ToastLevel::Error),
        }
    };
    rsx! {
        section { class: "live-log", "aria-label": "Messages",
            div { class: "ws-row wrap",
                strong { "Messages" }
                span { class: "{tone}", title: "{since}", span { class: "ws-dot" } "{status}" }
                span { class: "hint", "{sent} sent, {received} received" }
                input { r#type: "text", class: "ws-push", placeholder: "Search", aria_label: "Search messages", value: "{find}", oninput: move |e| find.set(e.value()) }
                SelectMenu { aria_label: "Show messages".to_string(), value: filter.clone(), options, on_change: move |v| only.set(v) }
                SelectMenu { aria_label: "Show content as".to_string(), value: format(), options: vec![SelectOption::new("json", "JSON"), SelectOption::new("text", "Text"), SelectOption::new("hex", "Hex"), SelectOption::new("base64", "Base64")], on_change: move |v| format.set(v) }
                button { class: "btn btn-ghost", r#type: "button", disabled: total == 0, onclick: export, "Save to file" }
                button { class: "btn btn-ghost", r#type: "button", disabled: total == 0, onclick: move |_| live::clear(id), "Clear" }
            }
            div { class: "live-frames",
                if hits.is_empty() {
                    div { class: "side-empty", p { if total == 0 { "Messages appear here once you connect." } else { "No message matches the filter." } } }
                }
                for f in hits {
                    {
                        let fid = f.id;
                        let is_open = opened.read().contains(&fid);
                        let (icon, tone, what) = match f.way {
                            Way::In => ("arrow-down", "in", "Received"),
                            Way::Out => ("arrow-up", "out", "Sent"),
                            Way::Info => ("check", "info", "Status"),
                            Way::Fault => ("close", "fault", "Error"),
                        };
                        let time = f.at.with_timezone(&chrono::Local).format("%H:%M:%S%.3f").to_string();
                        let short: String = if f.binary { format!("Binary, {} bytes", f.bytes) } else { f.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect() };
                        let hue = hue(&f.label);
                        let full = if is_open { rendered(&f, &format()) } else { String::new() };
                        let copy = full.clone();
                        let used = f.clone();
                        rsx! {
                            div { key: "{fid}", class: "live-frame {tone}",
                                button {
                                    class: "live-frame-head",
                                    r#type: "button",
                                    aria_expanded: if is_open { "true" } else { "false" },
                                    onclick: move |_| opened.with_mut(|o| if let Some(i) = o.iter().position(|x| *x == fid) { o.remove(i); } else { o.push(fid); }),
                                    span { class: "live-way", title: "{what}", ActionIcon { name: icon, size: 13 } }
                                    if !f.label.is_empty() { span { class: "ws-tag", style: "color: hsl({hue} 65% 45%)", "{f.label}" } }
                                    span { class: "ws-clip", "{short}" }
                                    span { class: "hint ws-push", "{time}" }
                                }
                                if is_open {
                                    div { class: "live-frame-body",
                                        pre { "{full}" }
                                        if !f.more.is_empty() {
                                            table { class: "ws-table", tbody { for (i, (k, v)) in f.more.iter().enumerate() { tr { key: "{i}", td { "{k}" } td { "{v}" } } } } }
                                        }
                                        div { class: "ws-row",
                                            span { class: "hint", "{f.bytes} bytes" }
                                            button { class: "btn btn-ghost ws-push", r#type: "button", onclick: move |_| { super::copy_to_clipboard(&copy); st.notify("Copied".to_string(), ToastLevel::Success) }, "Copy" }
                                            if let (Some(on_use), Way::In | Way::Out) = (on_use, f.way) {
                                                button { class: "btn btn-ghost", r#type: "button", onclick: move |_| on_use.call(used.clone()), "Edit and send again" }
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
}

/// The same color for the same event or topic.
fn hue(label: &str) -> u32 {
    label.bytes().fold(17u32, |h, b| h.wrapping_mul(31).wrapping_add(b.into())) % 360
}

/// Socket.IO events or MQTT topics to listen to.
#[component]
pub fn WatchList(draft: RequestDraft, on_change: EventHandler<RequestDraft>) -> Element {
    let st = use_context::<WorkbenchState>();
    let view = use_live(draft.id);
    let mqtt = draft.protocol == RequestProtocol::Mqtt;
    let list = if mqtt { draft.live.mqtt_topics.clone() } else { draft.live.sio_events.clone() };
    let id = draft.id;
    let open = view.read().state == LiveState::Open;
    let topics = view.read().topics.clone();
    let vars = st.effective_vars_for_request(&draft);
    let before = list.clone();
    let save = move |next: Vec<Watch>| {
        let mut d = draft.clone();
        if mqtt { d.live.mqtt_topics = next.clone() } else { d.live.sio_events = next.clone() }
        on_change.call(d);
        if !open {
            return;
        }
        // A change takes effect at once.
        if mqtt {
            for old in before.iter().filter(|o| o.on && !next.iter().any(|n| n.on && n.name == o.name && n.qos == o.qos)) {
                let _ = live::send(id, LiveCmd::Unsubscribe(vars.resolve_string(&old.name)));
            }
        } else {
            let names = next.iter().filter(|w| w.on && !w.name.trim().is_empty()).map(|w| vars.resolve_string(w.name.trim())).collect();
            let _ = live::send(id, LiveCmd::Listen(names));
        }
    };
    let what = if mqtt { "Topic" } else { "Event" };
    let mut rows = list.clone();
    rows.push(Watch { on: true, ..Default::default() });
    let last = rows.len() - 1;
    let vars = st.effective_vars_for_request(&st.draft.peek());
    rsx! {
        p { class: "hint", if mqtt { "Topics to receive. You can use + for one level and # for all levels below." } else { "Events to show. With none listed, every event of the server is shown." } }
        table { class: "ws-pairs",
            thead { tr { th { "On" } th { "{what}" } if mqtt { th { "Quality of service" } } th { "Description" } if mqtt { th { "State" } } th {} } }
            tbody {
                for (i, w) in rows.into_iter().enumerate() {
                    {
                        let edit = {
                            let (list, save) = (list.clone(), save.clone());
                            move |change: &dyn Fn(&mut Watch)| {
                                let mut next = list.clone();
                                if i == next.len() {
                                    next.push(Watch { on: true, ..Default::default() });
                                }
                                change(&mut next[i]);
                                save(next);
                            }
                        };
                        let (e1, e2, e3, e4) = (edit.clone(), edit.clone(), edit.clone(), edit);
                        let name = vars.resolve_string(w.name.trim());
                        let subscribed = topics.iter().any(|t| t.0 == name);
                        let qos = w.qos;
                        let (list, save) = (list.clone(), save.clone());
                        rsx! {
                            tr { key: "{i}",
                                td { input { r#type: "checkbox", aria_label: "Listen", checked: w.on, disabled: i == last, onchange: move |e| { let on = e.checked(); e1(&|w| w.on = on) } } }
                                td { input { r#type: "text", placeholder: "{what}", aria_label: "{what}", value: "{w.name}", oninput: move |e| { let v = e.value(); e2(&|w| w.name = v.clone()) } } }
                                if mqtt { td { SelectMenu { aria_label: "Quality of service".to_string(), value: qos.to_string(), options: qos_options(), on_change: move |v: String| e3(&|w| w.qos = v.parse().unwrap_or(0)) } } }
                                td { input { r#type: "text", placeholder: "Description", aria_label: "Description", value: "{w.description}", oninput: move |e| { let v = e.value(); e4(&|w| w.description = v.clone()) } } }
                                if mqtt {
                                    td {
                                        if i != last && open {
                                            if subscribed {
                                                button { class: "btn btn-ghost", r#type: "button", onclick: move |_| act::send_cmd(st, id, LiveCmd::Unsubscribe(name.clone())), "Unsubscribe" }
                                            } else {
                                                button { class: "btn btn-ghost", r#type: "button", disabled: name.is_empty(), onclick: move |_| act::send_cmd(st, id, LiveCmd::Subscribe { topic: name.clone(), qos }), "Subscribe" }
                                            }
                                        }
                                    }
                                }
                                td { class: "ws-pairs-x",
                                    if i != last {
                                        button { class: "btn-icon", r#type: "button", title: "Remove", aria_label: "Remove", onclick: move |_| { let mut next = list.clone(); next.remove(i); save(next); }, ActionIcon { name: "close", size: 12 } }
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

/// Settings that belong to the protocol, above the common ones.
#[component]
pub fn LiveSettingsForm(draft: RequestDraft, on_change: EventHandler<RequestDraft>) -> Element {
    let l = draft.live.clone();
    let p = draft.protocol;
    let d0 = draft.clone();
    let set = move |f: &dyn Fn(&mut LiveSettings)| {
        let mut d = d0.clone();
        f(&mut d.live);
        on_change.call(d);
    };
    let sets = [(); 14].map(|()| set.clone());
    let [s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13, s14] = sets;
    let reconnects = !matches!(p, RequestProtocol::GraphqlWs | RequestProtocol::Mcp | RequestProtocol::Grpc);
    let d1 = draft.clone();
    rsx! {
        div { class: "ws-form live-settings",
            if matches!(p, RequestProtocol::WebSocket | RequestProtocol::GraphqlWs) {
                Field { label: "Subprotocols", hint: "Separated by commas",
                    input { r#type: "text", value: "{l.subprotocols}", oninput: move |e| { let v = e.value(); s1(&|l| l.subprotocols = v.clone()) } }
                }
            }
            if p == RequestProtocol::SocketIo {
                Field { label: "Client version",
                    SelectMenu { aria_label: "Client version".to_string(), value: l.sio_version.clone(), options: vec![SelectOption::new("4", "3 and 4"), SelectOption::new("2", "2")], on_change: move |v: String| s2(&|l| l.sio_version = v.clone()) }
                }
                Field { label: "Handshake path", input { r#type: "text", value: "{l.sio_path}", oninput: move |e| { let v = e.value(); s3(&|l| l.sio_path = v.clone()) } } }
            }
            if p == RequestProtocol::Mqtt {
                Field { label: "MQTT version",
                    SelectMenu { aria_label: "MQTT version".to_string(), value: l.mqtt_version.clone(), options: vec![SelectOption::new("5", "5"), SelectOption::new("3.1.1", "3.1.1")], on_change: move |v: String| s4(&|l| l.mqtt_version = v.clone()) }
                }
                Field { label: "Client ID", hint: "Empty makes one for each connection",
                    input { r#type: "text", value: "{draft.mqtt_client_id}", oninput: move |e| { let mut d = d1.clone(); d.mqtt_client_id = e.value(); on_change.call(d) } }
                }
                Field { label: "Keep alive (seconds)", input { r#type: "number", min: "5", value: "{l.mqtt_keep_alive}", onchange: move |e| { if let Ok(n) = e.value().parse::<u16>() { s5(&|l| l.mqtt_keep_alive = n.max(5)) } } } }
                label { class: "ws-check", input { r#type: "checkbox", checked: l.mqtt_clean, onchange: move |e| { let on = e.checked(); s6(&|l| l.mqtt_clean = on) } } "Start with a clean session" }
                if l.mqtt_version == "5" {
                    Field { label: "Session expiry (seconds)", hint: "0 ends the session with the connection", input { r#type: "number", min: "0", value: "{l.mqtt_expiry}", onchange: move |e| { if let Ok(n) = e.value().parse() { s7(&|l| l.mqtt_expiry = n) } } } }
                }
                h4 { "Last will" }
                Field { label: "Topic", hint: "The broker publishes this message when the connection is lost", input { r#type: "text", value: "{l.mqtt_will_topic}", oninput: move |e| { let v = e.value(); s8(&|l| l.mqtt_will_topic = v.clone()) } } }
                Field { label: "Message", input { r#type: "text", value: "{l.mqtt_will_message}", oninput: move |e| { let v = e.value(); s9(&|l| l.mqtt_will_message = v.clone()) } } }
                Field { label: "Quality of service", SelectMenu { aria_label: "Quality of service of the last will".to_string(), value: l.mqtt_will_qos.to_string(), options: qos_options(), on_change: move |v: String| s10(&|l| l.mqtt_will_qos = v.parse().unwrap_or(0)) } }
                label { class: "ws-check", input { r#type: "checkbox", checked: l.mqtt_will_retain, onchange: move |e| { let on = e.checked(); s11(&|l| l.mqtt_will_retain = on) } } "Retain the last will" }
                h4 { "Connection" }
            }
            if reconnects {
                Field { label: "Reconnection attempts", hint: "0 does not reconnect", input { r#type: "number", min: "0", max: "100", value: "{l.reconnect_attempts}", onchange: move |e| { if let Ok(n) = e.value().parse() { s12(&|l| l.reconnect_attempts = n) } } } }
                Field { label: "Time between attempts (ms)", input { r#type: "number", min: "100", value: "{l.reconnect_ms}", onchange: move |e| { if let Ok(n) = e.value().parse::<u64>() { s13(&|l| l.reconnect_ms = n.max(100)) } } } }
                Field { label: "Largest message (MB)", input { r#type: "number", min: "0", value: "{l.max_message_mb}", onchange: move |e| { if let Ok(n) = e.value().parse() { s14(&|l| l.max_message_mb = n) } } } }
            }
        }
    }
}

// ---------------------------------------------------------------------- MCP

/// Inputs for an object described by a JSON Schema.
#[component]
pub fn SchemaForm(schema: Value, value: Value, on_change: EventHandler<Value>) -> Element {
    let fields: Vec<(String, Value)> = schema["properties"].as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
    let required: Vec<String> = schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    if fields.is_empty() {
        return rsx! { p { class: "hint", "No input is needed." } };
    }
    rsx! {
        div { class: "ws-form",
            for (name, s) in fields {
                {
                    let current = value.get(&name).cloned();
                    let kind = s["type"].as_str().or(s["type"][0].as_str()).unwrap_or(if s["enum"].is_array() { "string" } else { "object" }).to_string();
                    let title = s["title"].as_str().unwrap_or(&name).to_string();
                    let label = if required.contains(&name) { format!("{title} *") } else { title };
                    let hint = s["description"].as_str().unwrap_or_default().to_string();
                    let choices: Vec<Value> = s["enum"].as_array().cloned().unwrap_or_default();
                    let shown = match &current {
                        None | Some(Value::Null) => String::new(),
                        Some(Value::String(t)) => t.clone(),
                        Some(v) => v.to_string(),
                    };
                    let value = value.clone();
                    let k = name.clone();
                    let set = move |v: Option<Value>| {
                        let mut all = value.as_object().cloned().unwrap_or_default();
                        match v { Some(v) => { all.insert(k.clone(), v); } None => { all.remove(&k); } }
                        on_change.call(Value::Object(all));
                    };
                    let example = s["default"].as_str().or(s["examples"][0].as_str()).unwrap_or_default().to_string();
                    rsx! {
                        Field { key: "{name}", label, hint,
                            if !choices.is_empty() {
                                SelectMenu {
                                    aria_label: name.clone(),
                                    value: shown,
                                    options: std::iter::once(SelectOption::new("", "Not set")).chain(choices.iter().map(|c| { let t = c.as_str().map_or_else(|| c.to_string(), str::to_string); SelectOption::new(t.clone(), t) })).collect::<Vec<_>>(),
                                    on_change: move |v: String| set(choices.iter().find(|c| c.as_str().map_or_else(|| c.to_string(), str::to_string) == v).cloned()),
                                }
                            } else if kind == "boolean" {
                                SelectMenu { aria_label: name.clone(), value: shown, options: vec![SelectOption::new("", "Not set"), SelectOption::new("true", "true"), SelectOption::new("false", "false")], on_change: move |v: String| set(v.parse::<bool>().ok().map(Value::Bool)) }
                            } else if kind == "number" || kind == "integer" {
                                input { r#type: "number", step: if kind == "integer" { "1" } else { "any" }, value: "{shown}", onchange: move |e| set(serde_json::from_str::<Value>(e.value().trim()).ok().filter(Value::is_number)) }
                            } else if kind == "string" {
                                input { r#type: "text", placeholder: "{example}", value: "{shown}", oninput: move |e| { let v = e.value(); set((!v.is_empty()).then(|| v.into())) } }
                            } else {
                                textarea { rows: "3", placeholder: if kind == "array" { "[ ]" } else { "{{ }}" }, initial_value: "{shown}", onchange: move |e| { let v = e.value(); set(if v.trim().is_empty() { None } else { Some(serde_json::from_str(&v).unwrap_or(Value::String(v))) }) } }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The places of a resource template as a schema.
fn template_schema(uri: &str) -> Value {
    let mut fields = Map::new();
    for part in uri.split('{').skip(1) {
        let name = part.split('}').next().unwrap_or_default().trim_start_matches(['+', '#', '/', '?', '&']);
        for n in name.split(',').filter(|n| !n.is_empty()) {
            fields.insert(n.trim_end_matches('*').to_string(), json!({ "type": "string" }));
        }
    }
    json!({ "properties": fields })
}

#[component]
fn McpPane(draft: RequestDraft, vars: VariableContext, on_change: EventHandler<RequestDraft>) -> Element {
    let st = use_context::<WorkbenchState>();
    let view = use_live(draft.id);
    let mut find = use_signal(String::new);
    let mut as_json = use_signal(|| false);
    let mut debug = use_signal(|| false);
    let id = draft.id;
    let l = draft.live.clone();
    let http = l.mcp_transport == "http";
    let v = view.read();
    let open = v.state == LiveState::Open;
    let part = l.mcp_part.clone();
    let list = |k: &str| v.catalog[k].as_array().cloned().unwrap_or_default();
    let mut found = list(&part);
    if part == "resources" {
        found.extend(list("templates"));
    }
    let counts: Vec<(String, String)> = [("tools", "Tools"), ("resources", "Resources"), ("prompts", "Prompts")].iter().map(|(k, l)| (k.to_string(), format!("{l} ({})", list(k).len() + if *k == "resources" { list("templates").len() } else { 0 }))).collect();
    // A resource is known by its address, the rest by name.
    let key = |i: &Value| i["uri"].as_str().or(i["uriTemplate"].as_str()).or(i["name"].as_str()).unwrap_or_default().to_string();
    let needle = find().trim().to_lowercase();
    let picked = found.iter().find(|i| key(i) == draft.mcp_tool_name).cloned();
    let schema = picked.as_ref().map(|p| match part.as_str() {
        "resources" => template_schema(p["uriTemplate"].as_str().unwrap_or_default()),
        "prompts" => {
            let args = p["arguments"].as_array().cloned().unwrap_or_default();
            json!({
                "properties": args.iter().map(|a| (a["name"].as_str().unwrap_or_default().to_string(), json!({ "type": "string", "description": a["description"] }))).collect::<Map<_, _>>(),
                "required": args.iter().filter(|a| a["required"] == true).map(|a| a["name"].clone()).collect::<Vec<_>>()
            })
        }
        _ => p["inputSchema"].clone(),
    });
    let args: Value = serde_json::from_str(&draft.mcp_tool_args_json).unwrap_or(json!({}));
    let d0 = draft.clone();
    let set = move |f: &dyn Fn(&mut RequestDraft)| {
        let mut d = d0.clone();
        f(&mut d);
        on_change.call(d);
    };
    let sets = [(); 8].map(|()| set.clone());
    let [s1, s2, s3, s4, s5, s6, s7, s8] = sets;
    let run = draft.clone();
    let ask = v.asks.first().cloned();
    let shown: Vec<Value> = found.into_iter().filter(|i| needle.is_empty() || key(i).to_lowercase().contains(&needle) || i["description"].as_str().unwrap_or_default().to_lowercase().contains(&needle)).collect();
    let notes = v.catalog["server"]["instructions"].as_str().unwrap_or_default().to_string();
    rsx! {
        div { class: "live",
            div { class: "ws-row wrap",
                PageSwitch { value: l.mcp_transport.clone(), options: vec![("stdio".to_string(), "STDIO".to_string()), ("http".to_string(), "HTTP".to_string())], on_change: move |v: String| s1(&|d| d.live.mcp_transport = v.clone()) }
                if http {
                    span { class: "hint", "The address above is the MCP endpoint." }
                    button { class: "btn btn-ghost ws-push", r#type: "button", onclick: move |_| debug.set(true), "OAuth debugger" }
                } else {
                    input { r#type: "text", class: "live-command", placeholder: "Command, such as npx", aria_label: "Command", value: "{draft.mcp_command}", oninput: move |e| { let v = e.value(); s2(&|d| d.mcp_command = v.clone()) } }
                    input { r#type: "text", class: "live-args", placeholder: "Arguments", aria_label: "Arguments", value: "{draft.mcp_args}", oninput: move |e| { let v = e.value(); s3(&|d| d.mcp_args = v.clone()) } }
                }
            }
            if !http {
                details { class: "ws-more",
                    summary { "Environment variables" }
                    textarea { rows: "3", placeholder: "API_KEY={{{{api_key}}}}", aria_label: "Environment variables", initial_value: "{l.mcp_env}", onchange: move |e| { let v = e.value(); s4(&|d| d.live.mcp_env = v.clone()) } }
                }
            }
            div { class: "gql-parts live-mcp",
                div { class: "gql-explorer",
                    PageSwitch { value: part.clone(), options: counts, on_change: move |v: String| s5(&|d| { d.live.mcp_part = v.clone(); d.mcp_tool_name.clear(); d.mcp_tool_args_json = "{}".into(); }) }
                    input { r#type: "text", placeholder: "Find", aria_label: "Find in the list", value: "{find}", oninput: move |e| find.set(e.value()) }
                    div { class: "gql-tree",
                        if shown.is_empty() { p { class: "hint", if open { "The server offers none." } else { "Connect to see what the server offers." } } }
                        for item in shown {
                            {
                                let k = key(&item);
                                let title = item["title"].as_str().or(item["name"].as_str()).unwrap_or(&k).to_string();
                                let about = item["description"].as_str().unwrap_or_default().to_string();
                                let set = s6.clone();
                                rsx! {
                                    button { key: "{k}", r#type: "button", class: if k == draft.mcp_tool_name { "live-tool active" } else { "live-tool" }, title: "{about}",
                                        onclick: move |_| set(&|d| { if d.mcp_tool_name != k { d.mcp_tool_name = k.clone(); d.mcp_tool_args_json = "{}".into(); } }),
                                        strong { class: "ws-clip", "{title}" }
                                        span { class: "hint ws-clip", "{about}" }
                                    }
                                }
                            }
                        }
                    }
                }
                div { class: "gql-editors",
                    div { class: "ws-row",
                        strong { class: "ws-clip", if draft.mcp_tool_name.is_empty() { "Choose an item from the list" } else { "{draft.mcp_tool_name}" } }
                        button { class: "btn btn-ghost ws-push", r#type: "button", aria_pressed: if as_json() { "true" } else { "false" }, onclick: move |_| as_json.toggle(), "JSON" }
                        button { class: "btn btn-send", r#type: "button", disabled: !open || draft.mcp_tool_name.is_empty(), onclick: move |_| act::send(st, &run), "Run" }
                    }
                    if let Some(p) = &picked { if let Some(d) = p["description"].as_str() { p { class: "live-about", "{d}" } } }
                    if as_json() || (schema.is_none() && !draft.mcp_tool_name.is_empty()) {
                        MultilineCodeField { class: "body-editor".to_string(), value: draft.mcp_tool_args_json.clone(), rows: Some("8"), vars: Some(vars.clone()), syntax: EditorSyntax::Json, on_change: move |t: String| s7(&|d| d.mcp_tool_args_json = t.clone()) }
                    } else if let Some(schema) = schema {
                        SchemaForm { key: "{draft.mcp_tool_name}", schema, value: args, on_change: move |v: Value| s8(&|d| d.mcp_tool_args_json = serde_json::to_string_pretty(&v).unwrap_or_default()) }
                    } else if !notes.is_empty() {
                        p { class: "live-about", "{notes}" }
                    }
                }
            }
            LiveLog { id, view, on_use: None }
        }
        if let Some(ask) = ask { AskDialog { key: "{ask.id}", id, ask } }
        if debug() { OauthDebugger { draft: draft.clone(), on_change, on_close: move |()| debug.set(false) } }
    }
}

/// The server waits for an answer of the person.
#[component]
fn AskDialog(id: Uuid, ask: Ask) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut value = use_signal(|| json!({}));
    let mut text = use_signal(String::new);
    let sampling = ask.method == "sampling/createMessage";
    let schema = ask.params["requestedSchema"].clone();
    let missing: Vec<String> = schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|k| value.read().get(k).is_none()).map(str::to_string).collect();
    let answer = move |result: Result<Value, String>| act::send_cmd(st, id, LiveCmd::Answer { id: ask.id.clone(), result });
    let (a1, a2, a3) = (answer.clone(), answer.clone(), answer);
    let title = if sampling { "The server asks for a model answer" } else { "The server asks for input" };
    let messages = serde_json::to_string_pretty(&ask.params["messages"]).unwrap_or_default();
    let refuse = move || if sampling { Err("The person refused".to_string()) } else { Ok(json!({ "action": "decline" })) };
    let cancel = move || if sampling { Err("The person refused".to_string()) } else { Ok(json!({ "action": "cancel" })) };
    rsx! {
        ModalShell { title: title.to_string(), on_close: move |()| a1(cancel()),
            div { class: "modal-body",
                if sampling {
                    pre { class: "live-about", "{messages}" }
                    Field { label: "Answer", textarea { rows: "6", oninput: move |e| text.set(e.value()) } }
                } else {
                    p { {ask.params["message"].as_str().unwrap_or("The server needs more details.")} }
                    SchemaForm { schema, value: value(), on_change: move |v| value.set(v) }
                    p { class: "hint", "Do not enter passwords or keys here: the server receives what you write." }
                }
            }
            div { class: "modal-actions",
                button { class: "btn btn-ghost", r#type: "button", onclick: move |_| a2(refuse()), "Decline" }
                button {
                    class: "btn btn-send",
                    r#type: "button",
                    disabled: if sampling { text().trim().is_empty() } else { !missing.is_empty() },
                    onclick: move |_| a3(Ok(if sampling {
                        json!({ "role": "assistant", "content": { "type": "text", "text": text() }, "model": "person", "stopReason": "endTurn" })
                    } else {
                        json!({ "action": "accept", "content": value() })
                    })),
                    "Submit"
                }
            }
        }
    }
}

/// Shows each step of the login of an MCP server and fills in Authorization.
#[component]
fn OauthDebugger(draft: RequestDraft, on_change: EventHandler<RequestDraft>, on_close: EventHandler<()>) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut found = use_signal(|| None::<Result<live::Discovery, String>>);
    let mut client = use_signal(|| None::<Result<(String, String), String>>);
    let mut busy = use_signal(|| true);
    let url = st.effective_vars_for_request(&draft).resolve_string(&draft.url);
    let skip = !draft.settings.ssl_verify;
    use_future(move || {
        let url = url.clone();
        async move {
            let r = live::runtime().spawn(live::discover(url, skip)).await.unwrap_or_else(|e| Err(e.to_string()));
            found.set(Some(r));
            busy.set(false);
        }
    });
    let redirect = if draft.auth.oauth2.redirect_uri.is_empty() { "http://127.0.0.1:8765/callback".to_string() } else { draft.auth.oauth2.redirect_uri.clone() };
    let place = redirect.clone();
    let register = move |_| {
        let Some(Ok(d)) = found.peek().clone() else { return };
        let redirect = redirect.clone();
        busy.set(true);
        spawn(async move {
            let r = live::runtime().spawn(live::register(d.registration_url, redirect, d.scope, skip)).await.unwrap_or_else(|e| Err(e.to_string()));
            client.set(Some(r));
            busy.set(false);
        });
    };
    let apply = move |_| {
        let Some(Ok(f)) = found.peek().clone() else { return };
        let mut d = draft.clone();
        d.auth.auth_type = crate::core::AuthType::Oauth2;
        let o = &mut d.auth.oauth2;
        o.grant = crate::core::OAuth2Grant::AuthorizationCode;
        o.auth_url = f.auth_url;
        o.token_url = f.token_url;
        o.scope = f.scope;
        o.use_pkce = true;
        o.redirect_uri = place.clone();
        if let Some(Ok((id, secret))) = client.peek().clone() {
            o.client_id = id;
            o.client_secret = secret;
        }
        on_change.call(d);
        st.notify("Login details are in Authorization. Choose Get token there".to_string(), ToastLevel::Success);
        on_close.call(());
    };
    let ready = matches!(found.read().as_ref(), Some(Ok(d)) if !d.auth_url.is_empty());
    let can_register = matches!(found.read().as_ref(), Some(Ok(d)) if !d.registration_url.is_empty());
    rsx! {
        ModalShell { title: "OAuth debugger".to_string(), on_close,
            div { class: "modal-body live-oauth",
                match found.read().as_ref() {
                    None => rsx! { p { "Following the login steps…" } },
                    Some(Err(e)) => rsx! { p { class: "ws-error", "{e}" } },
                    Some(Ok(d)) => rsx! {
                        for (i, (title, ok, text)) in d.steps.iter().enumerate() {
                            details { key: "{i}", open: !ok,
                                summary { span { class: if *ok { "ws-tag ok" } else { "ws-tag warn" }, if *ok { "Done" } else { "Check" } } " {title}" }
                                pre { "{text}" }
                            }
                        }
                    },
                }
                match client.read().as_ref() {
                    None => rsx! {},
                    Some(Ok((id, _))) => rsx! { p { span { class: "ws-tag ok", "Done" } " Registered as client {id}" } },
                    Some(Err(e)) => rsx! { p { class: "ws-error", "Registration failed: {e}" } },
                }
            }
            div { class: "modal-actions",
                button { class: "btn btn-ghost", r#type: "button", disabled: busy() || !can_register, title: "Creates a client for PutMan at the login server", onclick: register, "Register PutMan as client" }
                button { class: "btn btn-send", r#type: "button", disabled: busy() || !ready, onclick: apply, "Use in Authorization" }
            }
        }
    }
}

// ---------------------------------------------------------------------- gRPC

#[component]
pub fn GrpcPane(draft: RequestDraft, vars: VariableContext, on_change: EventHandler<RequestDraft>) -> Element {
    let st = use_context::<WorkbenchState>();
    let view = use_live(draft.id);
    let id = draft.id;
    let target = act::grpc_target(st, &draft);
    let mut schema = use_signal(|| target.as_ref().ok().and_then(grpc::known_schema));
    let mut problem = use_signal(|| None::<String>);
    let mut loading = use_signal(|| false);
    let mut find = use_signal(String::new);
    let load = move |t: Result<crate::core::GrpcTarget, String>, again: bool| {
        spawn(async move {
            loading.set(true);
            let r = match t {
                Ok(t) => live::runtime().spawn(async move { grpc::schema_of(&t, again).await }).await.unwrap_or_else(|e| Err(e.to_string())),
                Err(e) => Err(e),
            };
            match r {
                Ok(s) => {
                    schema.set(Some(s));
                    problem.set(None);
                }
                Err(e) => problem.set(Some(e)),
            }
            loading.set(false);
        });
    };
    // Files are read at once; a server is only asked when the person wants it.
    let files = (draft.live.protos.clone(), draft.live.proto_folders.clone());
    let from_files = target.clone();
    use_effect(use_reactive!(|(files,)| {
        if !files.0.is_empty() {
            load(from_files.clone(), true);
        }
    }));
    let d0 = draft.clone();
    let set = move |f: &dyn Fn(&mut RequestDraft)| {
        let mut d = d0.clone();
        f(&mut d);
        on_change.call(d);
    };
    let sets = [(); 8].map(|()| set.clone());
    let [s1, s2, s3, s4, s5, s6, s7, s8] = sets;
    let pick_files = move |_| {
        let set = s1.clone();
        async move {
            let Some(files) = rfd::AsyncFileDialog::new().add_filter("Protocol Buffers", &["proto"]).pick_files().await else { return };
            let names: Vec<String> = files.iter().map(|f| f.path().display().to_string()).collect();
            set(&|d| {
                for n in &names {
                    if !d.live.protos.contains(n) {
                        d.live.protos.push(n.clone());
                    }
                }
            });
        }
    };
    let pick_folder = move |_| {
        let set = s2.clone();
        async move {
            let Some(folder) = rfd::AsyncFileDialog::new().pick_folder().await else { return };
            let name = folder.path().display().to_string();
            set(&|d| if !d.live.proto_folders.contains(&name) { d.live.proto_folders.push(name.clone()) });
        }
    };
    let s = schema.read();
    let needle = find().trim().to_lowercase();
    let options: Vec<SelectOption> = s.iter().flat_map(|s| &s.services).flat_map(|sv| {
        sv.methods.iter().map(move |m| SelectOption::new(format!("{}/{}", sv.name, m.name), format!("{} ({})", m.name, m.kind())).in_group(sv.name.clone()))
    }).filter(|o| needle.is_empty() || o.value.to_lowercase().contains(&needle)).collect();
    let many = s.iter().flat_map(|s| &s.services).map(|x| x.methods.len()).sum::<usize>() > 15;
    let resolved = vars.resolve_string(&draft.grpc_method);
    let method = s.as_ref().and_then(|s| s.method(&resolved)).map(|m| m.1.clone());
    let streaming = method.as_ref().is_some_and(|m| m.client_stream || m.server_stream);
    let client_stream = method.as_ref().is_some_and(|m| m.client_stream);
    let open = view.read().state == LiveState::Open;
    let example = method.as_ref().and_then(|m| s.as_ref().map(|s| serde_json::to_string_pretty(&s.sample(&m.input)).unwrap_or_default()));
    let wrong = method.as_ref().zip(s.as_ref()).and_then(|(m, s)| {
        let text = vars.resolve_string(&draft.body);
        if text.trim().is_empty() {
            return None;
        }
        match serde_json::from_str::<Value>(&text) {
            Err(e) => Some(format!("Line {}: {e}", e.line())),
            Ok(Value::Array(_)) if m.client_stream => None,
            Ok(v) => s.encode(&m.input, &v).err(),
        }
    });
    let kind = method.as_ref().map(|m| m.kind()).unwrap_or_default();
    let again = target.clone();
    let now = draft.clone();
    let by_files = !draft.live.protos.is_empty();
    rsx! {
        div { class: "live",
            div { class: "ws-row wrap",
                if options.is_empty() {
                    input { r#type: "text", class: "live-args", placeholder: "package.Service/Method", aria_label: "Method", value: "{draft.grpc_method}", oninput: move |e| { let v = e.value(); s3(&|d| d.grpc_method = v.clone()) } }
                } else {
                    SelectMenu { class: "live-method".to_string(), aria_label: "Method".to_string(), value: draft.grpc_method.clone(), options, on_change: move |v: String| s4(&|d| d.grpc_method = v.clone()) }
                }
                if many { input { r#type: "text", placeholder: "Find a method", aria_label: "Find a method", value: "{find}", oninput: move |e| find.set(e.value()) } }
                if !kind.is_empty() { span { class: "ws-tag", "{kind}" } }
                button { class: "btn btn-ghost", r#type: "button", disabled: loading(), onclick: move |_| load(again.clone(), true), if loading() { "Loading…" } else if by_files { "Reload files" } else { "Use server reflection" } }
                button { class: "btn btn-ghost", r#type: "button", onclick: pick_files, "Import .proto files" }
            }
            if by_files {
                div { class: "ws-row wrap",
                    for (i, f) in draft.live.protos.iter().cloned().enumerate() {
                        span { key: "{f}", class: "ws-tag", title: "{f}", {f.rsplit(['/', '\\']).next().unwrap_or(&f).to_string()}
                            button { class: "btn-icon", r#type: "button", aria_label: "Remove file", onclick: { let set = s5.clone(); move |_| { set(&|d| { d.live.protos.remove(i); }); schema.set(None); } }, ActionIcon { name: "close", size: 10 } }
                        }
                    }
                    for (i, f) in draft.live.proto_folders.iter().cloned().enumerate() {
                        span { key: "folder-{f}", class: "ws-tag", title: "{f}", ActionIcon { name: "folder", size: 11 } {f.rsplit(['/', '\\']).next().unwrap_or(&f).to_string()}
                            button { class: "btn-icon", r#type: "button", aria_label: "Remove import path", onclick: { let set = s6.clone(); move |_| set(&|d| { d.live.proto_folders.remove(i); }) }, ActionIcon { name: "close", size: 10 } }
                        }
                    }
                    button { class: "btn btn-ghost", r#type: "button", title: "Folder where the imports of these files start", onclick: pick_folder, "Add import path" }
                }
            }
            if let Some(e) = problem() { p { class: "ws-error", role: "alert", "{e}" } }
            MultilineCodeField {
                class: "body-editor".to_string(),
                value: draft.body.clone(),
                placeholder: "{\"message\": \"hello\"}".to_string(),
                rows: Some("8"),
                vars: Some(vars.clone()),
                syntax: EditorSyntax::Json,
                on_change: move |t: String| s7(&|d| d.body = t.clone()),
            }
            if let Some(e) = wrong { p { class: "ws-error", "{e}" } }
            div { class: "ws-row wrap",
                if let Some(example) = example {
                    button { class: "btn btn-ghost", r#type: "button", onclick: move |_| s8(&|d| d.body = example.clone()), "Use example message" }
                }
                if client_stream {
                    span { class: "hint ws-push", if open { "The call is open." } else { "Invoke opens the call, then send messages." } }
                    button { class: "btn btn-ghost", r#type: "button", disabled: !open, onclick: move |_| act::send_cmd(st, id, LiveCmd::End), "End streaming" }
                    button { class: "btn btn-send", r#type: "button", disabled: !open, onclick: move |_| act::send(st, &now), "Send message" }
                }
            }
            if streaming { LiveLog { id, view, on_use: None } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_show_in_each_format() {
        let mut f = LiveFrame { id: 1, at: chrono::Utc::now(), way: Way::In, label: String::new(), text: "{\"a\":1}".into(), bytes: 7, binary: false, more: vec![] };
        assert_eq!(rendered(&f, "json"), "{\n  \"a\": 1\n}");
        assert!(rendered(&f, "hex").starts_with("00000000  7b 22 61 22 3a 31 7d"));
        f.text = "AQI=".into();
        f.binary = true;
        assert!(rendered(&f, "hex").contains("01 02"));
        assert_eq!(rendered(&f, "text"), "\u{1}\u{2}");
        assert_eq!(template_schema("db://{table}/{+id}"), json!({ "properties": { "table": { "type": "string" }, "id": { "type": "string" } } }));
    }
}
