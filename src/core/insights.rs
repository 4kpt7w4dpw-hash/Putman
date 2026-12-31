//! Numbers about the calls PutMan made: per endpoint, per service, and over time.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub at: DateTime<Utc>,
    pub method: String,
    pub host: String,
    pub path: String,
    pub status: Option<u16>,
    pub ms: Option<u64>,
    /// "History", "Runner" or "Monitor".
    pub source: &'static str,
    pub collection: Option<Uuid>,
    pub request: Uuid,
}

impl Call {
    pub fn is_error(&self) -> bool {
        self.status.is_none_or(|s| s >= 400)
    }
}

/// Host and path of an address, with ids replaced: `/users/42` and `/users/43` are one endpoint.
pub fn endpoint_of(url: &str) -> Option<(String, String)> {
    let url = if url.contains("://") { url.to_string() } else { format!("http://{url}") };
    let u = url::Url::parse(&url).ok()?;
    let host = match u.port() {
        Some(p) => format!("{}:{p}", u.host_str()?),
        None => u.host_str()?.to_string(),
    };
    let path: Vec<&str> = u.path().split('/').map(|s| if is_id(s) { "{id}" } else { s }).collect();
    Some((host, path.join("/")))
}

fn is_id(s: &str) -> bool {
    let digits = s.chars().filter(char::is_ascii_digit).count();
    !s.is_empty() && (digits == s.len() || Uuid::parse_str(s).is_ok() || (s.len() >= 16 && digits >= 4 && s.chars().all(|c| c.is_ascii_alphanumeric())))
}

/// Value below which `p` percent of the sorted numbers lie.
pub fn percentile(sorted: &[u64], p: usize) -> u64 {
    match sorted.len() {
        0 => 0,
        n => sorted[(n * p).div_ceil(100).clamp(1, n) - 1],
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub calls: usize,
    pub errors: usize,
    pub p50: u64,
    pub p95: u64,
    pub last: Option<DateTime<Utc>>,
}

impl Stats {
    pub fn of<'a>(calls: impl IntoIterator<Item = &'a Call>) -> Self {
        let mut out = Self::default();
        let mut times = Vec::new();
        for c in calls {
            out.calls += 1;
            out.errors += usize::from(c.is_error());
            out.last = out.last.max(Some(c.at));
            times.extend(c.ms);
        }
        times.sort_unstable();
        out.p50 = percentile(&times, 50);
        out.p95 = percentile(&times, 95);
        out
    }

    /// In percent.
    pub fn error_rate(&self) -> f64 {
        if self.calls == 0 { 0.0 } else { 100.0 * self.errors as f64 / self.calls as f64 }
    }
}

pub struct Endpoint {
    pub method: String,
    pub host: String,
    pub path: String,
    pub request: Uuid,
    pub stats: Stats,
}

/// Most called first.
pub fn endpoints(calls: &[Call]) -> Vec<Endpoint> {
    let mut groups: BTreeMap<(&str, &str, &str), Vec<&Call>> = BTreeMap::new();
    for c in calls {
        groups.entry((&c.host, &c.path, &c.method)).or_default().push(c);
    }
    let mut out: Vec<Endpoint> = groups
        .into_iter()
        .map(|((host, path, method), list)| Endpoint {
            method: method.into(),
            host: host.into(),
            path: path.into(),
            request: list.iter().max_by_key(|c| c.at).map(|c| c.request).unwrap_or_default(),
            stats: Stats::of(list.iter().copied()),
        })
        .collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.stats.calls));
    out
}

/// Splits a period into equal parts, oldest first. Gives the start of each part and its numbers.
pub fn over_time(calls: &[Call], from: DateTime<Utc>, to: DateTime<Utc>, parts: usize) -> Vec<(DateTime<Utc>, Stats)> {
    let step = ((to - from) / parts.max(1) as i32).max(chrono::Duration::seconds(1));
    let mut slots: Vec<Vec<&Call>> = vec![Vec::new(); parts.max(1)];
    for c in calls.iter().filter(|c| c.at >= from && c.at <= to) {
        let i = (c.at - from).num_milliseconds() / step.num_milliseconds().max(1);
        let last = slots.len() - 1;
        slots[(i as usize).min(last)].push(c);
    }
    slots.into_iter().enumerate().map(|(i, list)| (from + step * i as i32, Stats::of(list))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(path: &str, status: Option<u16>, ms: u64) -> Call {
        let (host, path) = endpoint_of(&format!("https://api.x.com{path}")).unwrap();
        Call { at: Utc::now(), method: "GET".into(), host, path, status, ms: Some(ms), source: "History", collection: None, request: Uuid::nil() }
    }

    #[test]
    fn ids_do_not_make_new_endpoints() {
        let calls = [call("/users/1?x=2", Some(200), 10), call("/users/22", Some(500), 30), call("/users/me", None, 20)];
        let e = endpoints(&calls);
        assert_eq!((e[0].path.as_str(), e[0].stats.calls, e[0].stats.errors), ("/users/{id}", 2, 1));
        assert_eq!(e[1].stats.error_rate(), 100.0);
        assert_eq!(endpoint_of("localhost:3000/v1").unwrap(), ("localhost:3000".to_string(), "/v1".to_string()));
    }

    #[test]
    fn percentiles_and_time_slots() {
        let v: Vec<u64> = (1..=100).collect();
        assert_eq!((percentile(&v, 50), percentile(&v, 95), percentile(&[7], 95), percentile(&[], 50)), (50, 95, 7, 0));
        let now = Utc::now();
        let mut old = call("/a", Some(200), 5);
        old.at = now - chrono::Duration::hours(23);
        let mut new = call("/a", Some(200), 5);
        new.at = now;
        let slots = over_time(&[old, new], now - chrono::Duration::hours(24), now, 4);
        assert_eq!(slots.iter().map(|s| s.1.calls).collect::<Vec<_>>(), [1, 0, 0, 1]);
    }
}
