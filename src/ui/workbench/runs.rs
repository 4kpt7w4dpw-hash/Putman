//! Collection runs: starting them, their history, and runs on a schedule.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local, NaiveTime, Utc};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use uuid::Uuid;

use super::item_pages::when;
use super::state::WorkbenchState;
use crate::core::integrations::Message;
use crate::core::schedule::{load_schedules, save_schedules, Monitor};
use crate::core::{
    apply_collection_map, apply_environment_map, find_environment, push_console, Collection, CookieJar, Frequency,
    RunSettings, Schedule, VariableContext, DAY_NAMES,
};
use crate::runtime::run_history::{self, RunChange, Tally};
use crate::runtime::{
    ordered_requests, run_collection_with_config, RunRecord, RunSource, RunnerConfig, RunnerProgress, RunnerProgressSnapshot,
    RunnerReport,
};
use crate::ui::icons::ActionIcon;
use crate::ui::sidebar::{SidebarAction, SidebarEvent};
use crate::ui::{CollectionEditorTab, RunnerResultsView, SelectMenu, SelectOption, ToastLevel};

/// Page that lists every schedule.
pub const SCHEDULES_PAGE: Uuid = Uuid::from_u128(0x5c4e_d01e_0000_4000_8000_0000_0000_0001);

/// A schedule starts at most this late; the app looks every few seconds.
const GRACE_SECONDS: i64 = 90;

fn root_of(st: WorkbenchState) -> PathBuf {
    PathBuf::from(&*st.data_root.peek())
}

pub fn reload(mut st: WorkbenchState) {
    let root = root_of(st);
    if root.as_os_str().is_empty() {
        return;
    }
    st.runs.set(run_history::list(&root));
    st.schedules.set(load_schedules(&root));
    super::items::reload(st);
}

/// "1s 458ms", "2m 3s".
pub fn duration(ms: u64) -> String {
    match ms {
        0..=999 => format!("{ms}ms"),
        1_000..=59_999 => format!("{}s {}ms", ms / 1000, ms % 1000),
        _ => format!("{}m {}s", ms / 60_000, ms / 1000 % 60),
    }
}

struct Prepared {
    collection: Collection,
    vars: VariableContext,
    environment: String,
    config: RunnerConfig,
    planned: usize,
}

fn prepare(st: WorkbenchState, settings: &RunSettings) -> Option<Prepared> {
    let collection = st.collections.peek().iter().find(|c| c.id == settings.collection_id).cloned()?;
    let mut vars = st.vars.peek().clone();
    vars.collection = collection.variables_map();
    let envs = st.environments.peek();
    let env = find_environment(&envs, settings.environment_id);
    vars.environment = env.map(|e| e.to_map()).unwrap_or_default();
    let all = ordered_requests(&collection);
    let requests = if settings.request_ids.is_empty() {
        all.len()
    } else {
        settings.request_ids.iter().filter(|id| all.iter().any(|r| r.id == **id)).count()
    };
    let root = root_of(st);
    Some(Prepared {
        environment: env.map(|e| e.name.clone()).unwrap_or_default(),
        vars,
        planned: requests * settings.iterations.max(1),
        config: RunnerConfig {
            iterations: settings.iterations,
            delay_ms: settings.delay_ms,
            timeout_ms: settings.timeout_ms,
            data_file: settings.data_file.clone(),
            data_format: settings.data_format,
            // The panel already resolved folder scope into request ids.
            folder_filter: None,
            selected_request_ids: settings.request_ids.clone(),
            stop_on_error: settings.stop_on_error,
            cancel: None,
            progress: None,
            workspace_root: Some(root).filter(|p| !p.as_os_str().is_empty()),
        },
        collection,
    })
}

type Finished = (RunnerReport, CookieJar, VariableContext, RunRecord, Result<(), String>);

/// Runs on its own thread and keeps the result in the history of `root`.
async fn execute(st: WorkbenchState, p: Prepared, settings: RunSettings, source: RunSource, retries: u8) -> Result<Finished, String> {
    let app_settings = st.app_settings.peek().clone();
    let mut jar = st.cookies.peek().clone();
    let root = root_of(st);
    tokio::task::spawn_blocking(move || {
        let started = Utc::now();
        let (vars_before, jar_before) = (p.vars, jar.clone());
        let mut vars = vars_before.clone();
        let run = |vars: &mut VariableContext, jar: &mut CookieJar| run_collection_with_config(&p.collection, vars, jar, Some(&app_settings), None, &p.config);
        let mut report = run(&mut vars, &mut jar);
        for n in 1..=retries {
            if report.failed_count() == 0 {
                break;
            }
            std::thread::sleep(Duration::from_secs(3 * u64::from(n)));
            // From the start again, as if the failed attempt had not happened.
            (vars, jar) = (vars_before.clone(), jar_before.clone());
            report = run(&mut vars, &mut jar);
        }
        let record = RunRecord::new(&report, settings, source, p.collection.name, p.environment, started, p.planned);
        let saved = run_history::save(&root, record.clone(), &report);
        (report, jar, vars, record, saved)
    })
    .await
    .map_err(|e| e.to_string())
}

/// Starts a run from the Runner page.
pub fn start(mut st: WorkbenchState, settings: RunSettings) {
    if *st.runner_running.peek() {
        return;
    }
    let Some(mut p) = prepare(st, &settings) else {
        st.status_msg.set("collection not found".into());
        return;
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let progress = Arc::new(RunnerProgress::default());
    p.config.cancel = Some(cancel.clone());
    p.config.progress = Some(progress.clone());
    st.runner_cancel.set(Some(cancel.clone()));
    st.runner_progress.set(Some(RunnerProgressSnapshot::default()));
    st.runner_running.set(true);
    st.runner_report.set(None);
    st.runner_record.set(None);
    st.console_open.set(true);

    let is_current = move |flag: &Arc<AtomicBool>| st.runner_cancel.peek().as_ref().is_some_and(|c| Arc::ptr_eq(c, flag));
    let feed = progress.clone();
    let push_live_console = move || {
        let fresh = feed.take_console();
        if !fresh.is_empty() {
            let mut console = st.console_lines;
            console.with_mut(|lines| fresh.into_iter().for_each(|line| push_console(lines, line)));
        }
    };
    let push_last_console = push_live_console.clone();
    let poll_flag = cancel.clone();
    // spawn_forever: this page unmounts on tab switch; the run must outlive it.
    spawn_forever(async move {
        while *st.runner_running.peek() && is_current(&poll_flag) {
            let snap = progress.snapshot();
            if st.runner_progress.peek().as_ref() != Some(&snap) {
                st.runner_progress.set(Some(snap));
            }
            push_live_console();
            tokio::time::sleep(Duration::from_millis(75)).await;
        }
    });
    spawn_forever(async move {
        let persist = settings.persist_vars;
        let (env, col) = (settings.environment_id, settings.collection_id);
        let done = execute(st, p, settings, RunSource::Runner, 0).await;
        if !is_current(&cancel) {
            // Workspace was switched mid-run (or superseded by a new run).
            return;
        }
        match done {
            Ok((report, jar, vars, record, saved)) => {
                if persist {
                    keep_variables(st, env, col, jar, vars);
                }
                // Lines published after the last poll.
                push_last_console();
                st.status_msg.set(format!(
                    "runner: {} — pass={} fail={}",
                    report.stopped.as_deref().unwrap_or("completed"),
                    report.passed_count(),
                    report.failed_count()
                ));
                announce(st, &record);
                st.runner_report.set(Some(report));
                st.runner_record.set(Some(record));
                if let Err(e) = saved {
                    st.notify(format!("The run finished but could not be added to the history: {e}"), ToastLevel::Warn);
                }
                reload(st);
            }
            Err(e) => st.status_msg.set(format!("runner join: {e}")),
        }
        st.runner_running.set(false);
        st.runner_cancel.set(None);
        st.runner_progress.set(None);
        if persist {
            st.persist();
        }
    });
}

/// Writes what the scripts of a run changed back to the workspace.
fn keep_variables(mut st: WorkbenchState, env: Option<Uuid>, col: Uuid, jar: CookieJar, mut vars: VariableContext) {
    st.cookies.set(jar);
    if let Some(id) = env {
        st.environments.with_mut(|envs| {
            if let Some(env) = envs.iter_mut().find(|e| e.id == id) {
                apply_environment_map(env, &vars.environment);
            }
        });
    }
    st.collections.with_mut(|cols| {
        if let Some(c) = cols.iter_mut().find(|c| c.id == col) {
            apply_collection_map(c, &vars.collection);
        }
    });
    vars.vault = st.vars.peek().vault.clone();
    // The run may have used another environment and collection than the open request does.
    let envs = st.environments.peek().clone();
    super::state::sync_env_vars(&envs, *st.active_env_id.peek(), &mut vars);
    let active = *st.active_collection_id.peek();
    vars.collection = st.collections.peek().iter().find(|c| Some(c.id) == active).map(Collection::variables_map).unwrap_or_default();
    st.vars.set(vars);
}

// ---------------------------------------------------------------- Schedules

fn change_schedules(mut st: WorkbenchState, edit: impl FnOnce(&mut Vec<Schedule>)) {
    let root = root_of(st);
    let mut list = load_schedules(&root);
    edit(&mut list);
    if let Err(e) = save_schedules(&root, &list) {
        st.notify(format!("Could not save the schedules: {e}"), ToastLevel::Error);
    }
    st.schedules.set(list);
}

pub fn edit_schedule(st: WorkbenchState, id: Uuid, edit: impl FnOnce(&mut Schedule)) {
    change_schedules(st, |list| {
        if let Some(s) = list.iter_mut().find(|s| s.id == id) {
            edit(s);
        }
    });
}

pub fn new_schedule(st: WorkbenchState, name: String, settings: RunSettings, frequency: Frequency) {
    add_schedule(st, name, settings, frequency, None);
}

pub fn new_monitor(st: WorkbenchState, name: String, settings: RunSettings, frequency: Frequency, monitor: Monitor) {
    let id = add_schedule(st, name, settings, frequency, Some(monitor));
    // The first check runs right away, so a mistake shows now and not later.
    run_schedule(st, id);
}

/// Tells the integrations that a run ended.
fn announce(st: WorkbenchState, record: &RunRecord) {
    let title = |what: &str| format!("Run of {} {what}", record.collection_name);
    let text = format!(
        "{} of {} requests failed, {} of {} tests passed, {}.",
        record.failed_requests, record.requests, record.tests_passed, record.tests, duration(record.duration_ms)
    );
    let about = record.settings.collection_id.to_string();
    let send = |event, title| super::integrations::fire(st, Message { event, title, text: text.clone(), about: about.clone() }, &[]);
    if !record.is_ok() {
        send("run_failed", title("failed"));
    }
    send("run_finished", title("finished"));
}

fn add_schedule(st: WorkbenchState, name: String, settings: RunSettings, frequency: Frequency, monitor: Option<Monitor>) -> Uuid {
    let owner = st.server_account.peek().as_ref().map(|a| a.name.clone()).filter(|n| !n.is_empty());
    let schedule = Schedule {
        id: Uuid::new_v4(),
        name: if name.trim().is_empty() { "Untitled schedule".into() } else { name.trim().to_string() },
        owner: owner.unwrap_or_else(|| "You".into()),
        // A run nobody watches must not change variables behind the user's back.
        settings: RunSettings { persist_vars: false, ..settings },
        frequency,
        enabled: true,
        created_at: Utc::now(),
        last_started: None,
        monitor,
    };
    let id = schedule.id;
    let made = if schedule.monitor.is_some() { "Monitor created" } else { "Schedule created" };
    change_schedules(st, |list| list.push(schedule));
    st.notify(made, ToastLevel::Success);
    open_page(st, id);
    id
}

pub fn open_page(mut st: WorkbenchState, id: Uuid) {
    st.hide_stage_pages();
    st.editing_collection_id.set(Some(id));
}

/// The Runs tab of a collection.
pub fn open_runs(mut st: WorkbenchState, collection: Uuid) {
    st.collection_tab.set(Some((collection, CollectionEditorTab::Runs)));
    open_page(st, collection);
}

/// Opens the runner set up like an earlier run.
fn open_runner(mut st: WorkbenchState, settings: RunSettings) {
    if !*st.runner_running.peek() {
        st.runner_target.set(Some(settings));
        st.runner_report.set(None);
        st.runner_record.set(None);
    }
    st.hide_stage_pages();
    st.runner_tab_open.set(true);
    st.show_runner.set(true);
}

/// Starts due schedules while the app is open.
pub fn use_scheduler(st: WorkbenchState) {
    use_effect(move || {
        let _ = (st.data_root)();
        if (st.loaded)() {
            reload(st);
        }
    });
    use_future(move || async move {
        if crate::ui::capture_window::job().is_some() {
            return;
        }
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            if !*st.loaded.peek() || st.schedules.peek().is_empty() {
                continue;
            }
            // From disk: another window may have started it already.
            let now = Local::now();
            let grace = chrono::Duration::seconds(GRACE_SECONDS);
            let due: Vec<Uuid> = load_schedules(&root_of(st))
                .iter()
                .filter(|s| s.is_due(now, grace) && !st.schedules_running.peek().contains(&s.id))
                .map(|s| s.id)
                .collect();
            for id in due {
                run_schedule(st, id);
            }
        }
    });
}

fn run_schedule(mut st: WorkbenchState, id: Uuid) {
    if st.schedules_running.peek().contains(&id) {
        return;
    }
    edit_schedule(st, id, |s| s.last_started = Some(Utc::now()));
    let Some(schedule) = st.schedules.peek().iter().find(|s| s.id == id).cloned() else { return };
    let Some(p) = prepare(st, &schedule.settings).filter(|p| p.planned > 0) else {
        edit_schedule(st, id, |s| s.enabled = false);
        st.notify(format!("“{}” was turned off: its collection or requests are gone", schedule.name), ToastLevel::Error);
        return;
    };
    st.schedules_running.write().push(id);
    let root = root_of(st);
    spawn_forever(async move {
        let source = RunSource::Schedule { id, name: schedule.name.clone() };
        let retries = schedule.monitor.as_ref().map_or(0, |m| m.retries);
        let done = execute(st, p, schedule.settings.clone(), source, retries).await;
        st.schedules_running.with_mut(|r| r.retain(|x| *x != id));
        if root != root_of(st) {
            return;
        }
        reload(st);
        match done {
            Ok((_, _, _, record, saved)) => {
                if let Err(e) = saved {
                    st.notify(format!("“{}” ran but its result could not be saved: {e}", schedule.name), ToastLevel::Warn);
                }
                super::monitors::after_run(st, &schedule, &record);
                announce(st, &record);
            }
            Err(e) => st.notify(format!("“{}” could not run: {e}", schedule.name), ToastLevel::Error),
        }
    });
}

/// "Today, 12:34 PM".
pub fn upcoming(at: Option<DateTime<Local>>) -> String {
    let Some(at) = at else { return "Paused".into() };
    let days = (at.date_naive() - Local::now().date_naive()).num_days();
    let time = at.format("%-I:%M %p");
    match days {
        0 => format!("Today, {time}"),
        1 => format!("Tomorrow, {time}"),
        _ => format!("{}, {time}", at.format("%b %-d")),
    }
}

#[component]
pub fn FrequencyFields(frequency: Frequency, on_change: EventHandler<Frequency>) -> Element {
    let kind = match frequency {
        Frequency::Minutes { .. } => "minutes",
        Frequency::Hours { .. } => "hours",
        Frequency::Days { .. } => "days",
    };
    let every = |steps: &[u32], unit: &str| {
        steps
            .iter()
            .map(|n| SelectOption::new(n.to_string(), if *n == 1 { format!("Every {unit}") } else { format!("Every {n} {unit}s") }))
            .collect::<Vec<_>>()
    };
    rsx! {
        div { class: "schedule-frequency",
            SelectMenu {
                class: "runner-select".to_string(),
                aria_label: "Repeat".to_string(),
                value: kind.to_string(),
                on_change: move |v: String| on_change.call(match v.as_str() {
                    "minutes" => Frequency::Minutes { every: 5 },
                    "hours" => Frequency::Hours { every: 1 },
                    _ => Frequency::Days { days: Vec::new(), time: NaiveTime::from_hms_opt(9, 0, 0).unwrap_or_default() },
                }),
                options: vec![
                    SelectOption::new("minutes", "Minute timer"),
                    SelectOption::new("hours", "Hour timer"),
                    SelectOption::new("days", "Day of the week"),
                ],
            }
            match frequency {
                Frequency::Minutes { every: n } => rsx! {
                    SelectMenu {
                        class: "runner-select".to_string(),
                        aria_label: "Interval".to_string(),
                        value: n.to_string(),
                        on_change: move |v: String| on_change.call(Frequency::Minutes { every: v.parse().unwrap_or(5) }),
                        options: every(&[1, 5, 10, 15, 30], "minute"),
                    }
                },
                Frequency::Hours { every: n } => rsx! {
                    SelectMenu {
                        class: "runner-select".to_string(),
                        aria_label: "Interval".to_string(),
                        value: n.to_string(),
                        on_change: move |v: String| on_change.call(Frequency::Hours { every: v.parse().unwrap_or(1) }),
                        options: every(&[1, 2, 3, 4, 6, 12], "hour"),
                    }
                },
                Frequency::Days { days, time } => rsx! {
                    div { class: "schedule-days", role: "group", aria_label: "Days",
                        for (i, label) in DAY_NAMES.into_iter().enumerate() {
                            {
                                let i = i as u8;
                                // None chosen means every day.
                                let on = days.is_empty() || days.contains(&i);
                                let days = days.clone();
                                rsx! {
                                    button {
                                        key: "{label}",
                                        r#type: "button",
                                        class: if on { "schedule-day on" } else { "schedule-day" },
                                        aria_pressed: if on { "true" } else { "false" },
                                        onclick: move |_| {
                                            let mut picked: Vec<u8> = if days.is_empty() { (0..7).collect() } else { days.clone() };
                                            if picked.contains(&i) { picked.retain(|d| *d != i) } else { picked.push(i) }
                                            if picked.is_empty() {
                                                return;
                                            }
                                            picked.sort_unstable();
                                            on_change.call(Frequency::Days { days: if picked.len() == 7 { Vec::new() } else { picked }, time });
                                        },
                                        "{label}"
                                    }
                                }
                            }
                        }
                    }
                    input {
                        r#type: "time",
                        aria_label: "Time",
                        value: time.format("%H:%M").to_string(),
                        oninput: move |evt: Event<FormData>| {
                            if let Ok(time) = NaiveTime::parse_from_str(&evt.value(), "%H:%M") {
                                on_change.call(Frequency::Days { days: days.clone(), time });
                            }
                        },
                    }
                },
            }
        }
    }
}

#[component]
pub fn SchedulesPage(st: WorkbenchState) -> Element {
    let schedules: Vec<Schedule> = st.schedules.read().iter().filter(|s| s.monitor.is_none()).cloned().collect();
    rsx! {
        div { class: "item-page runs-page",
            div { class: "item-page-head",
                span { class: "item-page-name", "Scheduled runs" }
                button {
                    class: "btn btn-ghost",
                    onclick: move |_| {
                        let col = super::var_edit::target_collection(st).or_else(|| st.collections.peek().first().map(|c| c.id));
                        if let Some(id) = col {
                            let mut st = st;
                            st.runner_schedule_first.set(true);
                            open_runner(st, RunSettings { environment_id: *st.active_env_id.peek(), ..RunSettings::new(id) });
                        }
                    },
                    ActionIcon { name: "add", size: 13 }
                    "New schedule"
                }
            }
            div { class: "runs-body",
                p { class: "hint", "Schedules run on this computer while PutMan is open. A run that falls due while PutMan is closed is skipped." }
                ScheduleTable { st, schedules, with_collection: true }
            }
        }
    }
}

#[component]
fn ScheduleTable(st: WorkbenchState, schedules: Vec<Schedule>, with_collection: bool) -> Element {
    if schedules.is_empty() {
        return rsx! {
            div { class: "side-empty",
                p { "No scheduled runs yet. Open the Collection Runner and choose Schedule." }
            }
        };
    }
    let now = Local::now();
    let cols = st.collections.read();
    let envs = st.environments.read();
    let runs = st.runs.read();
    let running = (st.schedules_running)();
    rsx! {
        table { class: "runs-table",
            thead {
                tr {
                    th { "Upcoming run" }
                    th { "Schedule" }
                    if with_collection {
                        th { "Collection" }
                    }
                    th { "Environment" }
                    th { "Owner" }
                    th { "Last run" }
                    th { "" }
                }
            }
            tbody {
                for s in schedules {
                    {
                        let id = s.id;
                        let col = cols.iter().find(|c| c.id == s.settings.collection_id).map_or("Deleted collection", |c| c.name.as_str());
                        let env = envs.iter().find(|e| Some(e.id) == s.settings.environment_id).map_or("No environment", |e| e.name.as_str());
                        let last = runs.iter().find(|r| r.schedule_id() == Some(id));
                        let busy = running.contains(&id);
                        let next = upcoming(s.next_run(now));
                        rsx! {
                            tr { key: "{id}", onclick: move |_| open_page(st, id),
                                td { if busy { "Running now" } else { "{next}" } }
                                td {
                                    div { class: "runs-name", "{s.name}" }
                                    div { class: "hint", "{s.frequency.describe()}" }
                                }
                                if with_collection {
                                    td { "{col}" }
                                }
                                td { "{env}" }
                                td { "{s.owner}" }
                                td {
                                    if let Some(r) = last {
                                        Verdict { record: r.clone() }
                                    } else {
                                        span { class: "hint", "Not run yet" }
                                    }
                                }
                                td { class: "runs-actions", onclick: move |evt| evt.stop_propagation(),
                                    button { class: "btn btn-ghost", onclick: move |_| open_page(st, id), "View" }
                                    ScheduleActions { st, id, enabled: s.enabled, busy }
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
pub fn ScheduleActions(st: WorkbenchState, id: Uuid, enabled: bool, busy: bool) -> Element {
    let mut confirm = use_signal(|| false);
    rsx! {
        button {
            class: "btn-icon",
            title: "Run now",
            aria_label: "Run now",
            disabled: busy,
            onclick: move |_| run_schedule(st, id),
            ActionIcon { name: "play", size: 13 }
        }
        button {
            class: "btn btn-ghost",
            onclick: move |_| edit_schedule(st, id, |s| {
                s.enabled = !s.enabled;
                // Turned on again: count from now, not from the last run.
                s.last_started = Some(Utc::now());
            }),
            if enabled { "Pause" } else { "Resume" }
        }
        button {
            class: if confirm() { "btn btn-ghost danger" } else { "btn-icon" },
            title: "Delete schedule",
            aria_label: "Delete schedule",
            onblur: move |_| confirm.set(false),
            onclick: move |_| {
                if confirm() {
                    let mut st = st;
                    st.close_page(id);
                    change_schedules(st, |list| list.retain(|s| s.id != id));
                } else {
                    confirm.set(true);
                }
            },
            if confirm() { "Delete?" } else { ActionIcon { name: "delete", size: 13 } }
        }
    }
}

#[component]
fn Verdict(record: RunRecord) -> Element {
    let (class, text) = if record.stopped.is_some() {
        ("run-verdict stopped", "Stopped".to_string())
    } else if record.is_ok() {
        ("run-verdict ok", "Passed".to_string())
    } else {
        ("run-verdict fail", format!("{} failed", record.failed_requests))
    };
    rsx! { span { class, title: "{when(record.started_at)}", "{text}" } }
}

/// One schedule: its settings, how its runs went, and the report of the picked run.
#[component]
pub fn SchedulePage(st: WorkbenchState, id: Uuid, on_event: EventHandler<SidebarEvent>) -> Element {
    let mut picked = use_signal(|| None::<Uuid>);
    let mut only = use_signal(|| "all".to_string());
    let mut editing = use_signal(|| false);
    let schedules = st.schedules.read();
    let Some(s) = schedules.iter().find(|s| s.id == id) else { return rsx! {} };
    let all: Vec<RunRecord> = st.runs.read().iter().filter(|r| r.schedule_id() == Some(id)).cloned().collect();
    let health = match all.first() {
        None => ("run-verdict", "Not run yet"),
        Some(r) if r.is_ok() => ("run-verdict ok", "Healthy"),
        Some(_) => ("run-verdict fail", "Failing"),
    };
    let shown: Vec<RunRecord> = all
        .iter()
        .filter(|r| match only().as_str() {
            "passed" => r.is_ok(),
            "failed" => !r.is_ok(),
            _ => true,
        })
        .take(40)
        .cloned()
        .collect();
    let current = picked().filter(|p| shown.iter().any(|r| r.id == *p)).or_else(|| shown.first().map(|r| r.id));
    let slowest = shown.iter().map(|r| r.avg_ms).max().unwrap_or(0).max(1);
    let col_id = s.settings.collection_id;
    let col = st.collections.read().iter().find(|c| c.id == col_id).map_or("Deleted collection".to_string(), |c| c.name.clone());
    let busy = (st.schedules_running)().contains(&id);
    let settings = s.settings.clone();
    let env = settings.environment_id.map(|e| e.to_string()).unwrap_or_default();

    rsx! {
        div { class: "item-page runs-page",
            div { class: "item-page-head",
                span { class: "item-page-name", "{s.name}" }
                span { class: health.0, "{health.1}" }
                button { class: "btn btn-ghost", aria_pressed: if editing() { "true" } else { "false" }, onclick: move |_| editing.toggle(),
                    ActionIcon { name: "edit", size: 13 }
                    if editing() { "Done" } else { "Edit" }
                }
                ScheduleActions { st, id, enabled: s.enabled, busy }
            }
            div { class: "runs-body",
                p { class: "runs-sub",
                    button { class: "link-btn", onclick: move |_| open_runs(st, col_id), "{col}" }
                    span { "{s.frequency.describe()}" }
                    span { "Next: {upcoming(s.next_run(Local::now()))}" }
                    span { "Owner: {s.owner}" }
                    if s.monitor.is_some() {
                        button { class: "link-btn", onclick: move |_| super::items::open_tool(st, super::items::Tool::Monitors), "View monitors" }
                    } else {
                        button { class: "link-btn", onclick: move |_| open_page(st, SCHEDULES_PAGE), "View schedules" }
                    }
                }
                if editing() {
                    div { class: "schedule-edit",
                        label { class: "runner-field",
                            span { class: "hint", "Schedule name" }
                            input {
                                r#type: "text",
                                value: "{s.name}",
                                oninput: move |evt: Event<FormData>| edit_schedule(st, id, |s| s.name = evt.value()),
                            }
                        }
                        div { class: "runner-field",
                            span { class: "hint", "Frequency" }
                            FrequencyFields {
                                frequency: s.frequency.clone(),
                                on_change: move |f: Frequency| edit_schedule(st, id, |s| {
                                    s.frequency = f;
                                    s.last_started = Some(Utc::now());
                                }),
                            }
                        }
                        div { class: "runner-field",
                            span { class: "hint", "Environment" }
                            SelectMenu {
                                class: "runner-select".to_string(),
                                aria_label: "Environment".to_string(),
                                value: env,
                                on_change: move |v: String| edit_schedule(st, id, |s| s.settings.environment_id = Uuid::parse_str(&v).ok()),
                                options: std::iter::once(SelectOption::new("", "No environment"))
                                    .chain(st.environments.read().iter().map(|e| SelectOption::new(e.id.to_string(), e.name.clone())))
                                    .collect::<Vec<_>>(),
                            }
                        }
                        p { class: "hint", "{settings.iterations} iteration(s), {settings.delay_ms} ms delay. To change the requests, create a new schedule from the runner." }
                        super::monitors::MonitorEdit { id }
                    }
                }
                if s.monitor.is_some() {
                    super::monitors::MonitorSummary { id, on_pick: move |run| picked.set(Some(run)) }
                }
                div { class: "runs-filters",
                    SelectMenu {
                        aria_label: "Results".to_string(),
                        value: only(),
                        on_change: move |v: String| only.set(v),
                        options: vec![
                            SelectOption::new("all", "All results"),
                            SelectOption::new("passed", "Passed"),
                            SelectOption::new("failed", "Failed"),
                        ],
                    }
                    span { class: "hint", "{shown.len()} run(s)" }
                }
                if shown.is_empty() {
                    div { class: "side-empty", p { "No runs to show." } }
                } else {
                    div { class: "run-chart", role: "group", aria_label: "Average response time per run",
                        for r in shown.iter().rev() {
                            {
                                let rid = r.id;
                                let height = 8 + r.avg_ms * 72 / slowest;
                                let mut class = String::from(if r.is_ok() { "run-bar ok" } else { "run-bar fail" });
                                if current == Some(rid) {
                                    class.push_str(" picked");
                                }
                                let time = r.started_at.with_timezone(&Local).format("%-I:%M %p");
                                rsx! {
                                    button {
                                        key: "{rid}",
                                        class: "{class}",
                                        title: "{when(r.started_at)}: {r.avg_ms} ms on average, {r.failed_requests} failed",
                                        onclick: move |_| picked.set(Some(rid)),
                                        span { class: "run-bar-ms", style: "height: {height}px;" }
                                        span { class: "run-bar-state" }
                                        span { class: "run-bar-time", "{time}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(run) = current {
                RunReportView { key: "{run}", st, id: run, on_event }
            }
        }
    }
}

// ---------------------------------------------------------------- History

/// Page of one past run.
#[component]
pub fn RunPage(st: WorkbenchState, id: Uuid, on_event: EventHandler<SidebarEvent>) -> Element {
    let runs = st.runs.read();
    let Some(r) = runs.iter().find(|r| r.id == id).cloned() else { return rsx! {} };
    let col = r.settings.collection_id;
    let again = r.settings.clone();
    let edit = r.settings.clone();
    rsx! {
        div { class: "item-page runs-page",
            div { class: "item-page-head",
                span { class: "item-page-name", "{r.collection_name} - Run results" }
                button {
                    class: "btn btn-ghost",
                    title: "Run again with the same settings",
                    disabled: (st.runner_running)(),
                    onclick: move |_| {
                        open_runner(st, again.clone());
                        start(st, again.clone());
                    },
                    ActionIcon { name: "refresh", size: 13 }
                    "Run again"
                }
                button { class: "btn btn-ghost", onclick: move |_| open_runner(st, edit.clone()),
                    ActionIcon { name: "add", size: 13 }
                    "New run"
                }
            }
            div { class: "runs-body runs-sub-only",
                p { class: "runs-sub",
                    span { "Ran {when(r.started_at)}" }
                    button { class: "link-btn", onclick: move |_| open_runs(st, col), "View all runs" }
                }
            }
            RunReportView { st, id, on_event }
        }
    }
}

#[component]
fn RunReportView(st: WorkbenchState, id: Uuid, on_event: EventHandler<SidebarEvent>) -> Element {
    let report = use_resource(use_reactive!(|(id,)| async move {
        let root = root_of(st);
        tokio::task::spawn_blocking(move || run_history::load_report(&root, id)).await.map_err(|e| e.to_string())?
    }));
    let Some(record) = st.runs.read().iter().find(|r| r.id == id).cloned() else { return rsx! {} };
    let col = record.settings.collection_id;
    let settings = record.settings.clone();
    let shown = match &*report.read() {
        None => rsx! { crate::ui::loading::SkeletonBars { n: 5 } },
        Some(Err(e)) => rsx! { div { class: "runner-detail-error", role: "alert", "The report could not be read: {e}" } },
        Some(Ok(report)) => rsx! {
            RunnerResultsView {
                collection_name: record.collection_name.clone(),
                report: report.clone(),
                record: Some(record.clone()),
                on_retry_failed: Some(EventHandler::new(move |ids: Vec<Uuid>| {
                    let again = RunSettings { request_ids: ids, ..settings.clone() };
                    open_runner(st, again.clone());
                    start(st, again);
                })),
                on_open_request: Some(EventHandler::new(move |rid: Uuid| {
                    on_event.call(SidebarEvent::new(SidebarAction::SelectRequest, Some(rid), Some(col)));
                })),
            }
        },
    };
    rsx! { div { class: "run-report", {shown} } }
}

/// Runs tab of a collection page.
#[component]
pub fn RunsTab(st: WorkbenchState, collection_id: Uuid) -> Element {
    let mut scheduled = use_signal(|| false);
    let schedules: Vec<Schedule> =
        st.schedules.read().iter().filter(|s| s.settings.collection_id == collection_id).cloned().collect();
    rsx! {
        div { class: "col-editor-section",
            div { class: "segmented runs-kind", role: "tablist",
                button {
                    role: "tab",
                    class: if scheduled() { "segment" } else { "segment active" },
                    aria_selected: if scheduled() { "false" } else { "true" },
                    onclick: move |_| scheduled.set(false),
                    "Functional"
                }
                button {
                    role: "tab",
                    class: if scheduled() { "segment active" } else { "segment" },
                    aria_selected: if scheduled() { "true" } else { "false" },
                    onclick: move |_| scheduled.set(true),
                    "Scheduled"
                }
            }
            if scheduled() {
                p { class: "hint", "Schedules run on this computer while PutMan is open." }
                ScheduleTable { st, schedules, with_collection: false }
            } else {
                RunList { st, collection_id }
            }
        }
    }
}

#[component]
fn RunList(st: WorkbenchState, collection_id: Uuid) -> Element {
    let mut state = use_signal(|| "any".to_string());
    let mut source = use_signal(|| "any".to_string());
    let mut environment = use_signal(|| "any".to_string());
    let mut picked = use_signal(Vec::<Uuid>::new);
    let mut comparing = use_signal(|| None::<(Uuid, Uuid)>);

    let all: Vec<RunRecord> =
        st.runs.read().iter().filter(|r| r.settings.collection_id == collection_id).cloned().collect();
    let mut env_names: Vec<String> = all.iter().map(|r| r.environment_name.clone()).filter(|n| !n.is_empty()).collect();
    env_names.sort();
    env_names.dedup();
    let shown: Vec<RunRecord> = all
        .iter()
        .filter(|r| match state().as_str() {
            "passed" => r.is_ok(),
            "failed" => r.failed_requests > 0,
            "stopped" => r.stopped.is_some(),
            _ => true,
        })
        .filter(|r| source() == "any" || r.source.label() == source())
        .filter(|r| environment() == "any" || r.environment_name == environment().strip_prefix('=').unwrap_or_default())
        .cloned()
        .collect();
    let chosen: Vec<Uuid> = picked().into_iter().filter(|id| shown.iter().any(|r| r.id == *id)).collect();
    let filtered = shown.len() != all.len();

    if let Some((a, b)) = comparing() {
        return rsx! { CompareRuns { st, a, b, on_back: move |_| comparing.set(None) } };
    }
    if all.is_empty() {
        return rsx! {
            div { class: "side-empty", p { "No runs yet. Results show up here after you run this collection." } }
        };
    }
    rsx! {
        p { class: "hint", "Runs of this collection on this computer. The latest 100 are kept." }
        div { class: "runs-filters",
            SelectMenu {
                aria_label: "Run status".to_string(),
                value: state(),
                on_change: move |v: String| state.set(v),
                options: vec![
                    SelectOption::new("any", "Run status"),
                    SelectOption::new("passed", "Passed"),
                    SelectOption::new("failed", "Failed"),
                    SelectOption::new("stopped", "Stopped"),
                ],
            }
            SelectMenu {
                aria_label: "Source".to_string(),
                value: source(),
                on_change: move |v: String| source.set(v),
                options: vec![
                    SelectOption::new("any", "Source"),
                    SelectOption::new("Runner", "Runner"),
                    SelectOption::new("Schedule", "Schedule"),
                ],
            }
            SelectMenu {
                aria_label: "Environment".to_string(),
                value: environment(),
                on_change: move |v: String| environment.set(v),
                options: [SelectOption::new("any", "Environment"), SelectOption::new("=", "No environment")]
                    .into_iter()
                    .chain(env_names.iter().map(|n| SelectOption::new(format!("={n}"), n.clone())))
                    .collect::<Vec<_>>(),
            }
            if filtered {
                button {
                    class: "link-btn",
                    onclick: move |_| {
                        state.set("any".into());
                        source.set("any".into());
                        environment.set("any".into());
                    },
                    "Clear filters"
                }
            }
            if !chosen.is_empty() {
                span { class: "runs-picked", "{chosen.len()} selected" }
                button {
                    class: "btn btn-ghost",
                    disabled: chosen.len() != 2,
                    title: if chosen.len() == 2 { "Compare the two runs" } else { "Select two runs to compare them" },
                    onclick: {
                        // The list is newest first; the older one goes on the left.
                        let order: Vec<Uuid> = shown.iter().rev().map(|r| r.id).filter(|id| chosen.contains(id)).collect();
                        move |_| {
                            if let [a, b] = order[..] {
                                comparing.set(Some((a, b)));
                            }
                        }
                    },
                    ActionIcon { name: "diff", size: 13 }
                    "Compare"
                }
                button {
                    class: "btn btn-ghost",
                    onclick: {
                        let chosen = chosen.clone();
                        move |_| {
                            if let Err(e) = run_history::delete(&root_of(st), &chosen) {
                                st.notify(format!("Could not delete the runs: {e}"), ToastLevel::Error);
                            }
                            picked.set(Vec::new());
                            reload(st);
                        }
                    },
                    ActionIcon { name: "delete", size: 13 }
                    "Delete"
                }
            }
        }
        table { class: "runs-table",
            thead {
                tr {
                    th { class: "runs-check", "" }
                    th { "Start time" }
                    th { "Source" }
                    th { "Environment" }
                    th { class: "num", "Iterations" }
                    th { class: "num", "Duration" }
                    th { class: "num", "All tests" }
                    th { class: "num", "Passed" }
                    th { class: "num", "Failed" }
                    th { class: "num", "Skipped" }
                    th { "" }
                }
            }
            tbody {
                for r in shown {
                    {
                        let id = r.id;
                        let on = chosen.contains(&id);
                        let source_title = match &r.source {
                            RunSource::Schedule { name, .. } => name.clone(),
                            RunSource::Runner => String::new(),
                        };
                        let env = if r.environment_name.is_empty() { "None" } else { r.environment_name.as_str() };
                        rsx! {
                            tr { key: "{id}", class: if on { "picked" } else { "" }, onclick: move |_| open_page(st, id),
                                td { class: "runs-check", onclick: move |evt| evt.stop_propagation(),
                                    input {
                                        r#type: "checkbox",
                                        checked: on,
                                        aria_label: "Select run",
                                        onchange: move |evt: Event<FormData>| {
                                            let on = evt.checked();
                                            picked.with_mut(|p| {
                                                p.retain(|x| *x != id);
                                                if on {
                                                    p.push(id);
                                                }
                                            });
                                        },
                                    }
                                }
                                td {
                                    "{when(r.started_at)}"
                                    if r.errors > 0 {
                                        span { class: "runs-warn", title: "{r.errors} request(s) had an error", ActionIcon { name: "warn", size: 12 } }
                                    }
                                    if let Some(reason) = &r.stopped {
                                        span { class: "run-verdict stopped", title: "{reason}", "Stopped" }
                                    }
                                }
                                td { title: "{source_title}", "{r.source.label()}" }
                                td { "{env}" }
                                td { class: "num", "{r.settings.iterations}" }
                                td { class: "num", "{duration(r.duration_ms)}" }
                                td { class: "num", "{r.tests}" }
                                td { class: "num", "{r.tests_passed}" }
                                td { class: if r.tests_failed() > 0 { "num bad" } else { "num" }, "{r.tests_failed()}" }
                                td { class: "num", "{r.skipped}" }
                                td { class: "runs-actions",
                                    button { class: "btn-icon", title: "View report", aria_label: "View report", ActionIcon { name: "chart-bar", size: 13 } }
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
fn CompareRuns(st: WorkbenchState, a: Uuid, b: Uuid, on_back: EventHandler<()>) -> Element {
    let mut changed_only = use_signal(|| false);
    let rows = use_resource(use_reactive!(|(a, b)| async move {
        let root = root_of(st);
        tokio::task::spawn_blocking(move || {
            Ok::<_, String>(run_history::compare(&run_history::load_report(&root, a)?, &run_history::load_report(&root, b)?))
        })
        .await
        .map_err(|e| e.to_string())?
    }));
    let runs = st.runs.read();
    let find = |id: Uuid| runs.iter().find(|r| r.id == id).cloned();
    let (Some(old), Some(new)) = (find(a), find(b)) else { return rsx! {} };
    let cell = |t: &Option<Tally>| match t {
        None => "—".to_string(),
        Some(t) => {
            let status = t.status.map_or("Error".to_string(), |s| s.to_string());
            let tests = if t.tests > 0 { format!(", {}/{} tests", t.tests_passed, t.tests) } else { String::new() };
            format!("{status}, {} ms{tests}", t.avg_ms)
        }
    };
    let faster = |c: &RunChange| match (&c.before, &c.after) {
        (Some(b), Some(a)) => format!("{:+} ms", a.avg_ms as i64 - b.avg_ms as i64),
        _ => String::new(),
    };
    rsx! {
        div { class: "runs-filters",
            button { class: "btn btn-ghost", onclick: move |_| on_back.call(()),
                ActionIcon { name: "arrow-left", size: 13 }
                "All runs"
            }
            label { class: "runs-toggle",
                input { r#type: "checkbox", checked: changed_only(), onchange: move |evt: Event<FormData>| changed_only.set(evt.checked()) }
                "Only what changed"
            }
        }
        match &*rows.read() {
            None => rsx! { crate::ui::loading::SkeletonBars { n: 5 } },
            Some(Err(e)) => rsx! { div { class: "runner-detail-error", role: "alert", "The reports could not be read: {e}" } },
            Some(Ok(rows)) => rsx! {
                table { class: "runs-table compare",
                    thead {
                        tr {
                            th { "Request" }
                            th { "{when(old.started_at)}" }
                            th { "{when(new.started_at)}" }
                            th { class: "num", "Time" }
                            th { "Change" }
                        }
                    }
                    tbody {
                        tr { class: "runs-total",
                            td { "Whole run" }
                            td { "{old.failed_requests} of {old.requests} failed, {duration(old.duration_ms)}" }
                            td { "{new.failed_requests} of {new.requests} failed, {duration(new.duration_ms)}" }
                            td { class: "num", "{new.duration_ms as i64 - old.duration_ms as i64:+} ms" }
                            td { "" }
                        }
                        for c in rows.iter().filter(|c| !changed_only() || !c.verdict().is_empty()) {
                            {
                                let verdict = c.verdict();
                                let class = match verdict {
                                    "Now failing" | "Still failing" => "run-verdict fail",
                                    "Fixed" => "run-verdict ok",
                                    "" => "",
                                    _ => "run-verdict stopped",
                                };
                                rsx! {
                                    tr { key: "{c.request_id}",
                                        td {
                                            span { class: "method-badge method-{c.method.to_lowercase()}", "{c.method}" }
                                            " {c.name}"
                                        }
                                        td { "{cell(&c.before)}" }
                                        td { "{cell(&c.after)}" }
                                        td { class: "num", "{faster(c)}" }
                                        td { span { class, "{verdict}" } }
                                    }
                                }
                            }
                        }
                    }
                }
            },
        }
    }
}
