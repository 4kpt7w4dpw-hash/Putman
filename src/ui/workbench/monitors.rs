//! Monitors: collection runs that repeat, watch the result, and tell someone when it changes.

use chrono::{DateTime, Local, Utc};
use dioxus::prelude::*;
use uuid::Uuid;

use super::integrations::{fire, IntegrationPicker};
use super::item_pages::when;
use super::items::{self, Field, Tool, ToolPage};
use super::runs::{self, duration, edit_schedule, upcoming, FrequencyFields, ScheduleActions};
use super::state::WorkbenchState;
use super::team_pages::ShareAsk;
use crate::core::integrations::Message;
use crate::core::schedule::{Monitor, Schedule};
use crate::core::{Frequency, RunSettings};
use crate::runtime::{run_history, RunRecord};
use crate::ui::chart::{LineChart, Series};
use crate::ui::icons::ActionIcon;
use crate::ui::{SelectMenu, SelectOption, ToastLevel};

/// Runs of a monitor, newest first.
fn runs_of(st: WorkbenchState, id: Uuid) -> Vec<RunRecord> {
    st.runs.read().iter().filter(|r| r.schedule_id() == Some(id)).cloned().collect()
}

/// Share of runs that passed, in percent.
fn uptime(runs: &[RunRecord], m: &Monitor) -> Option<f64> {
    (!runs.is_empty()).then(|| 100.0 * runs.iter().filter(|r| is_good(r, m)).count() as f64 / runs.len() as f64)
}

fn is_good(r: &RunRecord, m: &Monitor) -> bool {
    r.is_ok() && !m.is_slow(r.avg_ms)
}

fn percent(v: Option<f64>) -> String {
    v.map_or("—".into(), |v| if v >= 99.95 || v == 0.0 { format!("{v:.0}%") } else { format!("{v:.1}%") })
}

/// Sends the alerts a finished run calls for.
pub fn after_run(st: WorkbenchState, s: &Schedule, record: &RunRecord) {
    let Some(m) = &s.monitor else {
        if !record.is_ok() {
            st.notify(format!("“{}” failed: {} of {} requests", s.name, record.failed_requests, record.requests), ToastLevel::Error);
        }
        return;
    };
    // This run is the first of the list.
    let runs = runs_of(st, s.id);
    let bad = |r: &&RunRecord| !is_good(r, m);
    let failing = runs.iter().take_while(bad).count();
    let after = m.alert_after.max(1) as usize;
    let earlier = runs.iter().skip(1).take_while(bad).count();
    let (event, title) = if failing == after {
        ("monitor_failed", format!("{} is failing", s.name))
    } else if failing == 0 && earlier >= after {
        ("monitor_recovered", format!("{} works again", s.name))
    } else {
        return;
    };
    let text = if record.failed_requests > 0 {
        format!("{} of {} requests of {} failed, {} of {} tests.", record.failed_requests, record.requests, record.collection_name, record.tests_failed(), record.tests)
    } else if !is_good(record, m) {
        format!("{} answered in {} ms on average. The limit is {} ms.", record.collection_name, record.avg_ms, m.slow_ms.unwrap_or(0))
    } else {
        format!("{}: {} requests in {}.", record.collection_name, record.requests, duration(record.duration_ms))
    };
    st.notify(format!("{title}. {text}"), if event == "monitor_failed" { ToastLevel::Error } else { ToastLevel::Success });
    fire(st, Message { event, title, text, about: s.id.to_string() }, &m.alert_to);
}

// ------------------------------------------------------------------ List and form

#[component]
pub fn MonitorsPage() -> Element {
    let st = use_context::<WorkbenchState>();
    let mut adding = use_signal(|| false);
    let list: Vec<Schedule> = st.schedules.read().iter().filter(|s| s.monitor.is_some()).cloned().collect();
    let failing = list.iter().filter(|s| runs_of(st, s.id).first().is_some_and(|r| s.monitor.as_ref().is_some_and(|m| !is_good(r, m)))).count();
    let paused = list.iter().filter(|s| !s.enabled).count();
    let now = Local::now();
    rsx! {
        ToolPage { tool: Tool::Monitors,
            actions: rsx! { button { class: "btn btn-send", onclick: move |_| adding.toggle(), if adding() { "Close" } else { "New monitor" } } },
            p { class: "hint", "Monitors run on this computer while PutMan is open. A check that falls due while PutMan is closed is skipped." }
            if adding() { MonitorForm { on_done: move |()| adding.set(false) } }
            if list.is_empty() && !adding() {
                div { class: "ws-empty", p { "A monitor runs a collection on a schedule and tells you when it stops working." } button { class: "btn btn-send", onclick: move |_| adding.set(true), "New monitor" } }
            } else if !list.is_empty() {
                dl { class: "ws-stats",
                    div { dt { "Monitors" } dd { "{list.len()}" } }
                    div { dt { "Failing" } dd { "{failing}" } }
                    div { dt { "Paused" } dd { "{paused}" } }
                }
                table { class: "ws-table",
                    thead { tr { th { "Monitor" } th { "State" } th { "Last checks" } th { "Passed" } th { "Average" } th { "Next" } th {} } }
                    tbody {
                        for s in list {
                            {
                                let id = s.id;
                                let m = s.monitor.clone().unwrap_or_default();
                                let runs = runs_of(st, id);
                                let busy = (st.schedules_running)().contains(&id);
                                let avg = runs.iter().map(|r| r.avg_ms).sum::<u64>() / runs.len().max(1) as u64;
                                let (class, state) = state_of(&s, &runs, &m, busy);
                                rsx! {
                                    tr { key: "{id}", class: "ws-table-link", onclick: move |_| items::open(st, id),
                                        td { button { class: "link-btn", onclick: move |_| items::open(st, id), "{s.name}" } div { class: "hint", "{s.frequency.describe()}" } }
                                        td { span { class, "{state}" } }
                                        td { span { class: "monitor-ticks", aria_hidden: "true",
                                            for r in runs.iter().take(24).rev() { i { key: "{r.id}", class: if is_good(r, &m) { "ok" } else { "fail" } } }
                                        } }
                                        td { "{percent(uptime(&runs, &m))}" }
                                        td { if runs.is_empty() { "—" } else { "{avg} ms" } }
                                        td { "{upcoming(s.next_run(now))}" }
                                        td { onclick: move |e| e.stop_propagation(), div { class: "ws-row", ScheduleActions { st, id, enabled: s.enabled, busy } } }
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

fn state_of(s: &Schedule, runs: &[RunRecord], m: &Monitor, busy: bool) -> (&'static str, &'static str) {
    match runs.first() {
        _ if busy => ("run-verdict", "Running now"),
        _ if !s.enabled => ("run-verdict stopped", "Paused"),
        None => ("run-verdict", "Not run yet"),
        Some(r) if is_good(r, m) => ("run-verdict ok", "Healthy"),
        Some(r) if r.is_ok() => ("run-verdict fail", "Slow"),
        Some(_) => ("run-verdict fail", "Failing"),
    }
}

#[component]
fn MonitorForm(on_done: EventHandler<()>) -> Element {
    let st = use_context::<WorkbenchState>();
    let first = use_hook(|| super::var_edit::target_collection(st).or_else(|| st.collections.peek().first().map(|c| c.id)));
    let mut name = use_signal(String::new);
    let mut collection = use_signal(|| first);
    let mut environment = use_signal(|| *st.active_env_id.peek());
    let mut frequency = use_signal(|| Frequency::Minutes { every: 15 });
    let mut monitor = use_signal(Monitor::default);
    let mut delay = use_signal(|| 0u64);
    let mut timeout = use_signal(|| 30_000u64);
    let cols: Vec<SelectOption> = st.collections.read().iter().map(|c| SelectOption::new(c.id.to_string(), c.name.clone())).collect();
    if cols.is_empty() {
        return rsx! { p { class: "ws-empty", "Make a collection first. A monitor runs one." } };
    }
    let create = move |_| {
        let Some(id) = collection() else { return };
        let settings = RunSettings { environment_id: environment(), delay_ms: delay(), timeout_ms: Some(timeout().max(1)), ..RunSettings::new(id) };
        let fallback = st.collections.peek().iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default();
        let name = if name().trim().is_empty() { fallback } else { name() };
        runs::new_monitor(st, name, settings, frequency(), monitor());
        on_done.call(());
    };
    rsx! {
        div { class: "ws-card monitor-form",
            Field { label: "Name", input { r#type: "text", placeholder: "Same as the collection", value: "{name}", oninput: move |e| name.set(e.value()) } }
            div { class: "ws-row wrap",
                Field { label: "Collection", SelectMenu { value: collection().map(|c| c.to_string()).unwrap_or_default(), options: cols, aria_label: "Collection".to_string(), on_change: move |v: String| collection.set(Uuid::parse_str(&v).ok()) } }
                Field { label: "Environment", EnvironmentMenu { value: environment(), on_change: move |v| environment.set(v) } }
                Field { label: "Region", SelectMenu { value: "here".to_string(), options: vec![SelectOption::new("here", "This computer")], aria_label: "Region".to_string(), on_change: move |_: String| {} } }
            }
            div { class: "ws-field", span { class: "ws-field-label", "Check" } FrequencyFields { frequency: frequency(), on_change: move |f| frequency.set(f) } }
            div { class: "ws-row wrap",
                Field { label: "Wait between requests (ms)", input { r#type: "number", min: "0", value: "{delay}", oninput: move |e| if let Ok(n) = e.value().parse() { delay.set(n) } } }
                Field { label: "Give up on a request after (ms)", input { r#type: "number", min: "1", value: "{timeout}", oninput: move |e| if let Ok(n) = e.value().parse() { timeout.set(n) } } }
            }
            MonitorFields { value: monitor(), on_change: move |m| monitor.set(m) }
            div { class: "ws-row", button { class: "btn btn-send", disabled: collection().is_none(), onclick: create, "Create monitor" } button { class: "btn btn-ghost", onclick: move |_| on_done.call(()), "Cancel" } }
        }
    }
}

#[component]
fn EnvironmentMenu(value: Option<Uuid>, on_change: EventHandler<Option<Uuid>>) -> Element {
    let st = use_context::<WorkbenchState>();
    let options: Vec<SelectOption> = std::iter::once(SelectOption::new("", "No environment"))
        .chain(st.environments.read().iter().map(|e| SelectOption::new(e.id.to_string(), e.name.clone())))
        .collect();
    rsx! { SelectMenu { value: value.map(|e| e.to_string()).unwrap_or_default(), options, aria_label: "Environment".to_string(), on_change: move |v: String| on_change.call(Uuid::parse_str(&v).ok()) } }
}

/// Settings a monitor has on top of a schedule.
#[component]
pub fn MonitorFields(value: Monitor, on_change: EventHandler<Monitor>) -> Element {
    let set = {
        let value = value.clone();
        move |f: &dyn Fn(&mut Monitor)| {
            let mut m = value.clone();
            f(&mut m);
            on_change.call(m);
        }
    };
    let (a, b, c, d) = (set.clone(), set.clone(), set.clone(), set);
    let slow = value.slow_ms.map(|n| n.to_string()).unwrap_or_default();
    rsx! {
        div { class: "ws-row wrap",
            Field { label: "Try again before it counts as failed",
                SelectMenu { value: value.retries.to_string(), aria_label: "Retries".to_string(), options: vec![SelectOption::new("0", "No retry"), SelectOption::new("1", "Once"), SelectOption::new("2", "Twice")], on_change: move |v: String| a(&|m| m.retries = v.parse().unwrap_or(0)) } }
            Field { label: "Alert after",
                SelectMenu { value: value.alert_after.max(1).to_string(), aria_label: "Alert after".to_string(), options: vec![SelectOption::new("1", "1 failed check"), SelectOption::new("2", "2 failed checks in a row"), SelectOption::new("3", "3 failed checks in a row"), SelectOption::new("5", "5 failed checks in a row")], on_change: move |v: String| b(&|m| m.alert_after = v.parse().unwrap_or(1)) } }
            Field { label: "Also fail when slower than (ms)", input { r#type: "number", min: "1", placeholder: "No limit", value: "{slow}", oninput: move |e| { let v = e.value(); c(&|m| m.slow_ms = v.parse().ok().filter(|n| *n > 0)) } } }
        }
        div { class: "ws-field", span { class: "ws-field-label", "Send alerts to" } IntegrationPicker { picked: value.alert_to.clone(), on_change: move |v: Vec<Uuid>| d(&|m| m.alert_to = v.clone()) } }
    }
}

// ------------------------------------------------------------------ Overview of one monitor

/// Requests that failed in one run.
#[derive(Clone, PartialEq)]
struct Failure {
    run: Uuid,
    at: DateTime<Utc>,
    request: String,
    reason: String,
}

/// Numbers, charts and the list of failures above the report of a run.
#[component]
pub fn MonitorSummary(id: Uuid, on_pick: EventHandler<Uuid>) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut span = use_signal(|| "all".to_string());
    let Some(s) = st.schedules.read().iter().find(|s| s.id == id).cloned() else { return rsx! {} };
    let m = s.monitor.clone().unwrap_or_default();
    let since = match span().as_str() {
        "day" => Some(chrono::Duration::days(1)),
        "week" => Some(chrono::Duration::days(7)),
        _ => None,
    }
    .map(|d| Utc::now() - d);
    let runs: Vec<RunRecord> = runs_of(st, id).into_iter().filter(|r| since.is_none_or(|t| r.started_at >= t)).collect();
    let bad: Vec<(Uuid, DateTime<Utc>)> = runs.iter().filter(|r| !r.is_ok()).take(12).map(|r| (r.id, r.started_at)).collect();
    let failures = use_resource(use_reactive!(|(bad,)| async move {
        let root = items::root_of(st);
        tokio::task::spawn_blocking(move || bad.into_iter().flat_map(|(run, at)| failures_of(&root, run, at)).collect::<Vec<Failure>>()).await.unwrap_or_default()
    }));
    let old_first: Vec<&RunRecord> = runs.iter().rev().collect();
    let labels: Vec<String> = old_first.iter().map(|r| when(r.started_at)).collect();
    let times = vec![Series::new("Average response", "c1", old_first.iter().map(|r| r.avg_ms as f64).collect())];
    let results = vec![Series::new("Failed requests", "c2", old_first.iter().map(|r| r.failed_requests as f64).collect())];
    let avg = runs.iter().map(|r| r.avg_ms).sum::<u64>() / runs.len().max(1) as u64;
    let slowest = runs.iter().map(|r| r.avg_ms).max().unwrap_or(0);
    let publish = {
        let (s, runs) = (s.clone(), runs.clone());
        move |_| {
            let (s, runs, root) = (s.clone(), runs.clone(), items::root_of(st));
            spawn(async move {
                let title = format!("{} status", s.name);
                let html = tokio::task::spawn_blocking(move || {
                    let bad: Vec<Failure> = runs.iter().filter(|r| !r.is_ok()).take(12).flat_map(|r| failures_of(&root, r.id, r.started_at)).collect();
                    report_html(&s, &runs, &bad)
                })
                .await;
                match html {
                    Ok(content) => st.share.clone().set(Some(ShareAsk { kind: "monitor", source: id.to_string(), file_name: format!("{title}.html"), title, content_type: "text/html", content })),
                    Err(e) => st.notify(format!("The report could not be made: {e}"), ToastLevel::Error),
                }
            });
        }
    };
    rsx! {
        div { class: "ws-row",
            SelectMenu { value: span(), aria_label: "Period".to_string(), options: vec![SelectOption::new("all", "Every kept check"), SelectOption::new("day", "Last 24 hours"), SelectOption::new("week", "Last 7 days")], on_change: move |v: String| span.set(v) }
            button { class: "btn btn-ghost ws-push", disabled: runs.is_empty(), onclick: publish, ActionIcon { name: "share", size: 13 } "Publish report" }
        }
        dl { class: "ws-stats",
            div { dt { "Checks" } dd { "{runs.len()}" } }
            div { dt { "Passed" } dd { "{percent(uptime(&runs, &m))}" } }
            div { dt { "Average response" } dd { "{avg} ms" } }
            div { dt { "Slowest check" } dd { "{slowest} ms" } }
        }
        if runs.len() > 1 {
            div { class: "home-columns",
                LineChart { title: "Response time", unit: "ms", series: times, labels: labels.clone() }
                LineChart { title: "Failed requests", series: results, labels }
            }
        }
        if let Some(list) = failures() {
            if !list.is_empty() {
                h3 { "Latest failures" }
                table { class: "ws-table",
                    thead { tr { th { "Time" } th { "Request" } th { "What went wrong" } th {} } }
                    tbody {
                        for (i, f) in list.into_iter().enumerate() {
                            tr { key: "{i}", td { "{when(f.at)}" } td { "{f.request}" } td { "{f.reason}" } td { button { class: "link-btn", onclick: move |_| on_pick.call(f.run), "Open check" } } }
                        }
                    }
                }
            }
        }
    }
}

fn failures_of(root: &std::path::Path, run: Uuid, at: DateTime<Utc>) -> Vec<Failure> {
    let Ok(report) = run_history::load_report(root, run) else { return Vec::new() };
    report
        .results
        .iter()
        .filter(|r| !r.passed)
        .take(5)
        .map(|r| {
            let test = r.test_results.iter().find(|t| !t.passed).map(|t| t.name.clone());
            let reason = r.error.clone().or(test).unwrap_or_else(|| r.status.map_or("No response".into(), |s| format!("Status {s}")));
            Failure { run, at, request: format!("{} {}", r.method, r.name), reason: reason.chars().take(200).collect() }
        })
        .collect()
}

/// Status page of a monitor. Holds names and numbers, no addresses, headers or bodies.
fn report_html(s: &Schedule, runs: &[RunRecord], failures: &[Failure]) -> String {
    use std::fmt::Write;
    let esc = crate::core::doc_gen::html_escape;
    let m = s.monitor.clone().unwrap_or_default();
    let (_, state) = state_of(s, runs, &m, false);
    let mut out = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>{name}</title><style>\
         :root{{color-scheme:light dark}}body{{font:15px/1.5 system-ui,sans-serif;max-width:760px;margin:40px auto;padding:0 20px}}\
         h1{{font-size:24px;margin:0}}p{{margin:4px 0 20px;opacity:.75}}dl{{display:flex;gap:32px;flex-wrap:wrap}}dt{{opacity:.7}}dd{{margin:0;font-size:22px;font-weight:600}}\
         .t{{display:flex;gap:2px;height:36px;margin:24px 0}}.t i{{flex:1;max-width:14px;background:#2e9e5b;border-radius:2px}}.t .f{{background:#d64545}}\
         table{{width:100%;border-collapse:collapse}}th,td{{text-align:left;padding:8px 6px;border-top:1px solid #8884}}</style>\
         <h1>{name}</h1><p>{state}. {frequency}. Updated {now}.</p><dl><div><dt>Passed</dt><dd>{up}</dd></div><div><dt>Checks</dt><dd>{count}</dd></div><div><dt>Average response</dt><dd>{avg} ms</dd></div></dl><div class=\"t\">",
        name = esc(&s.name),
        frequency = esc(&s.frequency.describe()),
        now = Utc::now().format("%b %-d, %Y, %H:%M UTC"),
        up = percent(uptime(runs, &m)),
        count = runs.len(),
        avg = runs.iter().map(|r| r.avg_ms).sum::<u64>() / runs.len().max(1) as u64,
    );
    for r in runs.iter().take(60).rev() {
        let _ = write!(out, "<i{} title=\"{}\"></i>", if is_good(r, &m) { "" } else { " class=\"f\"" }, r.started_at.format("%b %-d, %H:%M UTC"));
    }
    out.push_str("</div>");
    if !failures.is_empty() {
        out.push_str("<h2>Latest failures</h2><table><tr><th>Time</th><th>Request</th></tr>");
        for f in failures {
            // The reason can quote a response, so it stays inside the app.
            let _ = write!(out, "<tr><td>{}</td><td>{}</td></tr>", f.at.format("%b %-d, %H:%M UTC"), esc(&f.request));
        }
        out.push_str("</table>");
    }
    out.push_str("</html>");
    out
}

/// Edits the monitor settings of an existing one.
#[component]
pub fn MonitorEdit(id: Uuid) -> Element {
    let st = use_context::<WorkbenchState>();
    let Some(s) = st.schedules.read().iter().find(|s| s.id == id).cloned() else { return rsx! {} };
    let Some(m) = s.monitor.clone() else {
        return rsx! {
            button { class: "btn btn-ghost", onclick: move |_| edit_schedule(st, id, |s| s.monitor = Some(Monitor::default())), "Watch it as a monitor" }
        };
    };
    rsx! { MonitorFields { value: m, on_change: move |m| edit_schedule(st, id, |s| s.monitor = Some(m)) } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_published_report_keeps_details_inside() {
        let s = Schedule {
            id: Uuid::nil(),
            name: "Orders <live>".into(),
            owner: String::new(),
            settings: RunSettings::new(Uuid::nil()),
            frequency: Frequency::Hours { every: 1 },
            enabled: true,
            created_at: Utc::now(),
            last_started: None,
            monitor: Some(Monitor::default()),
        };
        let f = Failure { run: Uuid::nil(), at: Utc::now(), request: "GET Order".into(), reason: "token abc rejected".into() };
        let html = report_html(&s, &[], &[f]);
        assert!(html.contains("Orders &lt;live&gt;") && html.contains("GET Order"));
        assert!(!html.contains("token abc"));
    }
}
