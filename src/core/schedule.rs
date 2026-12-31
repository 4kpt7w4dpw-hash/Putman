//! How a collection run is set up, and runs that repeat on a schedule.
//!
//! Schedules live in `schedules.json` of the workspace folder. PutMan itself starts them, so a run
//! that falls due while the app is closed is skipped.

use std::path::Path;

use chrono::{DateTime, Datelike, Duration, Local, NaiveTime, TimeZone, Utc, Weekday};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Format of an iteration data file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DataFormat {
    /// Decided by the content.
    #[default]
    Auto,
    Csv,
    Json,
}

impl DataFormat {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Csv, Self::Json];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Detect automatically",
            Self::Csv => "text/csv",
            Self::Json => "application/json",
        }
    }

    pub fn from_label(label: &str) -> Self {
        Self::ALL.into_iter().find(|f| f.label() == label).unwrap_or_default()
    }
}

fn one() -> usize {
    1
}

/// Everything needed to start the same run again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSettings {
    pub collection_id: Uuid,
    /// In execution order; empty means every request.
    #[serde(default)]
    pub request_ids: Vec<Uuid>,
    #[serde(default)]
    pub environment_id: Option<Uuid>,
    #[serde(default = "one")]
    pub iterations: usize,
    #[serde(default)]
    pub delay_ms: u64,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub data_file: String,
    #[serde(default)]
    pub data_format: DataFormat,
    #[serde(default)]
    pub stop_on_error: bool,
    #[serde(default)]
    pub persist_vars: bool,
}

impl RunSettings {
    pub fn new(collection_id: Uuid) -> Self {
        Self {
            collection_id,
            request_ids: Vec::new(),
            environment_id: None,
            iterations: 1,
            delay_ms: 0,
            timeout_ms: None,
            data_file: String::new(),
            data_format: DataFormat::Auto,
            stop_on_error: false,
            persist_vars: false,
        }
    }
}

/// When a schedule runs, in local time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Frequency {
    /// Every `every` minutes, counted from midnight.
    Minutes { every: u32 },
    /// Every `every` hours, counted from midnight.
    Hours { every: u32 },
    /// At `time` on `days` (0 = Monday); no days means every day.
    Days { days: Vec<u8>, time: NaiveTime },
}

pub const DAY_NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

impl Frequency {
    pub fn describe(&self) -> String {
        match self {
            Self::Minutes { every: 1 } => "Runs every minute".into(),
            Self::Minutes { every } => format!("Runs every {every} minutes"),
            Self::Hours { every: 1 } => "Runs every hour".into(),
            Self::Hours { every } => format!("Runs every {every} hours"),
            Self::Days { days, time } => {
                let at = time.format("%-I:%M %p");
                let mut days: Vec<u8> = days.iter().copied().filter(|d| *d < 7).collect();
                days.sort_unstable();
                days.dedup();
                match days.as_slice() {
                    [] | [0, 1, 2, 3, 4, 5, 6] => format!("Runs every day at {at}"),
                    [0, 1, 2, 3, 4] => format!("Runs every weekday at {at}"),
                    some => {
                        let names: Vec<_> = some.iter().map(|d| DAY_NAMES[*d as usize]).collect();
                        format!("Runs on {} at {at}", names.join(", "))
                    }
                }
            }
        }
    }

    /// First time strictly after `after`.
    pub fn next_after<Tz: TimeZone>(&self, after: DateTime<Tz>) -> Option<DateTime<Tz>> {
        let tz = after.timezone();
        let local = after.naive_local();
        let day = local.date();
        let step = match self {
            Self::Minutes { every } => i64::from((*every).clamp(1, 24 * 60)),
            Self::Hours { every } => i64::from((*every).clamp(1, 24)) * 60,
            Self::Days { days, time } => {
                return (0..=8)
                    .filter_map(|n| day.checked_add_signed(Duration::days(n)))
                    .filter(|d| days.is_empty() || days.contains(&weekday_index(d.weekday())))
                    // A time skipped by daylight saving does not exist that day.
                    .filter_map(|d| tz.from_local_datetime(&d.and_time(*time)).earliest())
                    .find(|t| *t > after);
            }
        };
        let midnight = day.and_time(NaiveTime::MIN);
        let tomorrow = midnight + Duration::days(1);
        let passed = (local - midnight).num_minutes() / step;
        // The count restarts at midnight, so the times are the same every day.
        (1..=3)
            .map(|n| (midnight + Duration::minutes((passed + n) * step)).min(tomorrow))
            .filter_map(|t| tz.from_local_datetime(&t).earliest())
            .find(|t| *t > after)
    }
}

fn weekday_index(d: Weekday) -> u8 {
    d.num_days_from_monday() as u8
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub id: Uuid,
    pub name: String,
    /// Who set it up.
    #[serde(default)]
    pub owner: String,
    pub settings: RunSettings,
    pub frequency: Frequency,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    /// When it last started, or was last turned on: the next run is counted from here.
    #[serde(default)]
    pub last_started: Option<DateTime<Utc>>,
    /// Set when someone is told about failures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<Monitor>,
}

/// What a monitor does beyond running on time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Monitor {
    /// Extra attempts before a check counts as failed.
    pub retries: u8,
    /// Failed checks in a row before an alert.
    pub alert_after: u32,
    /// A check whose average response is slower than this counts as failed.
    pub slow_ms: Option<u64>,
    /// Integrations that get the alert; empty means every one that wants it.
    pub alert_to: Vec<Uuid>,
}

impl Default for Monitor {
    fn default() -> Self {
        Self { retries: 0, alert_after: 1, slow_ms: None, alert_to: Vec::new() }
    }
}

impl Monitor {
    pub fn is_slow(&self, avg_ms: u64) -> bool {
        self.slow_ms.is_some_and(|limit| avg_ms > limit)
    }
}

fn yes() -> bool {
    true
}

impl Schedule {
    pub fn next_run(&self, now: DateTime<Local>) -> Option<DateTime<Local>> {
        self.enabled.then(|| self.frequency.next_after(now)).flatten()
    }

    /// A run fell due in the last `grace`. Anything older was missed while the app was closed.
    pub fn is_due(&self, now: DateTime<Local>, grace: Duration) -> bool {
        if !self.enabled {
            return false;
        }
        let from = self.last_started.unwrap_or(self.created_at).with_timezone(&Local).max(now - grace);
        self.frequency.next_after(from).is_some_and(|t| t <= now)
    }
}

const FILE: &str = "schedules.json";

pub fn load_schedules(root: &Path) -> Vec<Schedule> {
    std::fs::read_to_string(root.join(FILE)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save_schedules(root: &Path, schedules: &[Schedule]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(schedules).map_err(|e| e.to_string())?;
    write_atomic(&root.join(FILE), &json)
}

/// Writes next to the file first, so a crash never leaves half of it.
pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, path)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        format!("{s}Z").parse().unwrap()
    }

    fn next(f: &Frequency, from: &str) -> String {
        f.next_after(at(from)).unwrap().format("%Y-%m-%dT%H:%M:%S").to_string()
    }

    #[test]
    fn minutes_and_hours_follow_the_clock() {
        let m = Frequency::Minutes { every: 15 };
        assert_eq!(next(&m, "2026-03-04T10:07:30"), "2026-03-04T10:15:00");
        assert_eq!(next(&m, "2026-03-04T10:15:00"), "2026-03-04T10:30:00");
        assert_eq!(next(&m, "2026-03-04T23:50:00"), "2026-03-05T00:00:00");
        assert_eq!(next(&Frequency::Hours { every: 5 }, "2026-03-04T20:30:00"), "2026-03-05T00:00:00");
        assert_eq!(next(&Frequency::Hours { every: 24 }, "2026-03-04T20:30:00"), "2026-03-05T00:00:00");
    }

    #[test]
    fn days_pick_the_next_chosen_day() {
        // 2026-03-04 is a Wednesday.
        let f = Frequency::Days { days: vec![0, 2], time: NaiveTime::from_hms_opt(9, 30, 0).unwrap() };
        assert_eq!(next(&f, "2026-03-04T09:00:00"), "2026-03-04T09:30:00");
        assert_eq!(next(&f, "2026-03-04T09:30:00"), "2026-03-09T09:30:00");
        let daily = Frequency::Days { days: vec![], time: NaiveTime::from_hms_opt(9, 30, 0).unwrap() };
        assert_eq!(next(&daily, "2026-03-04T10:00:00"), "2026-03-05T09:30:00");
        assert_eq!(f.describe(), "Runs on Mon, Wed at 9:30 AM");
    }

    #[test]
    fn a_missed_run_is_not_made_up_later() {
        let now = Local.with_ymd_and_hms(2026, 3, 4, 10, 0, 20).unwrap();
        let mut s = Schedule {
            id: Uuid::new_v4(),
            name: "A".into(),
            owner: String::new(),
            settings: RunSettings::new(Uuid::new_v4()),
            frequency: Frequency::Hours { every: 1 },
            enabled: true,
            created_at: at("2026-01-01T00:00:00"),
            last_started: None,
            monitor: None,
        };
        assert!(s.is_due(now, Duration::minutes(2)));
        assert!(!s.is_due(now + Duration::minutes(10), Duration::minutes(2)));
        s.last_started = Some(now.with_timezone(&Utc));
        assert!(!s.is_due(now, Duration::minutes(2)));
        s.last_started = None;
        s.enabled = false;
        assert!(!s.is_due(now, Duration::minutes(2)));
        assert_eq!(s.next_run(now), None);
    }
}
