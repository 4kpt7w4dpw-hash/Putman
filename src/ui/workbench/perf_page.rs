//! Performance tests: load profile, data, limits, live charts and past runs.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use uuid::Uuid;

use super::data_page::DatasetPicker;
use super::item_pages::when;
use super::items::{root_of, Field, PageSwitch};
use super::state::WorkbenchState;
use crate::core::perf_runner::{
    load_runs, perf_requests, run_plan, save_run, write_runs, LoadProfile, PerfCheck, PerfPlan, PerfProgress, PerfReport, PerfRun,
};
use crate::core::{find_environment, Collection};
use crate::runtime::ordered_requests_with_folders;
use crate::ui::chart::{LineChart, Series};
use crate::ui::icons::ActionIcon;
use crate::ui::{copy_to_clipboard, SelectMenu, SelectOption, ToastLevel};

fn begin(mut st: WorkbenchState, col: Collection, plan: PerfPlan, mut open: Signal<Option<Uuid>>, mut runs: Signal<Vec<PerfRun>>) {
    if *st.perf_running.peek() {
        return;
    }
    super::items::flush(st);
    let cancel = Arc::new(AtomicBool::new(false));
    st.perf_cancel.set(Some(cancel.clone()));
    st.perf_running.set(true);
    st.perf_report.set(None);
    open.set(None);
    let mut vars = st.vars.peek().clone();
    vars.collection = col.variables_map();
    vars.environment = find_environment(&st.environments.peek(), *st.active_env_id.peek()).map(|e| e.to_map()).unwrap_or_default();
    let (settings, root) = (st.app_settings.peek().clone(), root_of(st));
    let requests = perf_requests(&col, &plan);
    let names: Vec<String> = requests.iter().map(|r| r.name.clone()).collect();
    let target = if plan.request_id.is_some() { names.first().cloned().unwrap_or_default() } else { col.name.clone() };
    let progress = Arc::new(PerfProgress::default());
    let mine = cancel.clone();
    // A switch to another workspace, or a newer run, takes over the signals.
    let current = move || st.perf_cancel.peek().as_ref().is_some_and(|c| Arc::ptr_eq(c, &mine));

    let (seen, seen_plan, watch, started) = (progress.clone(), plan.clone(), current.clone(), Instant::now());
    spawn_forever(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(1000)).await;
            if !watch() || !*st.perf_running.peek() {
                break;
            }
            let now = seen.report(&seen_plan, &names, started.elapsed());
            st.perf_report.set(Some(now));
        }
    });
    spawn_forever(async move {
        let (job, collection_id) = (plan.clone(), col.id);
        let save_to = root.clone();
        let done = tokio::task::spawn_blocking(move || run_plan(&col, &vars, &job, &settings, &root, &cancel, &progress))
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
        if !current() {
            return;
        }
        st.perf_running.set(false);
        st.perf_cancel.set(None);
        match done {
            Ok(report) => {
                st.perf_report.set(Some(report.clone()));
                let run = PerfRun { id: Uuid::new_v4(), at: chrono::Utc::now(), collection_id, target, plan, report };
                let id = run.id;
                match save_run(&save_to, run) {
                    Ok(all) => {
                        runs.set(all);
                        open.set(Some(id));
                    }
                    Err(e) => st.notify(format!("The run could not be saved: {e}"), ToastLevel::Error),
                }
            }
            Err(e) => st.notify(format!("Performance test: {e}"), ToastLevel::Error),
        }
    });
}

#[component]
pub fn PerfPage(st: WorkbenchState) -> Element {
    let mut plan = st.perf_plan;
    let mut runs = use_signal(|| load_runs(&root_of(st)));
    let mut open = use_signal(|| None::<Uuid>);
    let mut against = use_signal(|| None::<Uuid>);
    let mut part = use_signal(|| "setup".to_string());
    let cols = st.collections.read();
    let mut picked = use_signal(|| st.active_collection_id.peek().or_else(|| st.collections.peek().first().map(|c| c.id)));
    let col = cols.iter().find(|c| Some(c.id) == picked()).or(cols.first()).cloned();
    let running = (st.perf_running)();
    let live = st.perf_report.read().clone();
    let all = runs.read();
    let shown = open().and_then(|id| all.iter().find(|r| r.id == id)).cloned();
    let other = against().and_then(|id| all.iter().find(|r| r.id == id)).cloned();
    let p = plan();
    let start = {
        let (col, p) = (col.clone(), p.clone());
        move |_| if let Some(col) = col.clone() {
            against.set(None);
            part.set("results".into());
            begin(st, col, p.clone(), open, runs);
        }
    };
    rsx! {
        div { class: "item-page ws-page",
            div { class: "item-page-head",
                ActionIcon { name: "bolt", size: 15 }
                span { class: "item-page-name", "Performance" }
                PageSwitch {
                    value: part(),
                    options: [("setup", "Setup"), ("results", "Results"), ("history", "Past runs")].map(|(a, b)| (a.to_string(), b.to_string())).to_vec(),
                    on_change: move |v| part.set(v),
                }
                if running {
                    button { class: "btn btn-secondary", onclick: move |_| if let Some(c) = st.perf_cancel.peek().as_ref() { c.store(true, Ordering::SeqCst) }, "Stop" }
                } else {
                    button { class: "btn btn-primary", disabled: col.is_none(), onclick: start, "Run" }
                }
            }
            match part().as_str() {
                "history" => rsx! {
                    div { class: "ws-body",
                        if all.is_empty() { div { class: "side-empty", p { "Finished runs are kept here, so you can compare them." } } }
                        for r in all.iter() {
                            {
                                let id = r.id;
                                let failed = r.plan.checks.iter().filter(|c| !c.passes(&r.report)).count();
                                rsx! {
                                    div { key: "{id}", class: "ws-list-row",
                                        button { class: "capture-open", onclick: move |_| { open.set(Some(id)); against.set(None); part.set("results".into()) },
                                            if !r.plan.checks.is_empty() { span { class: if failed == 0 { "ws-tag ok" } else { "ws-tag err" }, if failed == 0 { "Passed" } else { "Failed" } } }
                                            strong { class: "ws-clip", "{r.target}" }
                                            span { class: "hint", "{r.plan.vus} users · {r.plan.profile.label()} · {r.report.duration_secs} s · {r.report.avg_latency_ms():.0} ms · {r.report.error_rate():.1}% errors" }
                                            span { class: "hint ws-push", {when(r.at)} }
                                        }
                                        button { class: "btn-icon", title: "Delete run", aria_label: "Delete run",
                                            onclick: move |_| {
                                                runs.with_mut(|a| a.retain(|x| x.id != id));
                                                if let Err(e) = write_runs(&root_of(st), &runs.peek()) { st.notify(e, ToastLevel::Error) }
                                            },
                                            ActionIcon { name: "delete", size: 13 }
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
                "results" => rsx! {
                    div { class: "ws-body",
                        if running {
                            if let Some(r) = live { Results { report: r, checks: p.checks.clone() } } else { p { class: "hint", "Starting…" } }
                        } else if let Some(r) = shown {
                            div { class: "ws-row wrap",
                                strong { "{r.target}" }
                                span { class: "hint", "{r.plan.vus} users · {r.plan.profile.label()} · {when(r.at)}" }
                                SelectMenu {
                                    class: "ws-push".to_string(),
                                    aria_label: "Compare with".to_string(),
                                    value: against().map(|i| i.to_string()).unwrap_or_default(),
                                    on_change: move |v: String| against.set(Uuid::parse_str(&v).ok()),
                                    options: std::iter::once(SelectOption::new("", "Compare with…"))
                                        .chain(all.iter().filter(|x| x.id != r.id && x.collection_id == r.collection_id).map(|x| SelectOption::new(x.id.to_string(), format!("{} · {}", x.target, when(x.at)))))
                                        .collect::<Vec<_>>(),
                                }
                                button { class: "btn btn-ghost", onclick: { let r = r.clone(); move |_| copy_to_clipboard(&serde_json::to_string_pretty(&r).unwrap_or_default()) }, "Copy as JSON" }
                            }
                            Results { report: r.report.clone(), checks: r.plan.checks.clone(), other: other.map(|o| o.report) }
                        } else {
                            div { class: "side-empty", p { "Run a test to see its results, or open one from Past runs." } }
                        }
                    }
                },
                _ => rsx! {
                    div { class: "ws-body perf-setup",
                        if let Some(c) = &col {
                            Field { label: "Collection",
                                SelectMenu {
                                    aria_label: "Collection".to_string(),
                                    disabled: running,
                                    value: c.id.to_string(),
                                    on_change: move |v: String| { picked.set(Uuid::parse_str(&v).ok()); plan.write().request_id = None },
                                    options: cols.iter().map(|c| SelectOption::new(c.id.to_string(), c.name.clone())).collect::<Vec<_>>(),
                                }
                            }
                            Field { label: "Requests",
                                SelectMenu {
                                    aria_label: "Requests".to_string(),
                                    disabled: running,
                                    value: p.request_id.map(|i| i.to_string()).unwrap_or_default(),
                                    on_change: move |v: String| plan.write().request_id = Uuid::parse_str(&v).ok(),
                                    options: std::iter::once(SelectOption::new("", "All, in order"))
                                        .chain(ordered_requests_with_folders(c).into_iter().map(|(_, r)| SelectOption::new(r.id.to_string(), format!("{} {}", r.method, r.name))))
                                        .collect::<Vec<_>>(),
                                }
                            }
                        } else {
                            p { class: "hint", "Create a collection first." }
                        }
                        h3 { "Load" }
                        div { class: "segmented",
                            for l in LoadProfile::ALL {
                                button { key: "{l.key()}", class: if p.profile == l { "segment active" } else { "segment" }, disabled: running, onclick: move |_| plan.write().profile = l, "{l.label()}" }
                            }
                        }
                        p { class: "hint", "{p.profile.hint()}" }
                        LineChart {
                            title: "Virtual users",
                            series: vec![Series::new("Users", "c1", (0..=40).map(|i| f64::from(p.profile.users(p.vus, f64::from(i) / 40.0))).collect())],
                            labels: (0..=40u64).map(|i| format!("{} s", p.secs * i / 40)).collect::<Vec<_>>(),
                        }
                        div { class: "ws-row wrap",
                            Field { label: "Virtual users", input { r#type: "number", min: "1", max: "100", disabled: running, value: "{p.vus}", oninput: move |e| if let Ok(n) = e.value().parse::<u32>() { plan.write().vus = n.clamp(1, 100) } } }
                            Field { label: "Duration in seconds", input { r#type: "number", min: "1", max: "3600", disabled: running, value: "{p.secs}", oninput: move |e| if let Ok(n) = e.value().parse::<u64>() { plan.write().secs = n.clamp(1, 3600) } } }
                        }
                        h3 { "Data" }
                        p { class: "hint", "Every virtual user takes its own row, and the next one each time it starts over." }
                        DatasetPicker { value: p.data.clone(), on_pick: move |(v, _)| plan.write().data = v }
                        div { class: "ws-row",
                            button { class: "btn btn-secondary", disabled: running,
                                onclick: move |_| async move {
                                    if let Some(f) = rfd::AsyncFileDialog::new().add_filter("Data", &["csv", "json"]).pick_file().await {
                                        plan.write().data = f.path().display().to_string();
                                    }
                                },
                                "Choose a CSV or JSON file"
                            }
                            if !p.data.is_empty() && !p.data.starts_with(crate::core::items::DATASET_PREFIX) {
                                span { class: "ws-clip", title: "{p.data}", "{p.data}" }
                                button { class: "btn-icon", title: "Remove file", aria_label: "Remove file", onclick: move |_| plan.write().data.clear(), ActionIcon { name: "close", size: 12 } }
                            }
                        }
                        h3 { "Pass when" }
                        for (i, c) in p.checks.iter().cloned().enumerate() {
                            div { key: "{i}", class: "ws-row",
                                SelectMenu {
                                    aria_label: "Measure".to_string(),
                                    value: c.metric.clone(),
                                    on_change: move |v: String| plan.write().checks[i].metric = v,
                                    options: PerfCheck::METRICS.iter().map(|(a, b)| SelectOption::new(*a, *b)).collect::<Vec<_>>(),
                                }
                                input { r#type: "number", min: "0", step: "any", aria_label: "Limit", value: "{c.limit}", oninput: move |e| if let Ok(n) = e.value().parse() { plan.write().checks[i].limit = n } }
                                button { class: "btn-icon", title: "Remove limit", aria_label: "Remove limit", onclick: move |_| { plan.write().checks.remove(i); }, ActionIcon { name: "close", size: 12 } }
                            }
                        }
                        button { class: "link-btn", onclick: move |_| plan.write().checks.push(PerfCheck { metric: "p95".into(), limit: 500.0 }), "Add limit" }
                        h3 { "Run on" }
                        label { class: "ws-check", input { r#type: "radio", name: "perf-where", checked: true } "This computer" }
                        label { class: "ws-check disabled", input { r#type: "radio", name: "perf-where", disabled: true } "Cloud" }
                        p { class: "hint", "Cloud load generators belong to Postman's paid plans and are not part of PutMan Server. Processor and memory use of this computer is recorded with every run." }
                    }
                },
            }
        }
    }
}

#[component]
fn Results(report: PerfReport, checks: Vec<PerfCheck>, #[props(default)] other: Option<PerfReport>) -> Element {
    let r = &report;
    let labels: Vec<String> = r.points.iter().map(|p| format!("{} s", p.second)).collect();
    let pick = |r: &PerfReport, f: fn(&crate::core::perf_runner::PerfPoint) -> f64| r.points.iter().map(f).collect::<Vec<f64>>();
    let mut time = vec![Series::new("Average", "c1", pick(r, |p| p.avg_ms)), Series::new("95th percentile", "c2", pick(r, |p| p.p95_ms as f64))];
    let mut rate = vec![
        Series::new("Requests", "c3", pick(r, |p| p.requests as f64)),
        Series::new("Errors", "c4", pick(r, |p| p.errors as f64)),
        Series::new("Users", "c1", pick(r, |p| f64::from(p.vus))),
    ];
    if let Some(o) = &other {
        time.push(Series::new("Average before", "c1 dash", pick(o, |p| p.avg_ms)));
        time.push(Series::new("95th before", "c2 dash", pick(o, |p| p.p95_ms as f64)));
        rate.push(Series::new("Requests before", "c3 dash", pick(o, |p| p.requests as f64)));
    }
    let machine = r.points.iter().any(|p| p.cpu.is_some());
    // Name, value, and whether less is better.
    let figures: Vec<(&str, fn(&PerfReport) -> f64, &str, bool)> = vec![
        ("Requests", |r| r.total_requests as f64, "", false),
        ("Requests per second", PerfReport::rps, "", false),
        ("Average", PerfReport::avg_latency_ms, " ms", true),
        ("Median", |r| r.p50_latency_ms as f64, " ms", true),
        ("95th percentile", |r| r.p95_latency_ms as f64, " ms", true),
        ("99th percentile", |r| r.p99_latency_ms as f64, " ms", true),
        ("Slowest", |r| r.latency_max_ms as f64, " ms", true),
        ("Error rate", PerfReport::error_rate, "%", true),
    ];
    rsx! {
        for c in checks {
            {
                let ok = c.passes(r);
                let name = PerfCheck::METRICS.iter().find(|m| m.0 == c.metric).map_or("", |m| m.1);
                rsx! { div { key: "{c.metric}-{c.limit}", class: "ws-row", span { class: if ok { "ws-tag ok" } else { "ws-tag err" }, if ok { "Pass" } else { "Fail" } } "{name} {c.limit}" span { class: "hint", "measured {c.value(r):.1}" } } }
            }
        }
        div { class: "stat-grid",
            for (name, get, unit, less) in figures {
                div { key: "{name}", class: "stat",
                    span { class: "stat-label", "{name}" }
                    strong { "{get(r):.1}{unit}" }
                    if let Some(o) = &other {
                        {
                            let (now, before) = (get(r), get(o));
                            let change = if before == 0.0 { 0.0 } else { (now - before) / before * 100.0 };
                            let class = if change.abs() < 2.0 || name == "Requests" { "hint" } else if (change < 0.0) == less { "stat-good" } else { "stat-bad" };
                            rsx! { span { class, "{change:+.0}% from {before:.1}{unit}" } }
                        }
                    }
                }
            }
        }
        LineChart { title: "Response time", unit: " ms", series: time, labels: labels.clone() }
        LineChart { title: "Requests per second", series: rate, labels: labels.clone() }
        if machine {
            LineChart {
                title: "This computer",
                series: vec![
                    Series::new("Processor %", "c1", pick(r, |p| f64::from(p.cpu.unwrap_or(0.0)))),
                    Series::new("Memory MB", "c2", pick(r, |p| f64::from(p.memory_mb.unwrap_or(0.0)))),
                ],
                labels,
            }
        }
        h3 { "Requests" }
        table { class: "ws-table",
            thead { tr { th { "Request" } th { "Sent" } th { "Average" } th { "95th" } th { "Slowest" } th { "Errors" } th { "Most common problem" } } }
            tbody {
                for (i, q) in r.requests.iter().enumerate() {
                    tr { key: "{i}", td { "{q.name}" } td { "{q.requests}" } td { "{q.avg_ms:.0} ms" } td { "{q.p95_ms} ms" } td { "{q.max_ms} ms" } td { "{q.errors}" } td { "{q.problem}" } }
                }
            }
        }
        p { class: "hint", "2xx {r.status_2xx} · 3xx {r.status_3xx} · 4xx {r.status_4xx} · 5xx {r.status_5xx}" }
    }
}
