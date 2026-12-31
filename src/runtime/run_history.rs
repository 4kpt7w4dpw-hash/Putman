//! Past collection runs: a short list in `runs.json`, and each full report in `runs/<id>.json`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::runner::RunnerReport;
use crate::core::schedule::write_atomic;
use crate::core::RunSettings;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunSource {
    Runner,
    Schedule { id: Uuid, name: String },
}

impl RunSource {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Runner => "Runner",
            Self::Schedule { .. } => "Schedule",
        }
    }
}

/// One finished run, without its results.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: Uuid,
    pub collection_name: String,
    #[serde(default)]
    pub environment_name: String,
    pub source: RunSource,
    pub started_at: DateTime<Utc>,
    /// Wall-clock time, delays included.
    pub duration_ms: u64,
    pub requests: usize,
    pub tests: usize,
    pub tests_passed: usize,
    /// Requests without a response, or whose script failed.
    pub errors: usize,
    pub failed_requests: usize,
    /// Planned requests a stopped run did not reach.
    #[serde(default)]
    pub skipped: usize,
    pub avg_ms: u64,
    #[serde(default)]
    pub stopped: Option<String>,
    pub settings: RunSettings,
}

impl RunRecord {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        report: &RunnerReport,
        settings: RunSettings,
        source: RunSource,
        collection_name: String,
        environment_name: String,
        started_at: DateTime<Utc>,
        planned: usize,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            collection_name,
            environment_name,
            source,
            started_at,
            duration_ms: (Utc::now() - started_at).num_milliseconds().max(0) as u64,
            requests: report.results.len(),
            tests: report.total_assertions(),
            tests_passed: report.passed_assertions(),
            errors: report.results.iter().filter(|r| r.error.is_some()).count(),
            failed_requests: report.failed_count(),
            // Requests repeated by a script can make a run longer than planned.
            skipped: if report.stopped.is_some() { planned.saturating_sub(report.results.len()) } else { 0 },
            avg_ms: report.avg_duration_ms() as u64,
            stopped: report.stopped.clone(),
            settings,
        }
    }

    pub fn tests_failed(&self) -> usize {
        self.tests - self.tests_passed.min(self.tests)
    }

    pub fn is_ok(&self) -> bool {
        self.failed_requests == 0 && self.stopped.is_none()
    }

    pub fn schedule_id(&self) -> Option<Uuid> {
        match self.source {
            RunSource::Schedule { id, .. } => Some(id),
            RunSource::Runner => None,
        }
    }
}

const INDEX: &str = "runs.json";
/// Kept per collection: a schedule that runs every minute must not push out the others.
const RUNS_PER_COLLECTION: usize = 100;

/// A manual run and a scheduled one can end at the same moment.
static LOCK: Mutex<()> = Mutex::new(());

fn report_path(root: &Path, id: Uuid) -> PathBuf {
    root.join("runs").join(format!("{id}.json"))
}

/// Newest first.
pub fn list(root: &Path) -> Vec<RunRecord> {
    std::fs::read_to_string(root.join(INDEX)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn load_report(root: &Path, id: Uuid) -> Result<RunnerReport, String> {
    let text = std::fs::read_to_string(report_path(root, id)).map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

fn save_index(root: &Path, runs: &[RunRecord]) -> Result<(), String> {
    write_atomic(&root.join(INDEX), &serde_json::to_string(runs).map_err(|e| e.to_string())?)
}

pub fn save(root: &Path, record: RunRecord, report: &RunnerReport) -> Result<(), String> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut report = report.clone();
    for r in &mut report.results {
        // Session cookies have no place in a file that is kept.
        for (name, value) in &mut r.response_headers {
            if name.eq_ignore_ascii_case("set-cookie") {
                *value = "(hidden)".into();
            }
        }
    }
    std::fs::create_dir_all(root.join("runs")).map_err(|e| e.to_string())?;
    write_atomic(&report_path(root, record.id), &serde_json::to_string(&report).map_err(|e| e.to_string())?)?;

    let mut runs = list(root);
    let collection = record.settings.collection_id;
    runs.insert(0, record);
    let mut seen = 0;
    let mut dropped = Vec::new();
    runs.retain(|r| {
        if r.settings.collection_id != collection {
            return true;
        }
        seen += 1;
        if seen > RUNS_PER_COLLECTION {
            dropped.push(r.id);
        }
        seen <= RUNS_PER_COLLECTION
    });
    save_index(root, &runs)?;
    for id in dropped {
        let _ = std::fs::remove_file(report_path(root, id));
    }
    Ok(())
}

pub fn delete(root: &Path, ids: &[Uuid]) -> Result<(), String> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut runs = list(root);
    runs.retain(|r| !ids.contains(&r.id));
    save_index(root, &runs)?;
    for id in ids {
        let _ = std::fs::remove_file(report_path(root, *id));
    }
    Ok(())
}

/// How one request did in two runs.
#[derive(Clone, Debug, PartialEq)]
pub struct RunChange {
    pub request_id: Uuid,
    pub name: String,
    pub method: String,
    pub before: Option<Tally>,
    pub after: Option<Tally>,
}

/// Results of one request over all iterations of a run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tally {
    pub runs: usize,
    pub failed: usize,
    pub status: Option<u16>,
    pub avg_ms: u64,
    pub tests: usize,
    pub tests_passed: usize,
}

impl RunChange {
    /// Short verdict; empty when nothing changed.
    pub fn verdict(&self) -> &'static str {
        match (&self.before, &self.after) {
            (None, _) => "Only in the newer run",
            (_, None) => "Only in the older run",
            (Some(b), Some(a)) if b.failed == 0 && a.failed > 0 => "Now failing",
            (Some(b), Some(a)) if b.failed > 0 && a.failed == 0 => "Fixed",
            (Some(b), Some(a)) if a.failed > 0 && b.failed > 0 => "Still failing",
            (Some(b), Some(a)) if b.status != a.status => "Status changed",
            _ => "",
        }
    }
}

fn tally(report: &RunnerReport) -> Vec<(Uuid, String, String, Tally)> {
    let mut out: Vec<(Uuid, String, String, Tally, Vec<u64>)> = Vec::new();
    for r in &report.results {
        let at = out.iter().position(|x| x.0 == r.request_id).unwrap_or_else(|| {
            out.push((r.request_id, r.name.clone(), r.method.clone(), Tally::default(), Vec::new()));
            out.len() - 1
        });
        let (_, _, _, t, times) = &mut out[at];
        t.runs += 1;
        t.failed += usize::from(!r.passed);
        t.status = r.status;
        t.tests += r.test_results.len();
        t.tests_passed += r.test_results.iter().filter(|x| x.passed).count();
        times.extend(r.elapsed_ms.map(|ms| ms as u64));
    }
    out.into_iter()
        .map(|(id, name, method, t, times)| {
            let avg_ms = times.iter().sum::<u64>() / times.len().max(1) as u64;
            (id, name, method, Tally { avg_ms, ..t })
        })
        .collect()
}

/// `before` and `after` side by side, in the order of the newer run.
pub fn compare(before: &RunnerReport, after: &RunnerReport) -> Vec<RunChange> {
    let mut old = tally(before);
    let mut out: Vec<RunChange> = tally(after)
        .into_iter()
        .map(|(request_id, name, method, t)| {
            let before = old.iter().position(|o| o.0 == request_id).map(|i| old.remove(i).3);
            RunChange { request_id, name, method, before, after: Some(t) }
        })
        .collect();
    out.extend(old.into_iter().map(|(request_id, name, method, t)| RunChange {
        request_id,
        name,
        method,
        before: Some(t),
        after: None,
    }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::RunnerItemResult;

    fn result(error: Option<&str>) -> RunnerItemResult {
        RunnerItemResult {
            request_id: Uuid::new_v4(),
            name: "Login".into(),
            folder_path: String::new(),
            method: "POST".into(),
            url: "http://localhost/login".into(),
            status: Some(200),
            elapsed_ms: Some(12),
            passed: error.is_none(),
            error: error.map(Into::into),
            test_results: Vec::new(),
            response_headers: vec![("Set-Cookie".into(), "sid=top-secret".into())],
            response_preview: "{}".into(),
            request_body: "password=top-secret".into(),
            iteration: 1,
        }
    }

    fn record(report: &RunnerReport, collection: Uuid) -> RunRecord {
        RunRecord::new(report, RunSettings::new(collection), RunSource::Runner, "C".into(), String::new(), Utc::now(), 5)
    }

    #[test]
    fn compare_pairs_requests_by_id() {
        let (good, bad) = (result(None), result(Some("refused")));
        let same = |r: &RunnerItemResult, passed| RunnerItemResult { passed, ..r.clone() };
        let gone = result(None);
        let report = |results| RunnerReport { results, ..Default::default() };
        let changes = compare(
            &report(vec![good.clone(), bad.clone(), gone]),
            &report(vec![same(&bad, true), same(&good, false), same(&good, true), result(None)]),
        );
        let verdicts: Vec<_> = changes.iter().map(RunChange::verdict).collect();
        assert_eq!(verdicts, ["Fixed", "Now failing", "Only in the newer run", "Only in the older run"]);
        assert_eq!(changes[1].after.as_ref().map(|t| (t.runs, t.failed)), Some((2, 1)));
    }

    #[test]
    fn runs_are_kept_without_secrets_and_capped() {
        let root = std::env::temp_dir().join(format!("putman-runs-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let report = RunnerReport {
            results: vec![result(None), result(Some("refused"))],
            stopped: Some("Cancelled by user".into()),
            ..Default::default()
        };
        let (busy, quiet) = (Uuid::new_v4(), Uuid::new_v4());
        let first = record(&report, quiet);
        assert_eq!((first.requests, first.errors, first.failed_requests, first.skipped), (2, 1, 1, 3));
        assert!(!first.is_ok());
        save(&root, first.clone(), &report).unwrap();

        let text = std::fs::read_to_string(report_path(&root, first.id)).unwrap();
        assert!(!text.contains("top-secret"));
        assert_eq!(load_report(&root, first.id).unwrap().results.len(), 2);

        let mut oldest = None;
        for _ in 0..=RUNS_PER_COLLECTION {
            let r = record(&report, busy);
            oldest.get_or_insert(r.id);
            save(&root, r, &report).unwrap();
        }
        let runs = list(&root);
        assert_eq!(runs.len(), RUNS_PER_COLLECTION + 1);
        assert!(runs.iter().any(|r| r.id == first.id));
        assert!(load_report(&root, oldest.unwrap()).is_err());

        delete(&root, &[first.id]).unwrap();
        assert!(list(&root).iter().all(|r| r.id != first.id));
        assert!(load_report(&root, first.id).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
