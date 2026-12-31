//! Mock servers (answers, scenarios, log) and simulations: a collection run against a scenario.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use uuid::Uuid;

use super::item_pages::when;
use super::items::{edit, get, list, root_of, Field, ItemPage, PageSwitch, PairTable};
use super::state::WorkbenchState;
use crate::core::items::{ItemBody, Mock, MockAnswer, Scenario, Simulation, SimulationRun};
use crate::core::mock_server::{routes_of_mock, start_mock, start_mock_with_options, MockCall, MockFaultConfig, MockHandle};
use crate::core::HttpMethod;
use crate::runtime::{run_collection_with_config, RunnerConfig};
use crate::ui::icons::ActionIcon;
use crate::ui::{copy_to_clipboard, ModalShell, SelectMenu, SelectOption, ToastLevel};

/// Running mocks by item id.
static RUNNING: Mutex<Option<HashMap<Uuid, MockHandle>>> = Mutex::new(None);

fn with_running<T>(f: impl FnOnce(&mut HashMap<Uuid, MockHandle>) -> T) -> T {
    f(RUNNING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new))
}

fn mock_of(body: &ItemBody) -> Option<&Mock> {
    if let ItemBody::Mock(m) = body { Some(m) } else { None }
}

fn edit_mock(st: WorkbenchState, id: Uuid, change: impl FnOnce(&mut Mock)) {
    edit(st, id, |i| {
        if let ItemBody::Mock(m) = &mut i.body {
            change(m);
        }
    });
    // A running mock answers with the new version right away.
    if let Some(ItemBody::Mock(m)) = st.items.peek().iter().find(|i| i.id == id).map(|i| &i.body) {
        let routes = routes_of_mock(m, m.active, &st.collections.peek());
        with_running(|r| r.get(&id).map(|h| h.set_routes(routes)));
    }
}

fn start(mut st: WorkbenchState, id: Uuid, mock: &Mock) {
    let routes = routes_of_mock(mock, mock.active, &st.collections.peek());
    let faults = MockFaultConfig { delay_ms: mock.delay_ms, ..Default::default() };
    match start_mock_with_options(routes, mock.port, faults) {
        Ok(handle) => {
            st.mocks_running.write().insert(id, handle.port);
            with_running(|r| r.insert(id, handle));
        }
        Err(e) => st.notify(format!("The mock could not start on port {}: {e}", mock.port), ToastLevel::Error),
    }
}

fn stop(mut st: WorkbenchState, id: Uuid) {
    st.mocks_running.write().remove(&id);
    if let Some(handle) = with_running(|r| r.remove(&id)) {
        // Joining the listener can take a moment.
        std::thread::spawn(move || handle.stop());
    }
}

/// Stops every mock, before another workspace opens.
pub fn stop_all(st: WorkbenchState) {
    let ids: Vec<Uuid> = st.mocks_running.peek().keys().copied().collect();
    ids.into_iter().for_each(|id| stop(st, id));
}

fn collection_options(st: WorkbenchState, none: &str) -> Vec<SelectOption> {
    std::iter::once(SelectOption::new("", none))
        .chain(st.collections.read().iter().map(|c| SelectOption::new(c.id.to_string(), c.name.clone())))
        .collect()
}

fn id_text(id: Option<Uuid>) -> String {
    id.map(|i| i.to_string()).unwrap_or_default()
}

#[component]
pub fn MockPage(id: Uuid) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut part = use_signal(|| "answers".to_string());
    // `None` edits the default answers.
    let mut scenario = use_signal(|| None::<Uuid>);
    let mut from_history = use_signal(|| false);
    let mut copied = use_signal(|| false);
    let Some(ItemBody::Mock(mock)) = get(st, id).map(|i| i.body) else { return rsx! {} };
    let port = st.mocks_running.read().get(&id).copied();
    let url = format!("http://127.0.0.1:{}", port.unwrap_or(mock.port));
    let shown = mock.scenarios.iter().find(|s| Some(s.id) == scenario()).cloned();
    let answers = shown.as_ref().map_or_else(|| mock.routes.clone(), |s| s.answers.clone());
    let active_name = mock.scenarios.iter().find(|s| Some(s.id) == mock.active).map_or("Default".to_string(), |s| s.name.clone());
    let examples = st
        .collections
        .read()
        .iter()
        .find(|c| Some(c.id) == mock.collection_id)
        .map_or(0, |c| crate::core::mock_server::routes_from_collections(std::slice::from_ref(c)).len());
    let current = scenario();
    let toggle = mock.clone();
    let edit_answers = move |change: Box<dyn FnOnce(&mut Vec<MockAnswer>)>| {
        edit_mock(st, id, move |m| match current {
            None => change(&mut m.routes),
            Some(s) => {
                if let Some(s) = m.scenarios.iter_mut().find(|x| x.id == s) {
                    change(&mut s.answers);
                }
            }
        });
    };

    rsx! {
        ItemPage { id,
            actions: rsx! {
                span { class: if port.is_some() { "ws-tag ok" } else { "ws-tag" },
                    if port.is_some() { "Running" } else { "Stopped" }
                }
                button {
                    class: if port.is_some() { "btn btn-secondary" } else { "btn btn-primary" },
                    onclick: move |_| if port.is_some() { stop(st, id) } else { start(st, id, &toggle) },
                    if port.is_some() { "Stop" } else { "Start" }
                }
            },
            div { class: "ws-bar",
                code { class: "ws-mono", "{url}" }
                button {
                    class: "btn-icon",
                    title: "Copy URL",
                    aria_label: "Copy URL",
                    onclick: {
                        let url = url.clone();
                        move |_| {
                            copy_to_clipboard(&url);
                            copied.set(true);
                        }
                    },
                    onmouseleave: move |_| copied.set(false),
                    {let icon = if copied() { "check" } else { "copy" }; rsx! { ActionIcon { name: icon, size: 13 } }}
                }
                PageSwitch {
                    value: part(),
                    options: [("answers", "Answers"), ("setup", "Setup"), ("log", "Log")].map(|(a, b)| (a.to_string(), b.to_string())).to_vec(),
                    on_change: move |v| part.set(v),
                }
                span { class: "hint ws-push", "Scenario in use:" }
                SelectMenu {
                    aria_label: "Scenario in use".to_string(),
                    value: id_text(mock.active),
                    on_change: move |v: String| edit_mock(st, id, |m| m.active = Uuid::parse_str(&v).ok()),
                    options: std::iter::once(SelectOption::new("", "Default"))
                        .chain(mock.scenarios.iter().map(|s| SelectOption::new(s.id.to_string(), s.name.clone())))
                        .collect::<Vec<_>>(),
                }
            }
            if part() == "setup" {
                div { class: "ws-body narrow",
                    Field { label: "Collection", hint: "Saved examples of this collection are answered too. {examples} found.",
                        SelectMenu {
                            aria_label: "Collection".to_string(),
                            value: id_text(mock.collection_id),
                            on_change: move |v: String| edit_mock(st, id, |m| m.collection_id = Uuid::parse_str(&v).ok()),
                            options: collection_options(st, "No collection"),
                        }
                    }
                    Field { label: "Port", hint: "Used the next time the mock starts. 0 picks a free one.",
                        input {
                            r#type: "number",
                            min: "0",
                            max: "65535",
                            value: "{mock.port}",
                            oninput: move |e| {
                                if let Ok(p) = e.value().parse() {
                                    edit_mock(st, id, |m| m.port = p);
                                }
                            },
                        }
                    }
                    Field { label: "Delay of every answer, in ms", hint: "Used the next time the mock starts.",
                        input {
                            r#type: "number",
                            min: "0",
                            value: "{mock.delay_ms}",
                            oninput: move |e| {
                                if let Ok(ms) = e.value().parse() {
                                    edit_mock(st, id, |m| m.delay_ms = ms);
                                }
                            },
                        }
                    }
                    p { class: "hint", "The mock runs on this computer, so only programs here can reach it. The answers sync with the workspace." }
                }
            } else if part() == "log" {
                MockLog { id }
            } else {
                div { class: "ws-split",
                    div { class: "ws-side",
                        button { class: if current.is_none() { "ws-list-row on" } else { "ws-list-row" }, onclick: move |_| scenario.set(None),
                            span { class: "ws-clip", "Default" }
                            span { class: "ws-push", "{mock.routes.len()}" }
                        }
                        for s in mock.scenarios.iter() {
                            {
                                let sid = s.id;
                                rsx! {
                                    button { key: "{sid}", class: if current == Some(sid) { "ws-list-row on" } else { "ws-list-row" }, onclick: move |_| scenario.set(Some(sid)),
                                        span { class: "ws-clip", "{s.name}" }
                                        if mock.active == Some(sid) { span { class: "ws-tag ok", "In use" } }
                                        span { class: "ws-push", "{s.answers.len()}" }
                                    }
                                }
                            }
                        }
                        button {
                            class: "btn btn-ghost",
                            onclick: {
                                let n = mock.scenarios.len() + 1;
                                move |_| {
                                    let new = Scenario { name: format!("Scenario {n}"), ..Default::default() };
                                    scenario.set(Some(new.id));
                                    edit_mock(st, id, |m| m.scenarios.push(new));
                                }
                            },
                            ActionIcon { name: "add", size: 13 }
                            "Add scenario"
                        }
                    }
                    div { class: "ws-body",
                        if let Some(s) = shown {
                            div { class: "ws-row wrap",
                                input {
                                    r#type: "text",
                                    aria_label: "Scenario name",
                                    value: "{s.name}",
                                    oninput: move |e| edit_mock(st, id, |m| {
                                        if let Some(x) = m.scenarios.iter_mut().find(|x| x.id == s.id) { x.name = e.value(); }
                                    }),
                                }
                                input {
                                    class: "ws-grow",
                                    r#type: "text",
                                    aria_label: "Description",
                                    placeholder: "What this scenario stands for",
                                    value: "{s.description}",
                                    oninput: move |e| edit_mock(st, id, |m| {
                                        if let Some(x) = m.scenarios.iter_mut().find(|x| x.id == s.id) { x.description = e.value(); }
                                    }),
                                }
                                button {
                                    class: "btn btn-ghost",
                                    onclick: move |_| {
                                        scenario.set(None);
                                        edit_mock(st, id, |m| {
                                            m.scenarios.retain(|x| x.id != s.id);
                                            if m.active == Some(s.id) { m.active = None; }
                                        });
                                    },
                                    "Delete scenario"
                                }
                            }
                            p { class: "hint", "These answers come before the default ones while the scenario is in use." }
                        } else {
                            p { class: "hint", "Answers given in every scenario, unless the scenario has its own. {active_name} is in use." }
                        }
                        for (i, a) in answers.iter().cloned().enumerate() {
                            AnswerCard {
                                key: "{a.id}",
                                answer: a,
                                on_change: move |new: MockAnswer| edit_answers(Box::new(move |all| if let Some(x) = all.get_mut(i) { *x = new })),
                                on_remove: move |_| edit_answers(Box::new(move |all| { if i < all.len() { all.remove(i); } })),
                            }
                        }
                        div { class: "ws-row",
                            button {
                                class: "btn btn-secondary",
                                onclick: move |_| edit_answers(Box::new(|all| all.push(MockAnswer::default()))),
                                ActionIcon { name: "add", size: 13 }
                                "Add answer"
                            }
                            button { class: "btn btn-ghost", onclick: move |_| from_history.set(true), "From History…" }
                        }
                    }
                }
            }
            if from_history() {
                HistoryPicker {
                    on_close: move |_| from_history.set(false),
                    on_pick: move |picked: Vec<MockAnswer>| {
                        from_history.set(false);
                        edit_answers(Box::new(move |all| all.extend(picked)));
                    },
                }
            }
        }
    }
}

#[component]
fn AnswerCard(answer: MockAnswer, on_change: EventHandler<MockAnswer>, on_remove: EventHandler<()>) -> Element {
    let mut open = use_signal(|| false);
    let chevron = if open() { "chevron-down" } else { "chevron-right" };
    // Every field changes a copy of the answer.
    let set = {
        let answer = answer.clone();
        move |change: &dyn Fn(&mut MockAnswer)| {
            let mut new = answer.clone();
            change(&mut new);
            on_change.call(new);
        }
    };
    let (set1, set2, set3, set4, set5, set6, set7, set8) =
        (set.clone(), set.clone(), set.clone(), set.clone(), set.clone(), set.clone(), set.clone(), set);
    let conditions = answer.when.iter().filter(|(k, _)| !k.trim().is_empty()).count();
    rsx! {
        div { class: "ws-card mock-answer",
            div { class: "ws-row",
                button { class: "btn-icon", title: "Show details", aria_label: "Show details", aria_expanded: if open() { "true" } else { "false" }, onclick: move |_| open.toggle(),
                    ActionIcon { name: chevron, size: 13 }
                }
                SelectMenu {
                    aria_label: "Method".to_string(),
                    value: answer.method.clone(),
                    on_change: move |v: String| set1(&|a| a.method = v.clone()),
                    options: HttpMethod::all().iter().map(|m| SelectOption::new(m.as_str(), m.as_str())).collect::<Vec<_>>(),
                }
                input {
                    class: "ws-grow ws-mono",
                    r#type: "text",
                    aria_label: "Path",
                    placeholder: "/users/:id",
                    value: "{answer.path}",
                    oninput: move |e| set2(&|a| a.path = e.value()),
                }
                input {
                    class: "mock-status",
                    r#type: "number",
                    min: "100",
                    max: "599",
                    aria_label: "Status",
                    value: "{answer.status}",
                    oninput: move |e| if let Ok(n) = e.value().parse() { set3(&|a| a.status = n) },
                }
                if conditions > 0 { span { class: "ws-tag", "{conditions} condition(s)" } }
                button { class: "btn-icon", title: "Remove answer", aria_label: "Remove answer", onclick: move |_| on_remove.call(()),
                    ActionIcon { name: "delete", size: 13 }
                }
            }
            if open() {
                Field { label: "Body",
                    textarea { class: "ws-area mono", spellcheck: "false", value: "{answer.body}", oninput: move |e| set4(&|a| a.body = e.value()) }
                }
                Field { label: "Headers",
                    PairTable { pairs: answer.headers.clone(), on_change: move |p: Vec<(String, String)>| set5(&|a| a.headers = p.clone()) }
                }
                Field { label: "Only when", hint: "header:Name, query:name or body. The header and the body must contain the value, a query parameter must equal it.",
                    PairTable {
                        key_label: "Condition",
                        pairs: answer.when.clone(),
                        on_change: move |p: Vec<(String, String)>| set6(&|a| a.when = p.clone()),
                    }
                }
                div { class: "ws-row",
                    Field { label: "Delay, in ms",
                        input { r#type: "number", min: "0", value: "{answer.delay_ms}", oninput: move |e| if let Ok(n) = e.value().parse() { set7(&|a| a.delay_ms = n) } }
                    }
                    Field { label: "Fails with 503, in %",
                        input { r#type: "number", min: "0", max: "100", value: "{answer.fail_percent}", oninput: move |e| if let Ok(n) = e.value().parse::<u8>() { set8(&|a| a.fail_percent = n.min(100)) } }
                    }
                }
            }
        }
    }
}

/// Turns past responses into answers.
#[component]
fn HistoryPicker(on_close: EventHandler<()>, on_pick: EventHandler<Vec<MockAnswer>>) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut picked = use_signal(Vec::<Uuid>::new);
    let entries: Vec<_> = st.history.read().iter().filter(|h| h.response_example.is_some()).take(100).cloned().collect();
    let chosen = entries.clone();
    rsx! {
        ModalShell { title: "Answers from History", on_close,
            div { class: "ws-body",
                if entries.is_empty() {
                    p { class: "hint", "History has no saved responses. Turn on “Save responses” in the History menu, then send some requests." }
                }
                for h in entries {
                    label { key: "{h.id}", class: "ws-list-row",
                        input {
                            r#type: "checkbox",
                            checked: picked.read().contains(&h.id),
                            onchange: move |e| picked.with_mut(|p| if e.checked() { p.push(h.id) } else { p.retain(|x| *x != h.id) }),
                        }
                        span { class: "ws-method", "{h.method}" }
                        span { class: "ws-clip", "{h.url}" }
                        span { class: "ws-push", {h.status.map(|s| s.to_string()).unwrap_or_default()} }
                    }
                }
            }
            div { class: "modal-actions",
                button { class: "btn btn-secondary", onclick: move |_| on_close.call(()), "Cancel" }
                button {
                    class: "btn btn-primary",
                    disabled: picked.read().is_empty(),
                    onclick: move |_| {
                        let ids = picked.read();
                        let answers = chosen.iter().filter(|h| ids.contains(&h.id)).filter_map(|h| {
                            let ex = h.response_example.as_ref()?;
                            Some(MockAnswer {
                                method: h.method.as_str().into(),
                                path: crate::core::mock_server::path_only(&h.url),
                                status: ex.status,
                                headers: ex.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("content-type")).cloned().collect(),
                                body: ex.body.clone(),
                                ..Default::default()
                            })
                        });
                        on_pick.call(answers.collect());
                    },
                    "Add {picked.read().len()} answer(s)"
                }
            }
        }
    }
}

#[component]
fn MockLog(id: Uuid) -> Element {
    let mut calls = use_signal(Vec::<MockCall>::new);
    let mut open = use_signal(|| None::<usize>);
    use_future(move || async move {
        loop {
            let fresh = with_running(|r| r.get(&id).map(MockHandle::log));
            if let Some(fresh) = fresh.filter(|f| *f != *calls.peek()) {
                calls.set(fresh);
            }
            tokio::time::sleep(Duration::from_millis(700)).await;
        }
    });
    let all = calls.read();
    rsx! {
        div { class: "ws-body",
            div { class: "ws-row",
                span { class: "hint", "{all.len()} request(s) since the mock started" }
                button {
                    class: "btn btn-ghost ws-push",
                    disabled: all.is_empty(),
                    onclick: move |_| {
                        with_running(|r| r.get(&id).map(MockHandle::clear_log));
                        calls.set(Vec::new());
                    },
                    "Clear"
                }
            }
            if all.is_empty() {
                div { class: "side-empty", p { "Start the mock and send it a request. Every call shows up here." } }
            }
            for (i, c) in all.iter().enumerate().rev() {
                button { key: "{i}", class: "ws-list-row", onclick: move |_| open.set(if open() == Some(i) { None } else { Some(i) }),
                    span { class: if c.status < 400 { "ws-dot ok" } else { "ws-dot err" } }
                    span { class: "ws-method", "{c.method}" }
                    span { class: "ws-clip ws-mono", "{c.path}" }
                    span { "{c.status}" }
                    span { class: "ws-push", if c.answer.is_empty() { "No answer matched" } else { "{c.answer}" } }
                    span { class: "ws-push", "{c.ms} ms · {when(c.at)}" }
                }
                if open() == Some(i) {
                    pre { class: "ws-output", if c.request_body.is_empty() { "No request body" } else { "{c.request_body}" } }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ Simulation

fn edit_simulation(st: WorkbenchState, id: Uuid, change: impl FnOnce(&mut Simulation)) {
    edit(st, id, |i| {
        if let ItemBody::Simulation(s) = &mut i.body {
            change(s);
        }
    });
}

fn simulate(st: WorkbenchState, id: Uuid, sim: Simulation, mock: Mock, mut busy: Signal<bool>) {
    let collections = st.collections.peek().clone();
    let Some(collection) = collections.iter().find(|c| Some(c.id) == sim.collection_id).cloned() else { return };
    let scenario = mock.scenarios.iter().find(|s| Some(s.id) == sim.scenario).map_or("Default".to_string(), |s| s.name.clone());
    let routes = routes_of_mock(&mock, sim.scenario, &collections);
    let mut vars = st.vars.peek().clone();
    let settings = st.app_settings.peek().clone();
    let root = root_of(st);
    let label = scenario.clone();
    busy.set(true);
    spawn_forever(async move {
        let done = tokio::task::spawn_blocking(move || {
            // Its own server, so a running mock keeps its scenario and its log.
            let handle = start_mock(routes, 0)?;
            let base = format!("http://127.0.0.1:{}", handle.port);
            vars.collection = collection.variables_map();
            // The value must win over the environment, which overrides collection variables.
            vars.collection.insert(sim.url_variable.clone(), base.clone());
            vars.environment.insert(sim.url_variable.clone(), base);
            vars.local.remove(&sim.url_variable);
            let config = RunnerConfig { iterations: 1, workspace_root: Some(root), ..Default::default() };
            let started = std::time::Instant::now();
            let report = run_collection_with_config(&collection, &mut vars, &mut Default::default(), Some(&settings), None, &config);
            let mut log: Vec<String> = Vec::new();
            for r in &report.results {
                let status = r.status.map_or("no answer".to_string(), |s| s.to_string());
                log.push(format!("{} {} → {status}", if r.passed { "✓" } else { "✗" }, r.name));
                log.extend(r.error.iter().map(|e| format!("    {e}")));
                log.extend(r.test_results.iter().map(|t| format!("    {} {}", if t.passed { "✓" } else { "✗" }, t.name)));
            }
            log.push(String::new());
            log.push("Mock server:".into());
            for c in handle.log() {
                let answer = if c.answer.is_empty() { "no answer matched" } else { &c.answer };
                log.push(format!("{} {} → {} ({answer}, {} ms)", c.method, c.path, c.status, c.ms));
            }
            handle.stop();
            Ok::<_, String>(SimulationRun {
                id: Uuid::new_v4(),
                at: chrono::Utc::now(),
                scenario: label,
                passed: report.passed_count(),
                failed: report.failed_count(),
                duration_ms: started.elapsed().as_millis() as u64,
                log,
            })
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
        busy.set(false);
        match done {
            Ok(run) => edit_simulation(st, id, |s| {
                s.runs.insert(0, run);
                s.runs.truncate(30);
            }),
            Err(e) => st.notify(format!("The simulation could not run: {e}"), ToastLevel::Error),
        }
    });
}

#[component]
pub fn SimulationPage(id: Uuid) -> Element {
    let st = use_context::<WorkbenchState>();
    let busy = use_hook(|| Signal::new_in_scope(false, ScopeId::ROOT));
    let mut picked = use_signal(|| None::<Uuid>);
    let Some(ItemBody::Simulation(sim)) = get(st, id).map(|i| i.body) else { return rsx! {} };
    let mocks = list(st, mock_of);
    let mock = mocks.iter().find(|(m, _, _)| Some(*m) == sim.mock_id).map(|(_, _, m)| m.clone());
    let variables: Vec<String> = st
        .collections
        .read()
        .iter()
        .find(|c| Some(c.id) == sim.collection_id)
        .map(|c| {
            let used = crate::runtime::ordered_requests(c).into_iter().flat_map(|r| crate::core::variables_in_request(&r, None));
            c.variables_map().into_keys().chain(used).collect::<std::collections::BTreeSet<_>>().into_iter().collect()
        })
        .unwrap_or_default();
    let ready = mock.is_some() && sim.collection_id.is_some() && !sim.url_variable.trim().is_empty();
    let current = sim.runs.iter().find(|r| Some(r.id) == picked()).or(sim.runs.first()).cloned();
    let run = (sim.clone(), mock.clone());
    rsx! {
        ItemPage { id,
            actions: rsx! {
                button {
                    class: "btn btn-primary",
                    disabled: !ready || busy(),
                    onclick: move |_| if let Some(mock) = run.1.clone() { simulate(st, id, run.0.clone(), mock, busy) },
                    if busy() { "Running…" } else { "Run simulation" }
                }
            },
            div { class: "ws-split",
                div { class: "ws-pane",
                    Field { label: "Mock server",
                        SelectMenu {
                            aria_label: "Mock server".to_string(),
                            value: id_text(sim.mock_id),
                            on_change: move |v: String| edit_simulation(st, id, |s| { s.mock_id = Uuid::parse_str(&v).ok(); s.scenario = None; }),
                            options: std::iter::once(SelectOption::new("", "Pick a mock server"))
                                .chain(mocks.iter().map(|(i, n, _)| SelectOption::new(i.to_string(), n.clone())))
                                .collect::<Vec<_>>(),
                        }
                    }
                    Field { label: "Scenario",
                        SelectMenu {
                            aria_label: "Scenario".to_string(),
                            value: id_text(sim.scenario),
                            on_change: move |v: String| edit_simulation(st, id, |s| s.scenario = Uuid::parse_str(&v).ok()),
                            options: std::iter::once(SelectOption::new("", "Default"))
                                .chain(mock.iter().flat_map(|m| m.scenarios.iter()).map(|s| SelectOption::new(s.id.to_string(), s.name.clone())))
                                .collect::<Vec<_>>(),
                        }
                    }
                    Field { label: "Collection to run",
                        SelectMenu {
                            aria_label: "Collection to run".to_string(),
                            value: id_text(sim.collection_id),
                            on_change: move |v: String| edit_simulation(st, id, |s| s.collection_id = Uuid::parse_str(&v).ok()),
                            options: collection_options(st, "Pick a collection"),
                        }
                    }
                    Field { label: "Variable with the server address", hint: "For this run it points to the mock, for example baseUrl. Requests that do not use it go to the real server.",
                        input {
                            r#type: "text",
                            list: "simulation-vars-{id}",
                            value: "{sim.url_variable}",
                            oninput: move |e| edit_simulation(st, id, |s| s.url_variable = e.value().trim().trim_matches(['{', '}']).to_string()),
                        }
                    }
                    datalist { id: "simulation-vars-{id}", for v in variables { option { key: "{v}", value: "{v}" } } }
                }
                div { class: "ws-pane",
                    h3 { "Runs" }
                    if sim.runs.is_empty() { p { class: "hint", "Not run yet. Runs stay on this computer." } }
                    div { class: "ws-list",
                        for r in sim.runs.iter() {
                            {
                                let rid = r.id;
                                rsx! {
                                    button { key: "{rid}", class: if current.as_ref().is_some_and(|c| c.id == rid) { "ws-list-row on" } else { "ws-list-row" }, onclick: move |_| picked.set(Some(rid)),
                                        span { class: if r.failed == 0 { "ws-dot ok" } else { "ws-dot err" } }
                                        span { class: "ws-clip", "{r.scenario}" }
                                        span { "{r.passed} passed, {r.failed} failed" }
                                        span { class: "ws-push", "{r.duration_ms} ms · {when(r.at)}" }
                                    }
                                }
                            }
                        }
                    }
                    if let Some(r) = current {
                        h3 { "Log" }
                        pre { class: "ws-output", {r.log.join("\n")} }
                    }
                }
            }
        }
    }
}
