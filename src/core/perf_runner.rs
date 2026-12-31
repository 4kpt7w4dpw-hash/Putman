//! Minimal performance runner: N concurrent VUs hitting a collection for a duration.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::core::{AppSettings, Collection, CookieJar, RequestDraft, VariableContext};
use crate::core::schedule::DataFormat;
use crate::runtime::{load_data_rows, ordered_requests};

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PerfReport {
    pub vus: u32,
    pub duration_secs: u64,
    pub total_requests: u64,
    pub errors: u64,
    pub latency_sum_ms: u64,
    pub latency_max_ms: u64,
    pub latency_min_ms: u64,
    #[serde(default)]
    pub p50_latency_ms: u64,
    #[serde(default)]
    pub p95_latency_ms: u64,
    #[serde(default)]
    pub p99_latency_ms: u64,
    #[serde(default)]
    pub status_2xx: u64,
    #[serde(default)]
    pub status_3xx: u64,
    #[serde(default)]
    pub status_4xx: u64,
    #[serde(default)]
    pub status_5xx: u64,
    /// One entry per second of the run.
    #[serde(default)]
    pub points: Vec<PerfPoint>,
    #[serde(default)]
    pub requests: Vec<PerfRequest>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PerfPoint {
    pub second: u64,
    pub vus: u32,
    pub requests: u64,
    pub errors: u64,
    pub avg_ms: f64,
    pub p95_ms: u64,
    /// Processor and memory use of PutMan, where the system reports them.
    #[serde(default)]
    pub cpu: Option<f32>,
    #[serde(default)]
    pub memory_mb: Option<f32>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PerfRequest {
    pub name: String,
    pub requests: u64,
    pub errors: u64,
    pub avg_ms: f64,
    pub p95_ms: u64,
    pub max_ms: u64,
    /// Most frequent problem, for example "HTTP 500".
    #[serde(default)]
    pub problem: String,
}

/// How the number of virtual users changes during a run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoadProfile {
    #[default]
    Fixed,
    RampUp,
    Spike,
    Peak,
}

impl LoadProfile {
    pub const ALL: [Self; 4] = [Self::Fixed, Self::RampUp, Self::Spike, Self::Peak];

    pub fn key(self) -> &'static str {
        ["fixed", "ramp_up", "spike", "peak"][self as usize]
    }

    pub fn label(self) -> &'static str {
        ["Fixed", "Ramp up", "Spike", "Peak"][self as usize]
    }

    pub fn hint(self) -> &'static str {
        [
            "All virtual users from the start to the end.",
            "Starts with one user and reaches all of them halfway through.",
            "A quarter of the users, with a short jump to all of them in the middle.",
            "Rises slowly to all users, holds, and falls again.",
        ][self as usize]
    }

    /// Users that are active at `at`, from 0.0 (start) to 1.0 (end).
    pub fn users(self, all: u32, at: f64) -> u32 {
        let share = match self {
            Self::Fixed => 1.0,
            Self::RampUp => at * 2.0,
            Self::Spike => if (0.4..0.6).contains(&at) { 1.0 } else { 0.25 },
            Self::Peak if at < 0.4 => 0.25 + 0.75 * at / 0.4,
            Self::Peak if at < 0.6 => 1.0,
            Self::Peak => 1.0 - 0.75 * (at - 0.6) / 0.4,
        };
        ((f64::from(all) * share).round() as u32).clamp(1, all.max(1))
    }
}

/// A limit the run must keep.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PerfCheck {
    /// "avg", "p95", "p99", "errors" (percent) or "rps".
    pub metric: String,
    pub limit: f64,
}

impl PerfCheck {
    pub const METRICS: [(&'static str, &'static str); 5] = [
        ("avg", "Average response time (ms) at most"),
        ("p95", "95th percentile (ms) at most"),
        ("p99", "99th percentile (ms) at most"),
        ("errors", "Error rate (%) at most"),
        ("rps", "Requests per second at least"),
    ];

    pub fn value(&self, r: &PerfReport) -> f64 {
        match self.metric.as_str() {
            "p95" => r.p95_latency_ms as f64,
            "p99" => r.p99_latency_ms as f64,
            "errors" => r.error_rate(),
            "rps" => r.rps(),
            _ => r.avg_latency_ms(),
        }
    }

    pub fn passes(&self, r: &PerfReport) -> bool {
        let v = self.value(r);
        if self.metric == "rps" { v >= self.limit } else { v <= self.limit }
    }
}

/// What a performance run does.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PerfPlan {
    /// Only this request instead of the whole collection.
    pub request_id: Option<uuid::Uuid>,
    pub vus: u32,
    pub secs: u64,
    pub profile: LoadProfile,
    /// Dataset or data file; every virtual user takes its own row.
    pub data: String,
    pub checks: Vec<PerfCheck>,
}

impl Default for PerfPlan {
    fn default() -> Self {
        Self { request_id: None, vus: 5, secs: 30, profile: LoadProfile::Fixed, data: String::new(), checks: Vec::new() }
    }
}

fn percentile_sorted(sorted: &[u64], pct: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() * pct).saturating_sub(1) / 100).min(sorted.len() - 1);
    sorted[idx]
}

impl PerfReport {
    pub fn avg_latency_ms(&self) -> f64 {
        if self.total_requests == 0 {
            0.0
        } else {
            self.latency_sum_ms as f64 / self.total_requests as f64
        }
    }

    pub fn rps(&self) -> f64 {
        let dur = self.duration_secs.max(1);
        (self.total_requests as f64 / dur as f64 * 100.0).round() / 100.0
    }

    pub fn error_rate(&self) -> f64 {
        if self.total_requests == 0 {
            0.0
        } else {
            ((self.errors as f64 / self.total_requests as f64) * 10000.0).round() / 100.0
        }
    }
}

/// One answered request.
#[derive(Clone, Copy)]
struct Sample {
    at_ms: u32,
    ms: u32,
    status: u16,
    failed: bool,
    request: u16,
}

/// Results so far. The page reads it while the run goes on.
#[derive(Default)]
pub struct PerfProgress {
    samples: Mutex<Vec<Sample>>,
    machine: Mutex<Vec<(u64, f32, f32)>>,
}

impl PerfProgress {
    pub fn report(&self, plan: &PerfPlan, names: &[String], elapsed: Duration) -> PerfReport {
        let samples = self.samples.lock().map(|s| s.clone()).unwrap_or_default();
        let machine = self.machine.lock().map(|s| s.clone()).unwrap_or_default();
        let sorted = |it: &mut dyn Iterator<Item = &Sample>| {
            let mut all: Vec<u64> = it.map(|s| u64::from(s.ms)).collect();
            all.sort_unstable();
            all
        };
        let avg = |all: &[u64]| if all.is_empty() { 0.0 } else { all.iter().sum::<u64>() as f64 / all.len() as f64 };
        let count = |range: std::ops::Range<u16>| samples.iter().filter(|s| range.contains(&s.status)).count() as u64;
        let secs = elapsed.as_secs().clamp(1, plan.secs.max(1));
        let mut by_second: Vec<Vec<&Sample>> = vec![Vec::new(); secs as usize];
        for s in &samples {
            by_second[(s.at_ms as usize / 1000).min(secs as usize - 1)].push(s);
        }
        let points = by_second
            .iter()
            .enumerate()
            .map(|(i, list)| {
                let ms = sorted(&mut list.iter().copied());
                let used = machine.iter().find(|m| m.0 == i as u64);
                PerfPoint {
                    second: i as u64,
                    vus: plan.profile.users(plan.vus, i as f64 / plan.secs.max(1) as f64),
                    requests: ms.len() as u64,
                    errors: list.iter().filter(|s| s.failed).count() as u64,
                    avg_ms: avg(&ms),
                    p95_ms: percentile_sorted(&ms, 95),
                    cpu: used.map(|m| m.1),
                    memory_mb: used.map(|m| m.2),
                }
            })
            .collect();
        let requests = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let mine: Vec<&Sample> = samples.iter().filter(|s| usize::from(s.request) == i).collect();
                let ms = sorted(&mut mine.iter().copied());
                let mut problems = std::collections::BTreeMap::new();
                for s in mine.iter().filter(|s| s.failed) {
                    *problems.entry(s.status).or_insert(0) += 1;
                }
                let worst = problems.iter().max_by_key(|p| p.1).map(|p| *p.0);
                PerfRequest {
                    name: name.clone(),
                    requests: ms.len() as u64,
                    errors: problems.values().sum(),
                    avg_ms: avg(&ms),
                    p95_ms: percentile_sorted(&ms, 95),
                    max_ms: ms.last().copied().unwrap_or(0),
                    problem: match worst {
                        None => String::new(),
                        Some(0) => "No response".into(),
                        Some(s) => format!("HTTP {s}"),
                    },
                }
            })
            .collect();
        let ms = sorted(&mut samples.iter());
        PerfReport {
            vus: plan.vus,
            duration_secs: secs,
            total_requests: ms.len() as u64,
            errors: samples.iter().filter(|s| s.failed).count() as u64,
            latency_sum_ms: ms.iter().sum(),
            latency_max_ms: ms.last().copied().unwrap_or(0),
            latency_min_ms: ms.first().copied().unwrap_or(0),
            p50_latency_ms: percentile_sorted(&ms, 50),
            p95_latency_ms: percentile_sorted(&ms, 95),
            p99_latency_ms: percentile_sorted(&ms, 99),
            status_2xx: count(200..300),
            status_3xx: count(300..400),
            status_4xx: count(400..500),
            status_5xx: count(500..600),
            points,
            requests,
        }
    }
}

/// Requests a plan sends, in order.
pub fn perf_requests(collection: &Collection, plan: &PerfPlan) -> Vec<RequestDraft> {
    ordered_requests(collection).into_iter().filter(|r| plan.request_id.is_none_or(|id| r.id == id)).collect()
}

/// Processor share in percent and memory in megabytes of this process.
fn machine_use() -> Option<(f32, f32)> {
    if cfg!(windows) {
        return None;
    }
    let out = std::process::Command::new("ps").args(["-o", "%cpu=,rss=", "-p", &std::process::id().to_string()]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).replace(',', ".");
    let mut parts = text.split_whitespace();
    Some((parts.next()?.parse().ok()?, parts.next()?.parse::<f32>().ok()? / 1024.0))
}

/// Runs a plan. Blocks until it is over or `cancel` is set.
pub fn run_plan(
    collection: &Collection,
    ctx: &VariableContext,
    plan: &PerfPlan,
    settings: &AppSettings,
    root: &Path,
    cancel: &Arc<AtomicBool>,
    progress: &PerfProgress,
) -> Result<PerfReport, String> {
    let reqs = perf_requests(collection, plan);
    if reqs.is_empty() || plan.vus == 0 {
        return Err("There is no request to send".into());
    }
    let format = if plan.data.to_lowercase().ends_with(".json") { DataFormat::Json } else { DataFormat::Csv };
    let rows = load_data_rows(&plan.data, format, Some(root))?;
    if rows.is_empty() {
        return Err("The data has no rows".into());
    }
    let names: Vec<String> = reqs.iter().map(|r| r.name.clone()).collect();
    let (started, length) = (Instant::now(), Duration::from_secs(plan.secs.max(1)));
    let over = || started.elapsed() >= length || cancel.load(Ordering::Relaxed);
    let only = std::slice::from_ref(collection);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !over() {
                if let (Some((cpu, mem)), Ok(mut all)) = (machine_use(), progress.machine.lock()) {
                    let second = started.elapsed().as_secs();
                    all.push((second, cpu, mem));
                }
                for _ in 0..10 {
                    if !over() {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        });
        for user in 0..plan.vus {
            let (reqs, rows, over) = (&reqs, &rows, &over);
            scope.spawn(move || {
                let mut jar = CookieJar::default();
                let mut vars = ctx.clone();
                let mut i = 0usize;
                while !over() {
                    // Users beyond the profile wait for their turn.
                    if user >= plan.profile.users(plan.vus, started.elapsed().as_secs_f64() / length.as_secs_f64()) {
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    let index = i % reqs.len();
                    if index == 0 {
                        // Every round takes the next row; users never share one at the same time.
                        let row = (user as usize + i / reqs.len() * plan.vus as usize) % rows.len();
                        vars = ctx.clone();
                        vars.local.extend(rows[row].clone());
                    }
                    i += 1;
                    let at = Instant::now();
                    let view = crate::runtime::flow::send_saved(only, reqs[index].id, &mut vars, &mut jar, settings, root, cancel.clone());
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let status = view.as_ref().map_or(0, |v| v.status);
                    let failed = view.map_or(true, |v| v.error.is_some() || v.status == 0 || v.status >= 400);
                    let ms = at.elapsed().as_millis() as u32;
                    if let Ok(mut all) = progress.samples.lock() {
                        all.push(Sample { at_ms: started.elapsed().as_millis() as u32, ms, status, failed, request: index as u16 });
                    }
                }
            });
        }
    });
    Ok(progress.report(plan, &names, started.elapsed()))
}

/// Runs the whole collection with a fixed number of users.
pub fn run_performance(collection: &Collection, ctx: &VariableContext, vus: u32, duration: Duration, workspace_root: Option<&Path>) -> PerfReport {
    let plan = PerfPlan { vus, secs: duration.as_secs().max(1), ..Default::default() };
    let root = workspace_root.unwrap_or(Path::new(""));
    run_plan(collection, ctx, &plan, &AppSettings::default(), root, &Arc::default(), &PerfProgress::default())
        .unwrap_or(PerfReport { vus, duration_secs: duration.as_secs(), ..Default::default() })
}

// ------------------------------------------------------------------ Past runs

const FILE: &str = "performance-runs.json";
const KEEP: usize = 40;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PerfRun {
    pub id: uuid::Uuid,
    pub at: chrono::DateTime<chrono::Utc>,
    pub collection_id: uuid::Uuid,
    /// Collection, or the single request that was tested.
    pub target: String,
    pub plan: PerfPlan,
    pub report: PerfReport,
}

pub fn load_runs(root: &Path) -> Vec<PerfRun> {
    std::fs::read_to_string(root.join(FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Keeps a run, newest first. Returns all of them.
pub fn save_run(root: &Path, run: PerfRun) -> Result<Vec<PerfRun>, String> {
    let mut all = load_runs(root);
    all.insert(0, run);
    all.truncate(KEEP);
    write_runs(root, &all)?;
    Ok(all)
}

pub fn write_runs(root: &Path, all: &[PerfRun]) -> Result<(), String> {
    let text = serde_json::to_string(all).map_err(|e| e.to_string())?;
    crate::core::schedule::write_atomic(&root.join(FILE), &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{CollectionItem, HttpMethod};

    #[test]
    fn empty_collection_noop() {
        let col = Collection::new("empty");
        let r = run_performance(&col, &VariableContext::default(), 2, Duration::from_millis(50), None);
        assert_eq!(r.total_requests, 0);
    }

    #[test]
    fn a_run_reports_every_second_and_request() {
        let mut col = Collection::new("perf");
        let mut d = RequestDraft { name: "nope".into(), method: HttpMethod::Get, url: "http://127.0.0.1:1/nope".into(), ..Default::default() };
        d.settings.timeout_ms = 200;
        col.items.push(CollectionItem::Request(d));
        let r = run_performance(&col, &VariableContext::default(), 2, Duration::from_secs(1), None);
        assert!(r.total_requests > 0);
        assert_eq!(r.errors, r.total_requests);
        assert_eq!(r.points.len(), 1);
        assert_eq!((r.requests[0].requests, r.requests[0].problem.as_str()), (r.total_requests, "No response"));
        assert!(!PerfCheck { metric: "errors".into(), limit: 1.0 }.passes(&r));
        assert!(PerfCheck { metric: "rps".into(), limit: 1.0 }.passes(&r));
    }

    #[test]
    fn profiles_reach_all_users_and_never_none() {
        for p in LoadProfile::ALL {
            let users: Vec<u32> = (0..=100).map(|i| p.users(20, f64::from(i) / 100.0)).collect();
            assert_eq!(users.iter().max(), Some(&20), "{p:?}");
            assert!(users.iter().all(|u| *u >= 1), "{p:?}");
        }
        assert_eq!(LoadProfile::Spike.users(20, 0.1), 5);
    }
}
