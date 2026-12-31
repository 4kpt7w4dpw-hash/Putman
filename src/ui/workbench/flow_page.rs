//! Canvas for flows: blocks, the links between them, runs and deployment.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dioxus::core::spawn_forever;
use dioxus::html::geometry::ClientPoint;
use dioxus::prelude::*;
use serde_json::Value;
use uuid::Uuid;

use super::item_pages::when;
use super::items::{edit, get, root_of, Field, ItemPage};
use super::state::WorkbenchState;
use crate::core::find_request_across;
use crate::core::items::{Block, BlockKind, Flow, ItemBody, Link};
use crate::runtime::flow::{self, ports, BlockRun, Deployment, FlowEnv, Results, Visit};
use crate::runtime::ordered_requests_with_folders;
use crate::ui::icons::ActionIcon;
use crate::ui::{copy_to_clipboard, DismissBackdrop, SelectMenu, SelectOption, ToastLevel};

const WIDTH: f64 = 200.0;
/// Height of the first port below the top of a block, and the distance between ports.
const PORT_TOP: f64 = 18.0;
const PORT_STEP: f64 = 22.0;

static LIVE: Mutex<Option<HashMap<Uuid, Deployment>>> = Mutex::new(None);

fn with_live<T>(f: impl FnOnce(&mut HashMap<Uuid, Deployment>) -> T) -> T {
    f(LIVE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new))
}

/// Ends every deployed flow, before another workspace opens.
pub fn stop_all() {
    with_live(HashMap::clear);
}

fn kinds() -> Vec<BlockKind> {
    vec![
        BlockKind::Request { request_id: None },
        BlockKind::Value { text: "{\n  \"id\": 1\n}".into() },
        BlockKind::Select { path: "body".into() },
        BlockKind::Evaluate { code: "value".into() },
        BlockKind::Condition { code: "value.status === 200".into() },
        BlockKind::ForEach,
        BlockKind::Delay { ms: 1000 },
        BlockKind::Log,
        BlockKind::Output,
        BlockKind::Start,
    ]
}

/// Name, icon and explanation of a block.
fn about(kind: &BlockKind) -> (&'static str, &'static str, &'static str) {
    match kind {
        BlockKind::Start => ("Start", "play", "Where a run begins"),
        BlockKind::Request { .. } => ("Send request", "send", "Fields of the incoming value fill the variables of the request"),
        BlockKind::Value { .. } => ("Value", "braces", "Text or JSON that is always the same"),
        BlockKind::Select { .. } => ("Select", "search", "One part of the incoming value, such as body.items[0].id"),
        BlockKind::Evaluate { .. } => ("Evaluate", "code", "JavaScript over “value”"),
        BlockKind::Condition { .. } => ("Condition", "workflow", "Goes on through true or false"),
        BlockKind::ForEach => ("For each", "list", "Runs the next blocks once per element of a list"),
        BlockKind::Delay { .. } => ("Delay", "history", "Waits, then hands the value on"),
        BlockKind::Log => ("Log", "terminal", "Shows the value that passes"),
        BlockKind::Output => ("Output", "external", "The result, and the answer of a deployed flow"),
    }
}

fn port_at(block: &Block, port: &str) -> (f64, f64) {
    let i = ports(&block.kind).iter().position(|p| *p == port).unwrap_or(0);
    (block.x + WIDTH, block.y + PORT_TOP + PORT_STEP * i as f64)
}

fn curve(from: (f64, f64), to: (f64, f64)) -> String {
    let bend = ((to.0 - from.0).abs() / 2.0).clamp(30.0, 140.0);
    format!("M {} {} C {} {}, {} {}, {} {}", from.0, from.1, from.0 + bend, from.1, to.0 - bend, to.1, to.0, to.1)
}

fn edit_flow(st: WorkbenchState, id: Uuid, change: impl FnOnce(&mut Flow)) {
    edit(st, id, |i| {
        if let ItemBody::Flow(f) = &mut i.body {
            change(f);
        }
    });
}

fn environment(st: WorkbenchState) -> FlowEnv {
    FlowEnv {
        collections: st.collections.peek().clone(),
        vars: st.vars.peek().clone(),
        settings: st.app_settings.peek().clone(),
        cookies: st.cookies.peek().clone(),
        root: root_of(st),
    }
}

#[derive(Clone, PartialEq)]
enum Drag {
    /// Block, where the mouse went down, where it is now.
    Move(Uuid, ClientPoint, ClientPoint),
    /// Out port, where the mouse went down, where it is now.
    Connect(Uuid, String, ClientPoint, ClientPoint),
}

/// State of a run. Lives as long as the app, so a run goes on when the page is left.
#[derive(Clone, Copy, PartialEq)]
struct Session {
    results: Signal<Results>,
    busy: Signal<bool>,
    /// Outcome of the last run.
    ended: Signal<Option<Result<Vec<Value>, String>>>,
    cancel: Signal<Arc<AtomicBoolEq>>,
}

/// Flag that compares by identity, so it fits in component state.
pub struct AtomicBoolEq(Arc<AtomicBool>);

impl PartialEq for AtomicBoolEq {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

fn start(st: WorkbenchState, flow: Flow, mut s: Session, from: Option<(Uuid, Value)>) {
    if *s.busy.peek() {
        return;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    s.cancel.set(Arc::new(AtomicBoolEq(cancel.clone())));
    s.busy.set(true);
    s.ended.set(None);
    if from.is_none() {
        s.results.set(Results::new());
    }
    let env = environment(st);
    let shared = Arc::new(Mutex::new(s.results.peek().clone()));
    let seen = shared.clone();
    spawn_forever(async move {
        while *s.busy.peek() {
            let now = seen.lock().map(|r| r.clone()).unwrap_or_default();
            if now != *s.results.peek() {
                s.results.set(now);
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    });
    spawn_forever(async move {
        let results = shared.clone();
        let done = tokio::task::spawn_blocking(move || {
            let (id, input) = from.unzip();
            flow::run(&flow, env, id, input.unwrap_or(Value::Null), cancel, &results)
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
        s.busy.set(false);
        s.results.set(shared.lock().map(|r| r.clone()).unwrap_or_default());
        s.ended.set(Some(done));
    });
}

fn pretty(v: &Value) -> String {
    let text = match v {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    };
    if text.chars().count() > 20_000 { text.chars().take(20_000).chain("\n…".chars()).collect() } else { text }
}

#[component]
pub fn FlowPage(id: Uuid) -> Element {
    let st = use_context::<WorkbenchState>();
    let session = use_hook(|| Session {
        results: Signal::new_in_scope(Results::new(), ScopeId::ROOT),
        busy: Signal::new_in_scope(false, ScopeId::ROOT),
        ended: Signal::new_in_scope(None, ScopeId::ROOT),
        cancel: Signal::new_in_scope(Arc::new(AtomicBoolEq(Arc::default())), ScopeId::ROOT),
    });
    let mut drag = use_signal(|| None::<Drag>);
    let mut selected = use_signal(|| None::<Uuid>);
    let mut adding = use_signal(|| false);
    let mut deploying = use_signal(|| false);
    let Some(ItemBody::Flow(flow)) = get(st, id).map(|i| i.body) else { return rsx! {} };
    let results = session.results.read();
    let busy = (session.busy)();
    let live = st.flows_live.read().get(&id).copied();

    // The block being dragged is drawn where the mouse is; it is stored when the button goes up.
    let mut blocks = flow.blocks.clone();
    if let Some(Drag::Move(b, from, now)) = drag() {
        if let Some(b) = blocks.iter_mut().find(|x| x.id == b) {
            b.x = (b.x + now.x - from.x).max(0.0);
            b.y = (b.y + now.y - from.y).max(0.0);
        }
    }
    let find = |id: Uuid| blocks.iter().find(|b| b.id == id);
    let size = blocks.iter().fold((900.0f64, 560.0f64), |s, b| (s.0.max(b.x + WIDTH + 200.0), s.1.max(b.y + 260.0)));
    let loose = match drag() {
        Some(Drag::Connect(b, port, from, now)) => find(b).map(|b| {
            let at = port_at(b, &port);
            curve(at, (at.0 + now.x - from.x, at.1 + now.y - from.y))
        }),
        _ => None,
    };
    let chosen = selected().and_then(find).cloned();
    let run = flow.clone();
    let has_start = flow.blocks.iter().any(|b| b.kind == BlockKind::Start);

    rsx! {
        ItemPage { id,
            actions: rsx! {
                div { class: "sidebar-sort-wrap",
                    button { class: "btn btn-secondary", aria_expanded: if adding() { "true" } else { "false" }, onclick: move |_| adding.toggle(), ActionIcon { name: "add", size: 13 } "Add block" }
                    if adding() {
                        DismissBackdrop { z_index: 890, on_dismiss: move |_| adding.set(false) }
                        div { class: "sidebar-sort-popover flow-add",
                            for k in kinds() {
                                {
                                    let (name, icon, text) = about(&k);
                                    let count = flow.blocks.len();
                                    rsx! {
                                        button { key: "{name}", class: "menu-item", title: "{text}",
                                            onclick: move |_| {
                                                adding.set(false);
                                                let anchor = selected.peek().and_then(|s| flow_block(st, id, s));
                                                let (x, y) = anchor.as_ref().map_or((80.0 + 30.0 * (count % 8) as f64, 80.0 + 60.0 * (count % 6) as f64), |b| (b.x + WIDTH + 70.0, b.y));
                                                let new = Block { id: Uuid::new_v4(), x, y, kind: k.clone() };
                                                let nid = new.id;
                                                // Placed next to the selected block, it is meant to follow it.
                                                let link = anchor.filter(|_| k != BlockKind::Start).and_then(|b| {
                                                    Some(Link { from: b.id, port: ports(&b.kind).first()?.to_string(), to: nid })
                                                });
                                                edit_flow(st, id, |f| {
                                                    f.blocks.push(new);
                                                    if let Some(l) = link.filter(|l| !f.links.iter().any(|x| x.from == l.from && x.port == l.port)) {
                                                        f.links.push(l);
                                                    }
                                                });
                                                selected.set(Some(nid));
                                            },
                                            ActionIcon { name: icon, size: 13 }
                                            "{name}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                button { class: "btn btn-secondary", aria_pressed: if deploying() { "true" } else { "false" }, onclick: move |_| deploying.toggle(),
                    if live.is_some() { span { class: "ws-dot ok" } "Deployed" } else { "Deploy" }
                }
                if busy {
                    button { class: "btn btn-secondary", onclick: move |_| session.cancel.peek().0.store(true, Ordering::SeqCst), "Stop" }
                } else {
                    button { class: "btn btn-primary", disabled: !has_start, onclick: move |_| start(st, run.clone(), session, None),
                        if session.ended.read().is_some() { "Run again" } else { "Run" }
                    }
                }
            },
            div { class: "ws-bar",
                match session.ended.read().as_ref() {
                    _ if busy => rsx! { span { "Running…" } },
                    None => rsx! { span { class: "hint", "Drag from the dot on the right of a block to another block to connect them. Select a block to edit it." } },
                    Some(Err(e)) => rsx! { span { class: "ws-tag err", role: "alert", "Failed" } span { class: "ws-clip", title: "{e}", "{e}" } },
                    Some(Ok(out)) => rsx! { span { class: "ws-tag ok", "Finished" } span { class: "hint", "{out.len()} value(s) reached an Output block" } },
                }
            }
            div { class: "ws-split",
                div {
                    class: if drag().is_some() { "flow-canvas dragging" } else { "flow-canvas" },
                    onmousemove: move |e| {
                        if drag.peek().is_some() {
                            let at = e.client_coordinates();
                            // The button was let go outside the canvas.
                            if e.held_buttons().is_empty() {
                                drag.set(None);
                                return;
                            }
                            drag.with_mut(|d| if let Some(Drag::Move(_, _, now) | Drag::Connect(_, _, _, now)) = d { *now = at });
                        }
                    },
                    onmouseup: move |_| {
                        if let Some(Drag::Move(b, from, now)) = drag.take() {
                            if from != now {
                                edit_flow(st, id, |f| if let Some(b) = f.blocks.iter_mut().find(|x| x.id == b) {
                                    b.x = (b.x + now.x - from.x).max(0.0);
                                    b.y = (b.y + now.y - from.y).max(0.0);
                                });
                            }
                        }
                    },
                    onclick: move |_| selected.set(None),
                    div { class: "flow-surface", style: "width: {size.0}px; height: {size.1}px;",
                        svg { class: "flow-links", width: "{size.0}", height: "{size.1}",
                            for l in flow.links.iter().cloned() {
                                if let (Some(a), Some(b)) = (find(l.from), find(l.to)) {
                                    {
                                        let d = curve(port_at(a, &l.port), (b.x, b.y + PORT_TOP));
                                        let used = results.get(&l.from).is_some_and(|r| r.port == l.port);
                                        let gone = l.clone();
                                        rsx! {
                                            g { key: "{l.from}-{l.port}-{l.to}", class: "flow-link",
                                                path { class: if used { "used" } else { "" }, d: "{d}" }
                                                // A wide invisible line is easier to hit.
                                                path { class: "flow-link-hit", d: "{d}",
                                                    onclick: move |e| {
                                                        e.stop_propagation();
                                                        edit_flow(st, id, |f| f.links.retain(|x| *x != gone));
                                                    },
                                                    title { "Click to remove this link" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some(d) = loose { path { class: "loose", d: "{d}" } }
                        }
                        for b in blocks.iter().cloned() {
                            BlockCard {
                                key: "{b.id}",
                                result: results.get(&b.id).cloned(),
                                selected: selected() == Some(b.id),
                                on_grab: move |at: ClientPoint| {
                                    selected.set(Some(b.id));
                                    drag.set(Some(Drag::Move(b.id, at, at)));
                                },
                                on_port: move |(port, at): (String, ClientPoint)| drag.set(Some(Drag::Connect(b.id, port, at, at))),
                                on_drop: move |_| {
                                    let Some(Drag::Connect(from, port, ..)) = drag.peek().clone() else { return };
                                    drag.set(None);
                                    let link = Link { from, port, to: b.id };
                                    if from != b.id {
                                        edit_flow(st, id, |f| if !f.links.contains(&link) { f.links.push(link) });
                                    }
                                },
                                block: b,
                            }
                        }
                    }
                }
                if deploying() {
                    DeployPanel { id, flow: flow.clone(), on_close: move |_| deploying.set(false) }
                } else if let Some(b) = chosen {
                    BlockPanel {
                        key: "{b.id}",
                        id,
                        block: b.clone(),
                        result: results.get(&b.id).cloned(),
                        busy,
                        on_rerun: {
                            let flow = flow.clone();
                            move |input: Value| start(st, flow.clone(), session, Some((b.id, input)))
                        },
                        on_delete: move |_| {
                            selected.set(None);
                            edit_flow(st, id, |f| {
                                f.blocks.retain(|x| x.id != b.id);
                                f.links.retain(|l| l.from != b.id && l.to != b.id);
                            });
                        },
                    }
                }
            }
        }
    }
}

fn flow_block(st: WorkbenchState, id: Uuid, block: Uuid) -> Option<Block> {
    match st.items.peek().iter().find(|i| i.id == id).map(|i| &i.body) {
        Some(ItemBody::Flow(f)) => f.blocks.iter().find(|b| b.id == block).cloned(),
        _ => None,
    }
}

#[component]
fn BlockCard(
    block: Block,
    result: Option<BlockRun>,
    selected: bool,
    on_grab: EventHandler<ClientPoint>,
    on_port: EventHandler<(String, ClientPoint)>,
    on_drop: EventHandler<()>,
) -> Element {
    let st = use_context::<WorkbenchState>();
    let (name, icon, _) = about(&block.kind);
    let detail = match &block.kind {
        BlockKind::Request { request_id } => {
            let cols = st.collections.read();
            request_id.and_then(|r| find_request_across(&cols, r).map(|(_, r)| format!("{} {}", r.method, r.name))).unwrap_or("Pick a request".into())
        }
        BlockKind::Value { text } => text.split_whitespace().collect::<Vec<_>>().join(" "),
        BlockKind::Select { path } => path.clone(),
        BlockKind::Evaluate { code } | BlockKind::Condition { code } => code.clone(),
        BlockKind::Delay { ms } => format!("{ms} ms"),
        _ => String::new(),
    };
    let state = match &result {
        Some(r) if r.running => " running",
        Some(r) if r.error.is_some() => " failed",
        Some(_) => " done",
        None => "",
    };
    let class = format!("flow-block{state}{}", if selected { " selected" } else { "" });
    let has_input = block.kind != BlockKind::Start;
    rsx! {
        div {
            class: "{class}",
            style: "left: {block.x}px; top: {block.y}px; width: {WIDTH}px;",
            role: "button",
            tabindex: "0",
            aria_label: "{name} block",
            onclick: move |e| e.stop_propagation(),
            onmousedown: move |e| {
                e.stop_propagation();
                on_grab.call(e.client_coordinates());
            },
            onmouseup: move |_| if has_input { on_drop.call(()) },
            if has_input { span { class: "flow-port in", style: "top: {PORT_TOP}px;" } }
            div { class: "flow-block-head",
                ActionIcon { name: icon, size: 13 }
                strong { "{name}" }
                if let Some(r) = &result {
                    span { class: "ws-push hint", if r.times > 1 { "{r.times}×  " } "{r.ms} ms" }
                }
            }
            if !detail.is_empty() { div { class: "ws-clip ws-mono hint", title: "{detail}", "{detail}" } }
            if let Some(e) = result.as_ref().and_then(|r| r.error.as_ref()) { div { class: "ws-clip ws-error", title: "{e}", "{e}" } }
            for (i, p) in ports(&block.kind).iter().enumerate() {
                span {
                    key: "{p}",
                    class: "flow-port out {p}",
                    style: "top: {PORT_TOP + PORT_STEP * i as f64}px;",
                    title: "Drag to another block",
                    onmousedown: move |e| {
                        e.stop_propagation();
                        on_port.call((p.to_string(), e.client_coordinates()));
                    },
                    if *p != "out" { em { "{p}" } }
                }
            }
        }
    }
}

#[component]
fn BlockPanel(
    id: Uuid,
    block: Block,
    result: Option<BlockRun>,
    busy: bool,
    on_rerun: EventHandler<Value>,
    on_delete: EventHandler<()>,
) -> Element {
    let st = use_context::<WorkbenchState>();
    let (name, _, text) = about(&block.kind);
    let bid = block.id;
    let set = move |kind: BlockKind| edit_flow(st, id, |f| if let Some(b) = f.blocks.iter_mut().find(|b| b.id == bid) { b.kind = kind });
    rsx! {
        div { class: "ws-pane flow-panel",
            div { class: "ws-row",
                strong { "{name}" }
                button { class: "btn-icon ws-push", title: "Delete block", aria_label: "Delete block", onclick: move |_| on_delete.call(()), ActionIcon { name: "delete", size: 13 } }
            }
            p { class: "hint", "{text}" }
            match block.kind.clone() {
                BlockKind::Request { request_id } => {
                    let cols = st.collections.read();
                    let mut options = vec![SelectOption::new("", "Pick a request")];
                    for c in cols.iter() {
                        options.extend(ordered_requests_with_folders(c).into_iter().map(|(_, r)| SelectOption::new(r.id.to_string(), format!("{} {}", r.method, r.name)).in_group(c.name.clone())));
                    }
                    rsx! {
                        Field { label: "Request",
                            SelectMenu {
                                aria_label: "Request".to_string(),
                                value: request_id.map(|r| r.to_string()).unwrap_or_default(),
                                on_change: move |v: String| set(BlockKind::Request { request_id: Uuid::parse_str(&v).ok() }),
                                options,
                            }
                        }
                        if let Some(r) = request_id {
                            button { class: "link-btn", onclick: move |_| super::items::open_request(st, r), "Open request" }
                        }
                    }
                }
                BlockKind::Value { text } => rsx! { Field { label: "Value", textarea { class: "ws-area mono", rows: "8", spellcheck: "false", value: "{text}", oninput: move |e| set(BlockKind::Value { text: e.value() }) } } },
                BlockKind::Select { path } => rsx! { Field { label: "Path", input { class: "ws-mono", r#type: "text", value: "{path}", oninput: move |e| set(BlockKind::Select { path: e.value() }) } } },
                BlockKind::Evaluate { code } => rsx! { Field { label: "Expression", textarea { class: "ws-area mono", spellcheck: "false", value: "{code}", oninput: move |e| set(BlockKind::Evaluate { code: e.value() }) } } },
                BlockKind::Condition { code } => rsx! { Field { label: "Condition", textarea { class: "ws-area mono", spellcheck: "false", value: "{code}", oninput: move |e| set(BlockKind::Condition { code: e.value() }) } } },
                BlockKind::Delay { ms } => rsx! { Field { label: "Milliseconds", input { r#type: "number", min: "0", max: "600000", value: "{ms}", oninput: move |e| if let Ok(ms) = e.value().parse::<u64>() { set(BlockKind::Delay { ms: ms.min(600_000) }) } } } },
                _ => rsx! {},
            }
            if let Some(r) = result {
                {
                    let input = r.input.clone();
                    rsx! {
                        if let Some(e) = &r.error { h3 { "Error" } pre { class: "ws-output err", "{e}" } }
                        else { h3 { "Output" } pre { class: "ws-output", {pretty(&r.output)} } }
                        h3 { "Input" }
                        pre { class: "ws-output", {pretty(&r.input)} }
                        button { class: "btn btn-secondary", disabled: busy, onclick: move |_| on_rerun.call(input.clone()), "Run again from here" }
                    }
                }
            }
        }
    }
}

#[component]
fn DeployPanel(id: Uuid, flow: Flow, on_close: EventHandler<()>) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut port = use_signal(|| "4020".to_string());
    let mut visits = use_signal(Vec::<Visit>::new);
    let live = st.flows_live.read().get(&id).copied();
    use_future(move || async move {
        loop {
            let now = with_live(|l| l.get(&id).and_then(|d| d.visits.lock().ok().map(|v| v.clone()))).unwrap_or_default();
            if now != *visits.peek() {
                visits.set(now);
            }
            tokio::time::sleep(Duration::from_millis(800)).await;
        }
    });
    let path = flow.path.trim().trim_matches('/').to_string();
    let url = live.map(|p| format!("http://127.0.0.1:{p}/{path}"));
    let go = move |mut st: WorkbenchState| {
        // The old one must free its port first.
        with_live(|l| l.remove(&id));
        let (flow, wanted) = (flow.clone(), port.peek().trim().parse().unwrap_or(0));
        spawn_forever(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            match flow::deploy(flow, environment(st), wanted) {
                Ok(d) => {
                    st.flows_live.write().insert(id, d.port);
                    with_live(|l| l.insert(id, d));
                }
                Err(e) => {
                    st.flows_live.write().remove(&id);
                    st.notify(format!("The flow could not be deployed on port {wanted}: {e}"), ToastLevel::Error);
                }
            }
        });
    };
    rsx! {
        div { class: "ws-pane flow-panel",
            div { class: "ws-row",
                strong { "Deployment" }
                button { class: "btn-icon ws-push", title: "Close", aria_label: "Close", onclick: move |_| on_close.call(()), ActionIcon { name: "close", size: 13 } }
            }
            p { class: "hint", "The flow answers HTTP requests on this computer while PutMan is open. The Start block receives method, query, headers and body. The answer is the value of the Output block." }
            Field { label: "Path", input { r#type: "text", placeholder: "/", value: "{flow_path(st, id)}", oninput: move |e| edit_flow(st, id, |f| f.path = e.value()) } }
            Field { label: "Port", input { r#type: "number", min: "0", max: "65535", value: "{port}", oninput: move |e| port.set(e.value()) } }
            if let Some(url) = url {
                div { class: "ws-row",
                    span { class: "ws-dot ok" }
                    code { class: "ws-clip", "{url}" }
                    button { class: "btn-icon", title: "Copy URL", aria_label: "Copy URL", onclick: move |_| copy_to_clipboard(&url), ActionIcon { name: "copy", size: 13 } }
                }
            }
            div { class: "ws-row flow-deploy-actions",
                button { class: "btn btn-primary", onclick: move |_| go(st), if live.is_some() { "Deploy this version" } else { "Deploy" } }
                if live.is_some() {
                    button {
                        class: "btn btn-secondary",
                        onclick: move |_| {
                            let mut st = st;
                            with_live(|l| l.remove(&id));
                            st.flows_live.write().remove(&id);
                        },
                        "Take offline"
                    }
                }
            }
            if live.is_some() {
                h3 { "Requests" }
                if visits.read().is_empty() { p { class: "hint", "None yet." } }
                for (i, v) in visits.read().iter().enumerate().rev() {
                    div { key: "{i}", class: "ws-list-row", title: "{v.note}",
                        span { class: if v.status == 200 { "ws-dot ok" } else { "ws-dot err" } }
                        span { class: "ws-clip", "{v.request}" }
                        span { "{v.status}" }
                        span { class: "ws-push", "{v.ms} ms · {when(v.at)}" }
                    }
                }
            }
        }
    }
}

fn flow_path(st: WorkbenchState, id: Uuid) -> String {
    match st.items.read().iter().find(|i| i.id == id).map(|i| &i.body) {
        Some(ItemBody::Flow(f)) => f.path.clone(),
        _ => String::new(),
    }
}
