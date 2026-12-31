//! Line chart with a readout for the point under the mouse.

use dioxus::prelude::*;

const W: f64 = 640.0;
const H: f64 = 160.0;

#[derive(Clone, PartialEq)]
pub struct Series {
    pub label: String,
    /// Colour class: "c1" to "c4", with " dash" for a run to compare with.
    pub class: &'static str,
    pub values: Vec<f64>,
}

impl Series {
    pub fn new(label: impl Into<String>, class: &'static str, values: Vec<f64>) -> Self {
        Self { label: label.into(), class, values }
    }
}

fn number(v: f64) -> String {
    if v.fract().abs() < 0.05 || v >= 100.0 { format!("{v:.0}") } else { format!("{v:.1}") }
}

#[component]
pub fn LineChart(title: String, #[props(default)] unit: String, series: Vec<Series>, labels: Vec<String>) -> Element {
    let mut at = use_signal(|| None::<usize>);
    let count = series.iter().map(|s| s.values.len()).max().unwrap_or(0).max(labels.len());
    if count == 0 {
        return rsx! {};
    }
    let top = series.iter().flat_map(|s| &s.values).copied().fold(0.0_f64, f64::max).max(1.0);
    let step = W / (count.max(2) - 1) as f64;
    let line = |values: &[f64]| -> String {
        let points: Vec<(f64, f64)> = values.iter().enumerate().map(|(i, v)| (i as f64 * step, H - v / top * (H - 8.0))).collect();
        // A single value is drawn as a level line, or there would be nothing to see.
        let points = if let [(_, y)] = points[..] { vec![(0.0, y), (W, y)] } else { points };
        points.iter().map(|(x, y)| format!("{x:.1},{y:.1}")).collect::<Vec<_>>().join(" ")
    };
    let shown = at().filter(|i| *i < count);
    let summary = series.iter().map(|s| format!("{}, highest {}{unit}", s.label, number(s.values.iter().copied().fold(0.0, f64::max)))).collect::<Vec<_>>().join("; ");
    rsx! {
        figure { class: "chart",
            figcaption { class: "ws-row wrap",
                strong { "{title}" }
                for s in series.iter() {
                    span { key: "{s.label}", class: "chart-key {s.class}",
                        "{s.label}"
                        if let Some(v) = shown.and_then(|i| s.values.get(i)) { b { " {number(*v)}{unit}" } }
                    }
                }
                span { class: "hint ws-push", {shown.and_then(|i| labels.get(i)).cloned().unwrap_or_else(|| format!("top {}{unit}", number(top)))} }
            }
            svg {
                view_box: "0 0 {W} {H}",
                preserve_aspect_ratio: "none",
                role: "img",
                "aria-label": "{title}: {summary}",
                onmouseleave: move |_| at.set(None),
                for share in [0.25, 0.5, 0.75] { line { key: "{share}", class: "chart-grid", x1: "0", x2: "{W}", y1: "{H * share}", y2: "{H * share}" } }
                for s in series.iter() { polyline { key: "{s.label}", class: "chart-line {s.class}", points: line(&s.values) } }
                if let Some(i) = shown { line { class: "chart-at", x1: "{i as f64 * step}", x2: "{i as f64 * step}", y1: "0", y2: "{H}" } }
                for i in 0..count {
                    rect { key: "{i}", class: "chart-hit", x: "{(i as f64 - 0.5) * step}", y: "0", width: "{step}", height: "{H}", onmouseenter: move |_| at.set(Some(i)) }
                }
            }
        }
    }
}
