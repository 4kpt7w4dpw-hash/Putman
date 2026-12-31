//! Insights, the service catalog and reports: what the workspace calls and how well it is described.

use chrono::{DateTime, Duration, Local, Utc};
use dioxus::prelude::*;
use uuid::Uuid;

use super::item_pages::when;
use super::items::{self, PageSwitch, Tool, ToolPage};
use super::state::WorkbenchState;
use super::team_pages::{save_text, SignInFirst};
use crate::core::governance;
use crate::core::insights::{endpoint_of, endpoints, over_time, Call, Endpoint, Stats};
use crate::core::items::{Governance, ItemBody};
use crate::core::{sync_team as team, Collection, CollectionItem};
use crate::runtime::{run_history, RunRecord, RunSource};
use crate::ui::chart::{LineChart, Series};
use crate::ui::icons::ActionIcon;
use crate::ui::{SelectMenu, SelectOption};

/// Reports read for the numbers: each one is a file.
const REPORTS_MAX: usize = 80;

const PERIODS: [(&str, &str); 4] = [("1", "Last 24 hours"), ("7", "Last 7 days"), ("30", "Last 30 days"), ("0", "Everything kept")];

fn period_start(days: &str) -> DateTime<Utc> {
    match days.parse::<i64>() {
        Ok(n) if n > 0 => Utc::now() - Duration::days(n),
        _ => DateTime::UNIX_EPOCH,
    }
}

/// Calls from History and from the kept run reports, newest first.
fn use_calls(st: WorkbenchState, days: String) -> Resource<Vec<Call>> {
    use_resource(use_reactive!(|(days,)| async move {
        let since = period_start(&days);
        let (runs, history): (Vec<RunRecord>, Vec<Call>) = {
            let cols = st.collections.read();
            let owner = |request: Uuid| cols.iter().find(|c| governance::requests(c).iter().any(|r| r.id == request)).map(|c| c.id);
            let calls = st.history.read().iter().filter(|h| h.at >= since).filter_map(|h| {
                let (host, path) = endpoint_of(&h.url)?;
                Some(Call { at: h.at, method: h.method.as_str().into(), host, path, status: h.status, ms: h.elapsed_ms.map(|m| m as u64), source: "History", collection: owner(h.draft.id), request: h.draft.id })
            }).collect();
            (st.runs.read().iter().filter(|r| r.started_at >= since).take(REPORTS_MAX).cloned().collect(), calls)
        };
        let root = items::root_of(st);
        let from_runs = tokio::task::spawn_blocking(move || runs.iter().flat_map(|r| calls_of(&root, r)).collect::<Vec<Call>>()).await.unwrap_or_default();
        let mut all = history;
        all.extend(from_runs);
        all.sort_by_key(|c| std::cmp::Reverse(c.at));
        all
    }))
}

fn calls_of(root: &std::path::Path, run: &RunRecord) -> Vec<Call> {
    let Ok(report) = run_history::load_report(root, run.id) else { return Vec::new() };
    let source = if matches!(run.source, RunSource::Schedule { .. }) { "Monitor" } else { "Runner" };
    report
        .results
        .iter()
        .filter_map(|r| {
            let (host, path) = endpoint_of(&r.url)?;
            Some(Call { at: run.started_at, method: r.method.clone(), host, path, status: r.status, ms: r.elapsed_ms.map(|m| m as u64), source, collection: Some(run.settings.collection_id), request: r.request_id })
        })
        .collect()
}

fn rules(st: WorkbenchState) -> Governance {
    items::single(st, |b| if let ItemBody::Governance(g) = b { Some(g) } else { None })
}

fn collection_options(st: WorkbenchState, first: &str) -> Vec<SelectOption> {
    std::iter::once(SelectOption::new("", first)).chain(st.collections.read().iter().map(|c| SelectOption::new(c.id.to_string(), c.name.clone()))).collect()
}

fn rate(s: &Stats) -> String {
    format!("{:.1}%", s.error_rate())
}

fn stamp(at: Option<DateTime<Utc>>) -> String {
    at.map(when).unwrap_or_default()
}

// ------------------------------------------------------------------ Insights

#[component]
pub fn InsightsPage() -> Element {
    let st = use_context::<WorkbenchState>();
    let mut days = use_signal(|| "7".to_string());
    let mut source = use_signal(String::new);
    let mut col = use_signal(String::new);
    let mut host = use_signal(String::new);
    let mut tab = use_signal(|| "overview".to_string());
    let calls = use_calls(st, days());
    let Some(all) = calls() else { return rsx! { ToolPage { tool: Tool::Insights, crate::ui::loading::SkeletonBars { n: 6 } } } };
    let mut hosts: Vec<String> = all.iter().map(|c| c.host.clone()).collect();
    hosts.sort();
    hosts.dedup();
    let picked = Uuid::parse_str(&col()).ok();
    let shown: Vec<Call> = all
        .into_iter()
        .filter(|c| (source().is_empty() || c.source == source()) && (host().is_empty() || c.host == host()) && (picked.is_none() || c.collection == picked))
        .collect();
    let pick = move |h: String| host.set(h);
    rsx! {
        ToolPage { tool: Tool::Insights,
            p { class: "hint", "Built from the calls PutMan made on this computer: History, collection runs and monitors. Traffic from other clients is not included." }
            div { class: "ws-row wrap",
                SelectMenu { value: days(), aria_label: "Period".to_string(), options: PERIODS.iter().map(|(v, l)| SelectOption::new(*v, *l)).collect::<Vec<_>>(), on_change: move |v: String| days.set(v) }
                SelectMenu { value: source(), aria_label: "Source".to_string(), options: vec![SelectOption::new("", "Every source"), SelectOption::new("History", "Sent by hand"), SelectOption::new("Runner", "Collection runs"), SelectOption::new("Monitor", "Monitors and schedules")], on_change: move |v: String| source.set(v) }
                SelectMenu { value: col(), aria_label: "Collection".to_string(), options: collection_options(st, "Every collection"), on_change: move |v: String| col.set(v) }
                SelectMenu { value: host(), aria_label: "Service".to_string(), options: std::iter::once(SelectOption::new("", "Every service")).chain(hosts.iter().map(|h| SelectOption::new(h.clone(), h.clone()))).collect::<Vec<_>>(), on_change: pick }
            }
            PageSwitch { value: tab(), options: [("overview", "Overview"), ("errors", "Errors"), ("latency", "Response times"), ("endpoints", "Endpoints")].map(|(k, l)| (k.to_string(), l.to_string())).to_vec(), on_change: move |v| tab.set(v) }
            if shown.is_empty() {
                p { class: "ws-empty", "No calls match. Send a request or run a collection, or choose a longer period." }
            } else if tab() == "overview" {
                Overview { calls: shown, days: days() }
            } else if tab() == "errors" {
                Errors { calls: shown }
            } else {
                Endpoints { calls: shown, by_time: tab() == "latency" }
            }
        }
    }
}

#[component]
fn Overview(calls: Vec<Call>, days: String) -> Element {
    let s = Stats::of(&calls);
    let from = period_start(&days).max(calls.last().map(|c| c.at).unwrap_or_default());
    let slots = over_time(&calls, from, Utc::now(), 24);
    let format = if Utc::now() - from > Duration::days(2) { "%b %-d, %H:%M" } else { "%H:%M" };
    let labels: Vec<String> = slots.iter().map(|(t, _)| t.with_timezone(&Local).format(format).to_string()).collect();
    let line = |f: fn(&Stats) -> f64| slots.iter().map(|(_, s)| f(s)).collect::<Vec<f64>>();
    let traffic = vec![Series::new("Calls", "c1", line(|s| s.calls as f64)), Series::new("Errors", "c2", line(|s| s.errors as f64))];
    let times = vec![Series::new("Median", "c1", line(|s| s.p50 as f64)), Series::new("95th percentile", "c3", line(|s| s.p95 as f64))];
    rsx! {
        dl { class: "ws-stats",
            div { dt { "Calls" } dd { "{s.calls}" } }
            div { dt { "Errors" } dd { "{rate(&s)}" } }
            div { dt { "Median time" } dd { "{s.p50} ms" } }
            div { dt { "95th percentile" } dd { "{s.p95} ms" } }
        }
        div { class: "home-columns",
            LineChart { title: "Calls and errors", series: traffic, labels: labels.clone() }
            LineChart { title: "Response time", unit: "ms", series: times, labels }
        }
    }
}

#[component]
fn Errors(calls: Vec<Call>) -> Element {
    let st = use_context::<WorkbenchState>();
    let bad: Vec<Call> = calls.into_iter().filter(Call::is_error).collect();
    let mut kinds: std::collections::BTreeMap<String, usize> = Default::default();
    for c in &bad {
        *kinds.entry(c.status.map_or("No response".into(), |s| s.to_string())).or_default() += 1;
    }
    rsx! {
        if bad.is_empty() { p { class: "ws-empty", "No errors in this period." } }
        div { class: "ws-row wrap", for (kind, n) in kinds { span { key: "{kind}", class: "ws-pill", "{kind}: {n}" } } }
        if !bad.is_empty() {
            table { class: "ws-table",
                thead { tr { th { "Time" } th { "Status" } th { "Endpoint" } th { "Source" } th {} } }
                tbody {
                    for (i, c) in bad.into_iter().take(200).enumerate() {
                        {
                            let status = c.status.map_or("No response".to_string(), |s| s.to_string());
                            rsx! {
                                tr { key: "{i}",
                                    td { "{when(c.at)}" }
                                    td { span { class: "run-verdict fail", "{status}" } }
                                    td { "{c.method} {c.host}{c.path}" }
                                    td { "{c.source}" }
                                    td { button { class: "link-btn", onclick: move |_| items::open_request(st, c.request), "Open request" } }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn Endpoints(calls: Vec<Call>, by_time: bool) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut search = use_signal(String::new);
    let needle = search().to_lowercase();
    let mut list: Vec<Endpoint> = endpoints(&calls);
    if by_time {
        list.sort_by_key(|e| std::cmp::Reverse(e.stats.p95));
    }
    list.retain(|e| format!("{} {}{}", e.method, e.host, e.path).to_lowercase().contains(&needle));
    let slowest = list.iter().map(|e| e.stats.p95).max().unwrap_or(0).max(1);
    rsx! {
        input { r#type: "text", class: "ws-search", placeholder: "Search endpoints", aria_label: "Search endpoints", value: "{search}", oninput: move |e| search.set(e.value()) }
        table { class: "ws-table",
            thead { tr { th { "Endpoint" } th { "Calls" } th { "Errors" } th { "Median" } th { "95th percentile" } th { "Last call" } } }
            tbody {
                for (i, e) in list.into_iter().take(300).enumerate() {
                    {
                        let width = 100 * e.stats.p95 / slowest;
                        rsx! {
                            tr { key: "{i}",
                                td { button { class: "link-btn", onclick: move |_| items::open_request(st, e.request), "{e.method} {e.path}" } div { class: "hint", "{e.host}" } }
                                td { "{e.stats.calls}" }
                                td { "{rate(&e.stats)}" }
                                td { "{e.stats.p50} ms" }
                                td { "{e.stats.p95} ms" if by_time { span { class: "ws-meter", aria_hidden: "true", i { style: "width: {width}%" } } } }
                                td { "{stamp(e.stats.last)}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ Service catalog

/// Host a request goes to, with its variables filled in where they have a value.
fn host_of(st: WorkbenchState, col: &Collection, url: &str) -> String {
    let mut vars = st.vars.read().clone();
    vars.collection = col.variables_map();
    let full = vars.resolve_string_non_vault(url);
    let host = endpoint_of(&full).map(|(h, _)| h);
    // A host that is still a variable keeps its name: {{base_url}}.
    host.filter(|_| !full.contains("{{")).unwrap_or_else(|| {
        let rest = full.split_once("://").map_or(full.as_str(), |(_, r)| r);
        rest.split(['/', '?']).next().unwrap_or_default().to_string()
    })
}

#[derive(Clone, PartialEq)]
struct Service {
    host: String,
    /// Collection and request.
    requests: Vec<(Uuid, String, crate::core::RequestDraft)>,
    stats: Stats,
}

#[component]
pub fn CatalogPage() -> Element {
    let st = use_context::<WorkbenchState>();
    let mut search = use_signal(String::new);
    let mut open = use_signal(|| None::<String>);
    let mut tab = use_signal(|| "services".to_string());
    let calls = use_calls(st, "30".into())().unwrap_or_default();
    let services = use_memo(use_reactive!(|(calls,)| {
        let mut map: std::collections::BTreeMap<String, Vec<_>> = Default::default();
        for col in st.collections.read().iter() {
            for r in governance::requests(col).into_iter().filter(|r| !r.url.trim().is_empty()) {
                map.entry(host_of(st, col, &r.url)).or_default().push((col.id, col.name.clone(), r.clone()));
            }
        }
        map.into_iter()
            .map(|(host, requests)| Service { stats: Stats::of(calls.iter().filter(|c| c.host == host)), host, requests })
            .collect::<Vec<_>>()
    }));
    let needle = search().to_lowercase();
    let list: Vec<Service> = services().into_iter().filter(|s| s.host.to_lowercase().contains(&needle) || s.requests.iter().any(|(_, c, _)| c.to_lowercase().contains(&needle))).collect();
    let current = open().and_then(|h| services().into_iter().find(|s| s.host == h));
    rsx! {
        ToolPage { tool: Tool::Catalog,
            if let Some(s) = current {
                button { class: "link-btn", onclick: move |_| open.set(None), "← All services" }
                ServiceView { service: s }
            } else {
                PageSwitch { value: tab(), options: vec![("services".into(), "Services".into()), ("score".into(), "Quality score".into())], on_change: move |v| tab.set(v) }
                if tab() == "score" { ScoreBoard {} } else {
                    input { r#type: "text", class: "ws-search", placeholder: "Search services and collections", aria_label: "Search services", value: "{search}", oninput: move |e| search.set(e.value()) }
                    if list.is_empty() { p { class: "ws-empty", "No services. They come from the addresses of your requests." } }
                    div { class: "ws-cards",
                        for s in list {
                            {
                                let mut cols: Vec<String> = s.requests.iter().map(|(_, c, _)| c.clone()).collect();
                                cols.dedup();
                                let from = cols.join(", ");
                                let host = s.host.clone();
                                let name = if s.host.is_empty() { "No address".to_string() } else { s.host.clone() };
                                rsx! {
                                    button { key: "{s.host}", class: "ws-card", onclick: move |_| open.set(Some(host.clone())),
                                        strong { "{name}" }
                                        span { "{s.requests.len()} requests" }
                                        span { class: "hint", "{from}" }
                                        if s.stats.calls > 0 { span { class: "hint", "{s.stats.calls} calls, {rate(&s.stats)} errors, {s.stats.p95} ms at the 95th percentile" } } else { span { class: "hint", "Not called in the last 30 days" } }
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

#[component]
fn ServiceView(service: Service) -> Element {
    let st = use_context::<WorkbenchState>();
    let n = service.requests.len().max(1);
    let share = |f: fn(&crate::core::RequestDraft) -> bool| format!("{}%", 100 * service.requests.iter().filter(|(_, _, r)| f(r)).count() / n);
    let mut cols: Vec<(Uuid, String)> = service.requests.iter().map(|(id, c, _)| (*id, c.clone())).collect();
    cols.dedup();
    let mut auths: Vec<&str> = service.requests.iter().map(|(_, _, r)| crate::core::auth_fields::type_label(r.auth.auth_type)).collect();
    auths.sort_unstable();
    auths.dedup();
    let auths = auths.join(", ");
    rsx! {
        h2 { "{service.host}" }
        dl { class: "ws-stats",
            div { dt { "Requests" } dd { "{service.requests.len()}" } }
            div { dt { "Described" } dd { {share(|r| !r.description.trim().is_empty())} } }
            div { dt { "Tested" } dd { {share(|r| !r.test_script.trim().is_empty())} } }
            div { dt { "With examples" } dd { {share(|r| !r.examples.is_empty())} } }
            div { dt { "Errors, 30 days" } dd { if service.stats.calls > 0 { "{rate(&service.stats)}" } else { "—" } } }
        }
        p { class: "hint", "Authorization: {auths}" }
        div { class: "ws-row wrap", span { class: "hint", "Collections" }
            for (id, name) in cols { button { key: "{id}", class: "link-btn", onclick: move |_| items::open(st, id), "{name}" } }
        }
        table { class: "ws-table",
            thead { tr { th { "Request" } th { "Address" } th { "Collection" } } }
            tbody {
                for (_, col, r) in service.requests {
                    tr { key: "{r.id}", td { button { class: "link-btn", onclick: move |_| items::open_request(st, r.id), "{r.method.as_str()} {r.name}" } } td { "{r.url}" } td { "{col}" } }
                }
            }
        }
    }
}

/// Collections ranked by how many rules they keep.
#[component]
pub fn ScoreBoard() -> Element {
    let st = use_context::<WorkbenchState>();
    let g = rules(st);
    let mut rows: Vec<(Uuid, String, usize, Option<u8>, String)> = st
        .collections
        .read()
        .iter()
        .map(|c| {
            let found = governance::check(c, &g);
            let mut count: std::collections::BTreeMap<&str, usize> = Default::default();
            for f in &found {
                *count.entry(&f.title).or_default() += 1;
            }
            let worst = count.iter().max_by_key(|(_, n)| **n).map(|(t, n)| format!("{t} ({n})")).unwrap_or_default();
            (c.id, c.name.clone(), governance::requests(c).len(), governance::score(c, &g), worst)
        })
        .collect();
    rows.sort_by_key(|r| r.3.unwrap_or(101));
    rsx! {
        p { class: "hint", "100 means every request keeps every rule. "
            button { class: "link-btn", onclick: move |_| items::open_tool(st, Tool::Governance), "Change the rules" } }
        table { class: "ws-table",
            thead { tr { th { "Collection" } th { "Requests" } th { "Score" } th { "Broken most" } } }
            tbody {
                for (id, name, count, score, worst) in rows {
                    {
                        let n = score.unwrap_or(0);
                        rsx! {
                            tr { key: "{id}",
                                td { button { class: "link-btn", onclick: move |_| items::open(st, id), "{name}" } }
                                td { "{count}" }
                                td { if score.is_some() { "{n} " span { class: "ws-meter", aria_hidden: "true", i { style: "width: {n}%" } } } else { "—" } }
                                td { "{worst}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ Reports

#[derive(Clone, PartialEq)]
struct ReportRow {
    name: String,
    requests: usize,
    described: usize,
    tested: usize,
    examples: usize,
    runs: usize,
    passed: usize,
    score: Option<u8>,
}

impl ReportRow {
    const HEAD: [&'static str; 7] = ["Name", "Requests", "Described", "Tested", "With examples", "Runs passed", "Score"];

    fn cells(&self) -> [String; 7] {
        let share = |n: usize| if self.requests == 0 { "—".to_string() } else { format!("{}%", 100 * n / self.requests) };
        [
            self.name.clone(),
            self.requests.to_string(),
            share(self.described),
            share(self.tested),
            share(self.examples),
            if self.runs == 0 { "—".into() } else { format!("{} of {}", self.passed, self.runs) },
            self.score.map_or("—".into(), |s| s.to_string()),
        ]
    }
}

fn report_row(name: &str, col: &Collection, runs: &[&RunRecord], g: &Governance) -> ReportRow {
    let all = governance::requests(col);
    ReportRow {
        name: name.into(),
        requests: all.len(),
        described: all.iter().filter(|r| !r.description.trim().is_empty()).count(),
        tested: all.iter().filter(|r| !r.test_script.trim().is_empty()).count(),
        examples: all.iter().filter(|r| !r.examples.is_empty()).count(),
        runs: runs.len(),
        passed: runs.iter().filter(|r| r.is_ok()).count(),
        score: governance::score(col, g),
    }
}

#[component]
pub fn ReportsPage() -> Element {
    let st = use_context::<WorkbenchState>();
    let mut scope = use_signal(String::new);
    let mut days = use_signal(|| "30".to_string());
    let mut tab = use_signal(|| "workspace".to_string());
    let since = period_start(&days());
    let g = rules(st);
    let cols = st.collections.read();
    let runs = st.runs.read();
    let recent = |id: Uuid| runs.iter().filter(|r| r.settings.collection_id == id && r.started_at >= since).collect::<Vec<_>>();
    let picked = Uuid::parse_str(&scope()).ok();
    let rows: Vec<ReportRow> = match picked.and_then(|id| cols.iter().find(|c| c.id == id)) {
        // One collection: a row per folder.
        Some(col) => {
            let part = |items: Vec<CollectionItem>| Collection { items, ..Collection::new("") };
            let loose = col.items.iter().filter(|i| matches!(i, CollectionItem::Request(_))).cloned().collect::<Vec<_>>();
            let mut rows = vec![report_row(&col.name, col, &recent(col.id), &g)];
            rows.extend(col.items.iter().filter_map(|i| if let CollectionItem::Folder(f) = i { Some(report_row(&f.name, &part(f.items.clone()), &[], &g)) } else { None }));
            if !loose.is_empty() && rows.len() > 1 {
                rows.push(report_row("Outside folders", &part(loose), &[], &g));
            }
            rows
        }
        None => cols.iter().map(|c| report_row(&c.name, c, &recent(c.id), &g)).collect(),
    };
    let whole: &[ReportRow] = if picked.is_some() { &rows[..rows.len().min(1)] } else { &rows };
    let sum = |f: fn(&ReportRow) -> usize| whole.iter().map(f).sum::<usize>();
    let requests = sum(|r| r.requests);
    let part = |n: usize| if requests == 0 { "—".to_string() } else { format!("{}%", 100 * n / requests) };
    let (ran, passed) = (sum(|r| r.runs), sum(|r| r.passed));
    let csv = {
        let rows = rows.clone();
        move |_| {
            let mut out = vec![ReportRow::HEAD.join(",")];
            out.extend(rows.iter().map(|r| r.cells().map(|c| csv_cell(&c)).join(",")));
            save_text(st, "report.csv".into(), out.join("\n"));
        }
    };
    rsx! {
        ToolPage { tool: Tool::Reports,
            actions: rsx! { button { class: "btn btn-ghost", onclick: csv, ActionIcon { name: "export", size: 13 } "Save as CSV" } },
            PageSwitch { value: tab(), options: vec![("workspace".into(), "Workspace".into()), ("groups".into(), "Groups".into())], on_change: move |v| tab.set(v) }
            if tab() == "groups" { GroupReport {} } else {
                div { class: "ws-row wrap",
                    SelectMenu { value: scope(), aria_label: "Scope".to_string(), options: collection_options(st, "Whole workspace"), on_change: move |v: String| scope.set(v) }
                    SelectMenu { value: days(), aria_label: "Period of the runs".to_string(), options: PERIODS.iter().map(|(v, l)| SelectOption::new(*v, *l)).collect::<Vec<_>>(), on_change: move |v: String| days.set(v) }
                }
                dl { class: "ws-stats",
                    div { dt { "Requests" } dd { "{requests}" } }
                    div { dt { "Described" } dd { "{part(sum(|r| r.described))}" } }
                    div { dt { "Tested" } dd { "{part(sum(|r| r.tested))}" } }
                    div { dt { "Runs passed" } dd { if ran == 0 { "—" } else { "{passed} of {ran}" } } }
                }
                table { class: "ws-table",
                    thead { tr { for h in ReportRow::HEAD { th { key: "{h}", "{h}" } } } }
                    tbody { for (i, r) in rows.iter().enumerate() { tr { key: "{i}", for (j, c) in r.cells().into_iter().enumerate() { td { key: "{j}", "{c}" } } } } }
                }
            }
        }
    }
}

/// Quoted where needed. A cell that starts like a formula would run in a spreadsheet.
fn csv_cell(text: &str) -> String {
    let text = if text.starts_with(['=', '+', '-', '@']) { format!("'{text}") } else { text.to_string() };
    if text.contains([',', '"', '\n']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text }
}

/// Workspaces of a server group and what happens in them.
#[component]
fn GroupReport() -> Element {
    let st = use_context::<WorkbenchState>();
    let mut group = use_signal(String::new);
    let signed_in = st.server_account.read().is_some();
    let data = use_resource(move || async move {
        if !signed_in {
            return Ok(Default::default());
        }
        let groups = team::groups().await?;
        let usage = team::usage().await?;
        let mut access: Vec<(String, String)> = Vec::new();
        for w in &usage.workspaces {
            // A workspace the person may not manage still answers; one that does not is left out.
            access.extend(team::workspace_groups(&w.id).await.unwrap_or_default().into_iter().map(|g| (g.id, w.id.clone())));
        }
        Ok::<_, crate::core::sync_server::ServerError>((groups, usage.workspaces, access))
    });
    if !signed_in {
        return rsx! { SignInFirst { what: "Groups live on a PutMan Server." } };
    }
    let (groups, workspaces, access) = match data() {
        None => return rsx! { crate::ui::loading::SkeletonBars { n: 4 } },
        Some(Err(e)) => return rsx! { p { class: "ws-empty", role: "alert", "{e}" } },
        Some(Ok(d)) => d,
    };
    let shown: Vec<_> = workspaces.into_iter().filter(|w| group().is_empty() || access.iter().any(|(g, id)| *g == group() && *id == w.id)).collect();
    rsx! {
        SelectMenu { value: group(), aria_label: "Group".to_string(), options: std::iter::once(SelectOption::new("", "Every workspace")).chain(groups.iter().map(|g| SelectOption::new(g.id.clone(), g.name.clone()))).collect::<Vec<_>>(), on_change: move |v: String| group.set(v) }
        if shown.is_empty() { p { class: "ws-empty", "This group has no workspace yet." } } else {
            table { class: "ws-table",
                thead { tr { th { "Workspace" } th { "People" } th { "Syncs" } th { "Shared links" } th { "Link views" } } }
                tbody { for w in shown { tr { key: "{w.id}", td { "{w.name}" } td { "{w.members}" } td { "{w.syncs}" } td { "{w.links}" } td { "{w.views}" } } } }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_cells_are_safe() {
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("=1+1"), "'=1+1");
        assert_eq!(csv_cell("say \"hi\""), "\"say \"\"hi\"\"\"");
    }
}
