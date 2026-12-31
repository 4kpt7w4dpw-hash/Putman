use std::sync::Arc;

use dioxus::prelude::*;
use super::{SelectMenu, SelectOption};
use uuid::Uuid;

use crate::core::{
    diagnose_response, diff_bodies, DefaultResponseTab, DiagnosisFix, DiffLine, RequestDraft,
    ResponseView, SavedExample,
};
use super::json_highlight::{
    highlight_json_fragment, json_paint_range, number_lines, pretty_json, render_json_highlight_html_with_fold,
    render_json_value_html, should_highlight_json, JSON_PAINT_CAP,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum RespTab {
    Body,
    Headers,
    Cookies,
    Tests,
    Diff,
    Timeline,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BodyMode {
    Pretty,
    Raw,
    Preview,
    /// The page a script made of the body.
    Visualize,
}

#[derive(Clone, PartialEq, Eq)]
enum DiffBaseline {
    PreviousRun,
    Example(Uuid),
}

fn resp_tab_from_default(tab: DefaultResponseTab) -> (RespTab, BodyMode) {
    match tab {
        DefaultResponseTab::Pretty => (RespTab::Body, BodyMode::Pretty),
        DefaultResponseTab::Raw => (RespTab::Body, BodyMode::Raw),
        DefaultResponseTab::Headers => (RespTab::Headers, BodyMode::Pretty),
    }
}

#[derive(Default)]
struct PrettyCache {
    resp: Option<Arc<ResponseView>>,
    offset: usize,
    pretty: String,
    start: usize,
    end: usize,
    total_len: usize,
    parsed_json: Option<serde_json::Value>,
    is_json: bool,
    paged: bool,
    root_pills: Vec<String>,
    scalar_root_pairs: Vec<(String, String)>,
    html_folded: Option<String>,
    html_plain: Option<String>,
}

fn ensure_pretty_cache(
    cache_cell: &std::cell::RefCell<PrettyCache>,
    resp: &Arc<ResponseView>,
    offset: usize,
) {
    let mut cache = cache_cell.borrow_mut();
    let same_resp = cache
        .resp
        .as_ref()
        .is_some_and(|prev| Arc::ptr_eq(prev, resp));
    if same_resp && cache.offset == offset {
        return;
    }
    let (pretty, start, end, total_len, parsed_json) = pretty_body(&resp.body, offset);
    let paged = start > 0 || end < total_len;
    let is_json = parsed_json.is_some()
        || (!paged && should_highlight_json(&resp.body, &resp.headers));
    let root_pills = parsed_json
        .as_ref()
        .map(|v| crate::core::root_keys(v, 6))
        .unwrap_or_default();
    let scalar_root_pairs = match parsed_json.as_ref() {
        Some(serde_json::Value::Object(map)) => map
            .iter()
            .filter(|(_, v)| v.is_string() || v.is_number() || v.is_boolean())
            .take(5)
            .map(|(k, v)| (k.clone(), crate::core::scalar_or_compact_json(v)))
            .collect(),
        _ => Vec::new(),
    };
    cache.resp = Some(Arc::clone(resp));
    cache.offset = offset;
    cache.pretty = pretty;
    cache.start = start;
    cache.end = end;
    cache.total_len = total_len;
    cache.parsed_json = parsed_json;
    cache.is_json = is_json;
    cache.paged = paged;
    cache.root_pills = root_pills;
    cache.scalar_root_pairs = scalar_root_pairs;
    cache.html_folded = None;
    cache.html_plain = None;
}

fn cached_default_json_html(
    cache_cell: &std::cell::RefCell<PrettyCache>,
    enable_folding: bool,
) -> String {
    let mut cache = cache_cell.borrow_mut();
    if enable_folding {
        if let Some(ref html) = cache.html_folded {
            return html.clone();
        }
    } else if let Some(ref html) = cache.html_plain {
        return html.clone();
    }
    let html = if cache.paged {
        number_lines(&highlight_json_fragment(&cache.pretty))
    } else if let Some(ref val) = cache.parsed_json {
        let html = render_json_value_html(val, enable_folding);
        if enable_folding { html } else { number_lines(&html) }
    } else {
        render_json_highlight_html_with_fold(&cache.pretty, enable_folding)
    };
    if enable_folding {
        cache.html_folded = Some(html.clone());
    } else {
        cache.html_plain = Some(html.clone());
    }
    html
}

/// File name for a saved body: last URL segment, with an extension from the content type.
fn body_file_name(resp: &ResponseView) -> String {
    let content_type = resp
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.to_ascii_lowercase())
        .unwrap_or_default();
    let ext = [
        ("json", "json"),
        ("html", "html"),
        ("xml", "xml"),
        ("csv", "csv"),
        ("javascript", "js"),
    ]
    .iter()
    .find(|(needle, _)| content_type.contains(needle))
    .map_or("txt", |(_, ext)| ext);
    let path = resp.resolved_url.split(['?', '#']).next().unwrap_or_default();
    let path = path.split_once("://").map_or(path, |(_, rest)| rest);
    let stem: String = path
        .split('/')
        .skip(1)
        .filter(|s| !s.is_empty())
        .last()
        .unwrap_or("response")
        .chars()
        .map(|c| if c.is_alphanumeric() || "-_.".contains(c) { c } else { '-' })
        .collect();
    if stem.contains('.') {
        stem
    } else {
        format!("{stem}.{ext}")
    }
}

/// Ask where to save the response body, then write it.
pub async fn save_body_to_file(resp: Arc<ResponseView>) {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_file_name(body_file_name(&resp))
        .save_file()
        .await
    else {
        return;
    };
    if let Err(e) = file.write(resp.body.as_bytes()).await {
        rfd::AsyncMessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Could not save the response")
            .set_description(e.to_string())
            .show()
            .await;
    }
}

/// One earlier call of the open request, for the menu in the response head.
#[derive(Clone, PartialEq)]
pub struct PastCall {
    pub id: Uuid,
    pub when: String,
    pub address: String,
    pub status: Option<u16>,
}

/// Set while the pane shows a call from History.
#[derive(Clone, PartialEq)]
pub struct PastNote {
    pub id: Uuid,
    pub when: String,
    /// The response was not kept.
    pub missing: bool,
    pub status: Option<u16>,
    pub elapsed_ms: Option<u128>,
    pub has_current: bool,
}

#[component]
fn PastCallsMenu(calls: Vec<PastCall>, picked: Option<Uuid>, has_current: bool, on_pick: EventHandler<Option<Uuid>>) -> Element {
    let mut open = use_signal(|| false);
    if calls.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "past-calls",
            button {
                class: if open() || picked.is_some() { "btn-icon active" } else { "btn-icon" },
                title: "Earlier responses of this request",
                aria_label: "Earlier responses of this request",
                aria_haspopup: "menu",
                onclick: move |_| open.set(!open()),
                super::icons::ActionIcon { name: "history", size: 15 }
            }
            if open() {
                div { class: "tag-backdrop", onclick: move |_| open.set(false) }
                div { class: "past-menu", role: "menu",
                    if has_current {
                        button {
                            class: if picked.is_none() { "menu-item active" } else { "menu-item" },
                            role: "menuitem",
                            onclick: move |_| {
                                open.set(false);
                                on_pick.call(None);
                            },
                            "Current"
                        }
                    }
                    for call in calls {
                        button {
                            key: "{call.id}",
                            class: if picked == Some(call.id) { "menu-item active" } else { "menu-item" },
                            role: "menuitem",
                            title: "{call.address}",
                            onclick: move |_| {
                                open.set(false);
                                on_pick.call(Some(call.id));
                            },
                            span { "{call.when}" }
                            match call.status {
                                Some(s) => rsx! { span { class: "past-status {past_tone(s)}", "{s}" } },
                                None => rsx! { span { class: "past-status status-err", "No response" } },
                            }
                        }
                    }
                }
            }
        }
    }
}

fn past_tone(status: u16) -> &'static str {
    match status {
        200..=299 => "status-2xx",
        300..=399 => "status-3xx",
        400..=499 => "status-4xx",
        _ => "status-5xx",
    }
}

#[component]
pub fn ResponseViewer(
    response: Option<Arc<ResponseView>>,
    #[props(default)] prev_response: Option<Arc<ResponseView>>,
    #[props(default)] past: Option<PastNote>,
    #[props(default)] past_calls: Vec<PastCall>,
    #[props(default)] on_past_call: EventHandler<Option<Uuid>>,
    #[props(default)] examples: Vec<SavedExample>,
    #[props(default)] draft: Option<RequestDraft>,
    sending: bool,
    #[props(default)] default_tab: DefaultResponseTab,
    on_save_example: EventHandler<()>,
    #[props(default)] on_share: EventHandler<()>,
    #[props(default)] on_auto_assert: EventHandler<()>,
    #[props(default)] on_set_variable: EventHandler<(String, String)>,
    #[props(default)] on_capture_variable: EventHandler<(String, crate::core::CaptureSource, String)>,
    #[props(default)] on_apply_fix: EventHandler<DiagnosisFix>,
    #[props(default)] on_open_console: EventHandler<()>,
    #[props(default)] on_cancel: EventHandler<()>,
    #[props(default = true)] wrap_lines: bool,
) -> Element {
    let (init_tab, init_body_mode) = resp_tab_from_default(default_tab);
    let mut tab = use_signal(|| init_tab);
    let mut body_mode = use_signal(|| init_body_mode);
    let mut search_query = use_signal(String::new);
    let mut debounced_search = use_signal(String::new);
    let mut search_gen = use_signal(|| 0u64);
    let mut current_match_idx = use_signal(|| 0usize);
    let mut search_open = use_signal(|| false);
    let mut copied_body = use_signal(|| false);
    let mut copied_extract = use_signal(|| false);
    let mut har_feedback = use_signal(|| None::<String>);
    let mut bound_feedback = use_signal(|| None::<String>);
    let mut show_diagnosis = use_signal(|| false);
    let mut applied_fix_msg = use_signal(|| None::<String>);
    // A page made by a script opens by itself, once for each response.
    let mut shown_page = use_signal(|| None::<usize>);
    let page = response.as_ref().filter(|r| !r.visualizer_html.is_empty()).map(|r| Arc::as_ptr(r) as usize);
    if *shown_page.peek() != page {
        shown_page.set(page);
        if page.is_some() {
            body_mode.set(BodyMode::Visualize);
        } else if *body_mode.peek() == BodyMode::Visualize {
            body_mode.set(init_body_mode);
        }
    }
    let mut diff_baseline = use_signal(|| DiffBaseline::PreviousRun);
    let mut json_filter = use_signal(String::new);
    let mut debounced_filter = use_signal(String::new);
    let mut filter_gen = use_signal(|| 0u64);
    let mut filter_open = use_signal(|| false);
    let mut more_menu_open = use_signal(|| false);
    let mut show_quick_bind = use_signal(|| false);
    let mut all_collapsed = use_signal(|| false);
    let mut wrap = use_signal(|| wrap_lines);
    let mut enable_folding = use_signal(|| true);
    let paint_off = use_signal(|| (0usize, 0usize));
    let pretty_cache = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(PrettyCache::default())));

    let picked = past.as_ref().map(|p| p.id);
    // Without a note, what is on screen is the current response.
    let has_current = past.as_ref().map_or(response.is_some(), |p| p.has_current);

    rsx! {
        section { class: if wrap() { "response-pane lines-wrap" } else { "response-pane lines-nowrap" },
            if let Some(note) = past.as_ref().filter(|_| !sending) {
                div { class: "past-note", role: "status",
                    super::icons::ActionIcon { name: "history", size: 14 }
                    span { "From History: {note.when}" }
                    if note.has_current {
                        button { class: "link-btn", onclick: move |_| on_past_call.call(None), "Show current response" }
                    }
                }
            }
            if sending {
                div { class: "response-head",
                    span { class: "response-head-title", "Response" }
                }
                div { class: "response-sending", role: "status",
                    div { class: "sync-progress-bar" }
                    p { "Sending request…" }
                    button {
                        class: "btn btn-ghost",
                        onclick: move |_| on_cancel.call(()),
                        "Cancel"
                    }
                }
            } else if let Some(resp) = response.as_ref().filter(|r| r.status == 0 && r.error.is_some()) {
                {
                    let err = resp.error.clone().unwrap_or_default();
                    let cancelled = err == "cancelled";
                    let icon = if cancelled { "close" } else { "warn" };
                    let diag = (!cancelled)
                        .then(|| draft.as_ref().and_then(|d| diagnose_response(d, resp)))
                        .flatten();
                    rsx! {
                        div { class: "response-head",
                            span { class: "response-head-title", "Response" }
                            PastCallsMenu { calls: past_calls.clone(), picked, has_current, on_pick: on_past_call }
                        }
                        div { class: "response-failed", role: "alert",
                            super::icons::ActionIcon { name: icon, size: 36 }
                            h4 { if cancelled { "Request cancelled" } else { "Could not send request" } }
                            if !cancelled {
                                p { class: "response-failed-error", "Error: {err}" }
                            }
                            if let Some(diag) = diag {
                                ul {
                                    for h in diag.hints.iter() {
                                        li { "{h}" }
                                    }
                                }
                                div { class: "response-diagnose-fixes",
                                    for fix in diag.fixes {
                                        button {
                                            class: "btn btn-ghost",
                                            onclick: {
                                                let fix = fix.clone();
                                                move |_| on_apply_fix.call(fix.clone())
                                            },
                                            "{fix.label}"
                                        }
                                    }
                                }
                            }
                            if !cancelled {
                                button {
                                    class: "link-btn",
                                    onclick: move |_| on_open_console.call(()),
                                    "View in Console"
                                }
                            }
                        }
                    }
                }
            } else if let Some(resp) = response.as_ref() {
                {
                    let cookie_count = resp
                        .headers
                        .iter()
                        .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
                        .count();
                    let has_diff = prev_response.is_some() || !examples.is_empty();
                    let tests = if resp.test_results.is_empty() {
                        String::new()
                    } else {
                        let passed = resp.test_results.iter().filter(|t| t.passed).count();
                        format!("{passed}/{}", resp.test_results.len())
                    };
                    let count = |n: usize| if n > 0 { n.to_string() } else { String::new() };
                    let mut tab_items = vec![
                        ("Body", RespTab::Body, String::new()),
                        ("Cookies", RespTab::Cookies, count(cookie_count)),
                        ("Headers", RespTab::Headers, count(resp.headers.len())),
                        ("Test Results", RespTab::Tests, tests),
                    ];
                    // Opened from the ⋯ menu; the tab is there only while it is open.
                    if tab() == RespTab::Diff {
                        tab_items.push(("Compare", RespTab::Diff, String::new()));
                    }
                    if tab() == RespTab::Timeline {
                        tab_items.push(("Timeline", RespTab::Timeline, String::new()));
                    }
                    let failed_tests = resp.test_results.iter().any(|t| !t.passed);
                    let header_bytes = |h: &[(String, String)]| h.iter().map(|(k, v)| k.len() + v.len() + 4).sum::<usize>();
                    let sizes = [
                        ("Response headers", header_bytes(&resp.headers)),
                        ("Response body", resp.size_bytes()),
                        ("Request headers", header_bytes(&resp.sent_headers)),
                        ("Request body", resp.sent_body.as_ref().map_or(0, |b| b.len())),
                    ];
                    let total_size = sizes[0].1 + sizes[1].1;
                    let status_class = match resp.status {
                        200..=299 => "status-2xx",
                        300..=399 => "status-3xx",
                        400..=499 => "status-4xx",
                        500..=599 => "status-5xx",
                        _ => "status-err",
                    };
                    rsx! {
                        div { class: "response-head",
                            div { class: "builder-tabs response-tabs", role: "tablist",
                                for (label, t, badge) in tab_items {
                                    button {
                                        key: "{label}",
                                        role: "tab",
                                        aria_selected: if is_open_tab(tab(), t) { "true" } else { "false" },
                                        class: if is_open_tab(tab(), t) { "builder-tab active" } else { "builder-tab" },
                                        onclick: move |_| tab.set(t),
                                        "{label}"
                                        if !badge.is_empty() {
                                            span {
                                                class: if t == RespTab::Tests && failed_tests { "builder-tab-count failed" } else { "builder-tab-count" },
                                                "{badge}"
                                            }
                                        }
                                    }
                                }
                            }
                            div { class: "response-metrics",
                                PastCallsMenu { calls: past_calls.clone(), picked, has_current, on_pick: on_past_call }
                                span { class: "metric",
                                    span { class: "status-chip {status_class}", tabindex: "0", "{resp.status} {resp.status_text}" }
                                    div { class: "metric-tip", role: "tooltip",
                                        strong { "{resp.status} {resp.status_text}" }
                                        p { {status_hint(resp.status)} }
                                    }
                                }
                                span { class: "metric",
                                    span { class: "metric-value", tabindex: "0", "{format_ms(resp.elapsed_ms)}" }
                                    div { class: "metric-tip", role: "tooltip",
                                        div { class: "metric-tip-head",
                                            strong { "Response time" }
                                            strong { "{format_ms(resp.elapsed_ms)}" }
                                        }
                                        div { class: "waterfall",
                                            for (label, class, start, len, ms) in waterfall(&resp.timing) {
                                                span { key: "{label}", "{label}" }
                                                div { class: "waterfall-track",
                                                    i { class: "waterfall-bar {class}", style: "left: {start}%; width: {len}%;" }
                                                }
                                                span { class: "waterfall-ms", "{format_ms(ms)}" }
                                            }
                                        }
                                    }
                                }
                                span { class: "metric",
                                    span { class: "metric-value", tabindex: "0", "{format_bytes(total_size)}" }
                                    div { class: "metric-tip", role: "tooltip",
                                        strong { "Size" }
                                        dl {
                                            for (label, n) in sizes {
                                                dt { key: "{label}", "{label}" }
                                                dd { "{format_bytes(n)}" }
                                            }
                                        }
                                    }
                                }
                                if resp.status >= 400 || resp.error.is_some() {
                                    button {
                                        class: if show_diagnosis() { "link-btn active" } else { "link-btn" },
                                        title: "Explain this failure and suggest fixes",
                                        onclick: move |_| {
                                            applied_fix_msg.set(None);
                                            show_diagnosis.set(!show_diagnosis());
                                        },
                                        "Diagnose"
                                    }
                                }
                            div { class: "response-more-wrap",
                                button {
                                    class: if more_menu_open() { "btn-icon active" } else { "btn-icon" },
                                    aria_label: "More response actions",
                                    title: "More response actions",
                                    onclick: move |_| more_menu_open.set(!more_menu_open()),
                                    super::icons::ActionIcon { name: "more", size: 15 }
                                }
                                if more_menu_open() {
                                    super::DismissBackdrop {
                                        z_index: 900,
                                        on_dismiss: move |_| more_menu_open.set(false),
                                    }
                                    div { class: "response-more-menu",
                                        for (label, icon, t) in [
                                            ("Compare with a previous response", "diff", RespTab::Diff),
                                            ("Timeline", "timing", RespTab::Timeline),
                                        ] {
                                            if t != RespTab::Diff || has_diff {
                                                button {
                                                    key: "{label}",
                                                    class: "response-more-item",
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        more_menu_open.set(false);
                                                        tab.set(t);
                                                    },
                                                    super::icons::ActionIcon { name: icon, size: 14 }
                                                    span { "{label}" }
                                                }
                                            }
                                        }
                                        button {
                                            class: "response-more-item",
                                            r#type: "button",
                                            onclick: {
                                                let resp = resp.clone();
                                                move |_| {
                                                    more_menu_open.set(false);
                                                    spawn(save_body_to_file(resp.clone()));
                                                }
                                            },
                                            super::icons::ActionIcon { name: "save", size: 14 }
                                            span { "Save Body to File…" }
                                        }
                                        button {
                                            class: "response-more-item",
                                            r#type: "button",
                                            onclick: move |_| {
                                                more_menu_open.set(false);
                                                show_quick_bind.set(!show_quick_bind());
                                            },
                                            super::icons::ActionIcon { name: "braces", size: 14 }
                                            span { if show_quick_bind() { "✓ Hide Quick Bind Bar" } else { "Quick → {{var}} Bar" } }
                                        }
                                        if tab() == RespTab::Body && body_mode() == BodyMode::Pretty && resp.error.is_none() {
                                            if enable_folding() {
                                                button {
                                                    class: "response-more-item",
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        more_menu_open.set(false);
                                                        let next = !all_collapsed();
                                                        all_collapsed.set(next);
                                                        spawn(async move {
                                                            let script = format!(
                                                                "document.querySelectorAll('.response-body-json details.json-fold').forEach(d => d.open = {});",
                                                                !next
                                                            );
                                                            let _ = document::eval(&script).await;
                                                        });
                                                    },
                                                    if all_collapsed() {
                                                        super::icons::ActionIcon { name: "expand", size: 14 }
                                                        span { "Expand All JSON" }
                                                    } else {
                                                        super::icons::ActionIcon { name: "fold", size: 14 }
                                                        span { "Collapse All JSON" }
                                                    }
                                                }
                                            }
                                            button {
                                                class: "response-more-item",
                                                r#type: "button",
                                                onclick: move |_| {
                                                    more_menu_open.set(false);
                                                    enable_folding.set(!enable_folding());
                                                },
                                                super::icons::ActionIcon { name: "format", size: 14 }
                                                span { if enable_folding() { "Tree Folding: On" } else { "Tree Folding: Off" } }
                                            }
                                        }
                                        button {
                                            class: "response-more-item",
                                            r#type: "button",
                                            title: "Generate Tests from this response",
                                            onclick: move |_| {
                                                more_menu_open.set(false);
                                                on_auto_assert.call(());
                                            },
                                            super::icons::ActionIcon { name: "check", size: 14 }
                                            span { "Auto-generate Tests" }
                                        }
                                        button {
                                            class: "response-more-item",
                                            r#type: "button",
                                            title: "Keep this request and response as an example. The mock server answers with it too.",
                                            onclick: move |_| {
                                                more_menu_open.set(false);
                                                on_save_example.call(());
                                            },
                                            super::icons::ActionIcon { name: "save", size: 14 }
                                            span { "Save as example" }
                                        }
                                        button {
                                            class: "response-more-item",
                                            r#type: "button",
                                            title: "Make a link or a file with this response",
                                            onclick: move |_| {
                                                more_menu_open.set(false);
                                                on_share.call(());
                                            },
                                            super::icons::ActionIcon { name: "share", size: 14 }
                                            span { "Share response…" }
                                        }
                                    }
                                }
                            }
                            }
                        }
                        if let Some(err) = &resp.error {
                            p { class: "response-error-line", role: "alert", "{err}" }
                        }
                    }
                }

                if show_diagnosis() {
                    if let Some(diag) = draft.as_ref().and_then(|d| diagnose_response(d, resp)) {
                        div { class: "response-diagnose-panel",
                            div { class: "response-diagnose-head",
                                span { class: "response-diagnose-title", "{diag.summary}" }
                                button {
                                    class: "btn btn-ghost btn-sm",
                                    title: "Dismiss diagnosis",
                                    onclick: move |_| show_diagnosis.set(false),
                                    super::icons::ActionIcon { name: "close", size: 13 }
                                }
                            }
                            ul { class: "response-diagnose-hints",
                                for h in &diag.hints {
                                    li { "{h}" }
                                }
                            }
                            if !diag.fixes.is_empty() {
                                div { class: "response-diagnose-fixes",
                                    for fix in diag.fixes {
                                        {
                                            let fix_c = fix.clone();
                                            let lbl = fix.label.clone();
                                            rsx! {
                                                button {
                                                    class: "btn btn-primary btn-sm",
                                                    onclick: move |_| {
                                                        on_apply_fix.call(fix_c.clone());
                                                        applied_fix_msg.set(Some(format!("Applied: {}", lbl)));
                                                    },
                                                    "{fix.label}"
                                                }
                                            }
                                        }
                                    }
                                    if let Some(msg) = applied_fix_msg() {
                                        span { class: "response-diagnose-applied", "{msg}" }
                                    }
                                }
                            }
                        }
                    }
                }

                if tab() == RespTab::Body
                    && !(resp.body.is_empty() && resp.visualizer_html.is_empty())
                {
                    {
                        let mode = body_mode();
                        let format = body_format_label(resp);
                        rsx! {
                            div { class: "response-toolbar",
                                SelectMenu {
                                    class: if matches!(mode, BodyMode::Pretty | BodyMode::Raw) { "response-format active" } else { "response-format" },
                                    aria_label: "Body format".to_string(),
                                    value: if mode == BodyMode::Raw { "raw" } else { "pretty" },
                                    on_change: move |v: String| {
                                        tab.set(RespTab::Body);
                                        body_mode.set(if v == "raw" { BodyMode::Raw } else { BodyMode::Pretty });
                                    },
                                    options: vec![SelectOption::new("pretty", format), SelectOption::new("raw", "Raw")],
                                }
                                button {
                                    class: if mode == BodyMode::Preview { "tool-btn active" } else { "tool-btn" },
                                    onclick: move |_| {
                                        let back = mode == BodyMode::Preview;
                                        tab.set(RespTab::Body);
                                        body_mode.set(if back { BodyMode::Pretty } else { BodyMode::Preview });
                                    },
                                    super::icons::ActionIcon { name: "play", size: 13 }
                                    "Preview"
                                }
                                button {
                                    class: if mode == BodyMode::Visualize { "tool-btn active" } else { "tool-btn" },
                                    onclick: move |_| body_mode.set(if mode == BodyMode::Visualize { BodyMode::Pretty } else { BodyMode::Visualize }),
                                    super::icons::ActionIcon { name: "image", size: 13 }
                                    "Visualize"
                                }
                                span { class: "spacer" }
                                button {
                                    class: if wrap() { "btn-icon active" } else { "btn-icon" },
                                    title: "Wrap lines",
                                    aria_label: "Wrap lines",
                                    aria_pressed: if wrap() { "true" } else { "false" },
                                    onclick: move |_| wrap.set(!wrap()),
                                    super::icons::ActionIcon { name: "wrap", size: 15 }
                                }
                                span { class: "tool-sep", aria_hidden: "true" }
                                button {
                                    class: if filter_open() || !json_filter().is_empty() { "btn-icon active" } else { "btn-icon" },
                                    title: "Filter with a path, for example items[0].id",
                                    aria_label: "Filter response",
                                    onclick: move |_| {
                                        let open = filter_open() || !json_filter().is_empty();
                                        if open {
                                            json_filter.set(String::new());
                                            debounced_filter.set(String::new());
                                            filter_gen.set(filter_gen().wrapping_add(1));
                                        }
                                        filter_open.set(!open);
                                        tab.set(RespTab::Body);
                                        body_mode.set(BodyMode::Pretty);
                                    },
                                    super::icons::ActionIcon { name: "list-filter", size: 15 }
                                }
                                button {
                                    class: if search_open() { "btn-icon active" } else { "btn-icon" },
                                    title: "Find in response (⌘F)",
                                    aria_label: "Find in response",
                                    onclick: move |_| {
                                        tab.set(RespTab::Body);
                                        search_open.set(!search_open());
                                    },
                                    super::icons::ActionIcon { name: "search", size: 15 }
                                }
                                span { class: "tool-sep", aria_hidden: "true" }
                                button {
                                    class: "btn-icon",
                                    title: if copied_body() { "Copied" } else { "Copy response body" },
                                    aria_label: "Copy response body",
                                    onclick: {
                                        let body = resp.body.clone();
                                        move |_| {
                                            crate::ui::copy_to_clipboard(&body);
                                            copied_body.set(true);
                                            spawn(async move {
                                                tokio::time::sleep(std::time::Duration::from_millis(2000)).await;
                                                copied_body.set(false);
                                            });
                                        }
                                    },
                                    if copied_body() {
                                        super::icons::ActionIcon { name: "check", size: 15 }
                                    } else {
                                        super::icons::ActionIcon { name: "copy", size: 15 }
                                    }
                                }
                            }
                        }
                    }
                }

                if search_open() {
                    {
                        let active_q = debounced_search();
                        let count = count_matches(&resp.body, &active_q);
                        rsx! {
                            div { class: "response-search-bar",
                                input {
                                    class: "response-search-input",
                                    placeholder: "Search response body…",
                                    value: "{search_query()}",
                                    oninput: move |evt: Event<FormData>| {
                                        let val = evt.value();
                                        search_query.set(val.clone());
                                        current_match_idx.set(0);
                                        let next_gen = search_gen().wrapping_add(1);
                                        search_gen.set(next_gen);
                                        if val.is_empty() {
                                            debounced_search.set(String::new());
                                        } else {
                                            spawn(async move {
                                                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                                                if *search_gen.peek() == next_gen {
                                                    debounced_search.set(val);
                                                }
                                            });
                                        }
                                    },
                                    onkeydown: move |evt: KeyboardEvent| {
                                        if evt.key() == Key::Enter && count > 0 {
                                            if evt.modifiers().shift() {
                                                current_match_idx.set((current_match_idx() + count - 1) % count);
                                            } else {
                                                current_match_idx.set((current_match_idx() + 1) % count);
                                            }
                                        }
                                    },
                                }
                                if !active_q.is_empty() {
                                    if count == 0 {
                                        span { class: "hint", "No matches" }
                                    } else {
                                        span { class: "hint", "{current_match_idx() + 1} of {count}" }
                                        button {
                                            class: "btn btn-ghost",
                                            style: "padding: 0 4px;",
                                            title: "Previous match (Shift+Enter)",
                                            onclick: move |_| {
                                                current_match_idx.set((current_match_idx() + count - 1) % count);
                                            },
                                            super::icons::ActionIcon { name: "chevron-up", size: 14 }
                                        }
                                        button {
                                            class: "btn btn-ghost",
                                            style: "padding: 0 4px;",
                                            title: "Next match (Enter)",
                                            onclick: move |_| {
                                                current_match_idx.set((current_match_idx() + 1) % count);
                                            },
                                            super::icons::ActionIcon { name: "chevron-down", size: 14 }
                                        }
                                    }
                                }
                                button {
                                    class: "btn btn-ghost",
                                    style: "padding: 0 6px;",
                                    title: "Close search",
                                    onclick: move |_| {
                                        search_query.set(String::new());
                                        debounced_search.set(String::new());
                                        search_gen.set(search_gen().wrapping_add(1));
                                        current_match_idx.set(0);
                                        search_open.set(false);
                                    },
                                    super::icons::ActionIcon { name: "close", size: 14 }
                                }
                            }
                        }
                    }
                }

                match tab() {
                    RespTab::Body if resp.body.is_empty() => rsx! {
                        div { class: "response-empty",
                            p { "This response has no body." }
                        }
                    },
                    RespTab::Body => match body_mode() {
                        BodyMode::Pretty => {
                            let paint_key = resp.body.len();
                            let off = if paint_off().0 == paint_key { paint_off().1 } else { 0 };
                            ensure_pretty_cache(&pretty_cache, resp, off);
                            let (pretty, start, end, total_len, parsed_json, is_json, paged, root_pills, scalar_root_pairs) = {
                                let c = pretty_cache.borrow();
                                (
                                    c.pretty.clone(),
                                    c.start,
                                    c.end,
                                    c.total_len,
                                    c.parsed_json.clone(),
                                    c.is_json,
                                    c.paged,
                                    c.root_pills.clone(),
                                    c.scalar_root_pairs.clone(),
                                )
                            };

                            let filter_text = debounced_filter().trim().to_string();
                            let filter_result = if let (Some(root_val), false) = (&parsed_json, filter_text.is_empty()) {
                                Some(crate::core::query_json(root_val, &filter_text))
                            } else {
                                None
                            };

                            rsx! {
                                if let Some(msg) = bound_feedback() {
                                    div {
                                        class: "jsonpath-status status-ok jsonpath-status-row",
                                        span { "✓ Bound {{{{{msg}}}}} to variables" }
                                    }
                                }
                                if is_json && (filter_open() || !json_filter().is_empty()) {
                                    div { class: "response-jsonpath-bar",
                                        span { class: "jsonpath-label", "Path" }
                                        div { class: "jsonpath-input-wrap",
                                            input {
                                                class: "jsonpath-input",
                                                placeholder: "Dot-path / JSONPath (e.g. data.users.0.id, items.length, users.*.email)…",
                                                value: "{json_filter()}",
                                                oninput: move |evt: Event<FormData>| {
                                                    let val = evt.value();
                                                    json_filter.set(val.clone());
                                                    let next_gen = filter_gen().wrapping_add(1);
                                                    filter_gen.set(next_gen);
                                                    if val.trim().is_empty() {
                                                        debounced_filter.set(String::new());
                                                    } else {
                                                        spawn(async move {
                                                            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                                                            if *filter_gen.peek() == next_gen {
                                                                debounced_filter.set(val);
                                                            }
                                                        });
                                                    }
                                                },
                                            }
                                            if !json_filter().is_empty() {
                                                button {
                                                    class: "jsonpath-clear-btn",
                                                    title: "Clear filter",
                                                    onclick: move |_| {
                                                        json_filter.set(String::new());
                                                        debounced_filter.set(String::new());
                                                        filter_gen.set(filter_gen().wrapping_add(1));
                                                    },
                                                    super::icons::ActionIcon { name: "close", size: 13 }
                                                }
                                            }
                                        }
                                        if !root_pills.is_empty() && json_filter().is_empty() {
                                            div { class: "jsonpath-pills",
                                                for (pi, key) in root_pills.into_iter().enumerate() {
                                                    {
                                                        let k = key.clone();
                                                        rsx! {
                                                            button {
                                                                key: "{k}-{pi}",
                                                                class: "jsonpath-pill",
                                                                title: "Extract .{k}",
                                                                onclick: move |_| {
                                                                    json_filter.set(k.clone());
                                                                    debounced_filter.set(k.clone());
                                                                    filter_gen.set(filter_gen().wrapping_add(1));
                                                                },
                                                                ".{k}"
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                } else if show_quick_bind() && is_json && !scalar_root_pairs.is_empty() {
                                    div {
                                        class: "response-jsonpath-bar response-jsonpath-bind-bar",
                                        span { class: "jsonpath-label", "Quick → {{var}}" }
                                        div { class: "jsonpath-pills",
                                            for (si, (k, v)) in scalar_root_pairs.into_iter().enumerate() {
                                                {
                                                    let key_for_bind = k.clone();
                                                    let val_for_bind = v.clone();
                                                    let preview_v: String = v.chars().take(24).collect();
                                                    rsx! {
                                                        button {
                                                            key: "bind-{key_for_bind}-{si}",
                                                            class: "jsonpath-pill",
                                                            title: "Bind {{{{{key_for_bind}}}}} = {val_for_bind}",
                                                            onclick: move |_| {
                                                                on_set_variable.call((key_for_bind.clone(), val_for_bind.clone()));
                                                                bound_feedback.set(Some(key_for_bind.clone()));
                                                                spawn(async move {
                                                                    tokio::time::sleep(std::time::Duration::from_millis(1800)).await;
                                                                    bound_feedback.set(None);
                                                                });
                                                            },
                                                            "+ {{{{{k}}}}} ({preview_v})"
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        button {
                                            class: "btn btn-ghost btn-sm",
                                            r#type: "button",
                                            title: "Hide Quick Bind Bar",
                                            onclick: move |_| show_quick_bind.set(false),
                                            super::icons::ActionIcon { name: "close", size: 12 }
                                        }
                                    }
                                }

                                if let Some(res) = &filter_result {
                                    match res {
                                        Ok(val) => {
                                            let item_count = match val {
                                                serde_json::Value::Array(a) => format!("{} items", a.len()),
                                                serde_json::Value::Object(m) => format!("{} keys", m.len()),
                                                _ => "1 value".to_string(),
                                            };
                                            let extracted_raw = crate::core::scalar_or_compact_json(val);
                                            let suggested_var: String = filter_text
                                                .rsplit(['.', '['])
                                                .map(|s| s.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_'))
                                                .find(|s| !s.is_empty() && s.chars().any(|c| c.is_ascii_alphabetic()))
                                                .unwrap_or("extracted")
                                                .to_string();
                                            let pretty_val = serde_json::to_string_pretty(val).unwrap_or_default();
                                            let html = render_json_highlight_html_with_fold(&pretty_val, enable_folding());
                                            let copy_val = extracted_raw.clone();
                                            let bind_val = extracted_raw;
                                            let bind_var = suggested_var.clone();
                                            let chain_var = suggested_var.clone();
                                            let chain_path = filter_text.clone();
                                            let chain_val = bind_val.clone();
                                            rsx! {
                                                div {
                                                    class: "jsonpath-status status-ok jsonpath-status-row",
                                                    span { "✓ Matched '{filter_text}' ({item_count})" }
                                                    div { class: "jsonpath-status-actions",
                                                        button {
                                                            class: "btn btn-sm btn-ghost",
                                                            r#type: "button",
                                                            title: "Copy extracted value to clipboard",
                                                            onclick: move |_| {
                                                                crate::ui::copy_to_clipboard(&copy_val);
                                                                copied_extract.set(true);
                                                                spawn(async move {
                                                                    tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
                                                                    copied_extract.set(false);
                                                                });
                                                            },
                                                            if copied_extract() {
                                                                super::icons::ActionIcon { name: "check", size: 13 }
                                                                span { "Copied" }
                                                            } else {
                                                                super::icons::ActionIcon { name: "copy", size: 13 }
                                                                span { "Copy Value" }
                                                            }
                                                        }
                                                        button {
                                                            class: "btn btn-sm btn-ghost",
                                                            r#type: "button",
                                                            title: "Save extracted value to {{{{{suggested_var}}}}} in active Environment / Variables",
                                                            onclick: move |_| {
                                                                on_set_variable.call((bind_var.clone(), bind_val.clone()));
                                                                bound_feedback.set(Some(bind_var.clone()));
                                                                spawn(async move {
                                                                    tokio::time::sleep(std::time::Duration::from_millis(1800)).await;
                                                                    bound_feedback.set(None);
                                                                });
                                                            },
                                                            "→ {{{{{suggested_var}}}}}"
                                                        }
                                                        button {
                                                            class: "btn btn-sm btn-ghost",
                                                            r#type: "button",
                                                            title: "Always auto-capture '{filter_text}' into {{{{{suggested_var}}}}} after this request runs (auto-chaining)",
                                                            onclick: move |_| {
                                                                on_set_variable.call((chain_var.clone(), chain_val.clone()));
                                                                on_capture_variable.call((
                                                                    chain_var.clone(),
                                                                    crate::core::CaptureSource::Body,
                                                                    chain_path.clone(),
                                                                ));
                                                                bound_feedback.set(Some(format!("chained {chain_var}")));
                                                                spawn(async move {
                                                                    tokio::time::sleep(std::time::Duration::from_millis(1800)).await;
                                                                    bound_feedback.set(None);
                                                                });
                                                            },
                                                            "Auto-chain"
                                                        }
                                                    }
                                                }
                                                pre {
                                                    class: "response-body response-body-json",
                                                    dangerous_inner_html: "{html}",
                                                }
                                            }
                                        }
                                        Err(err) => {
                                            let html = cached_default_json_html(&pretty_cache, enable_folding());
                                            rsx! {
                                                div { class: "jsonpath-status status-err",
                                                    span { "⚠ {err}" }
                                                }
                                                pre {
                                                    class: "response-body response-body-json",
                                                    dangerous_inner_html: "{html}",
                                                }
                                            }
                                        }
                                    }
                                } else {
                                    {
                                        let query = debounced_search();
                                        if !query.is_empty() {
                                            let highlighted = highlight_search_matches(&pretty, &query);
                                            rsx! {
                                                {paint_controls(resp.body.len(), total_len, start, end, paint_off)}
                                                pre {
                                                    class: "response-body response-body-lines",
                                                    dangerous_inner_html: "{number_lines(&highlighted)}",
                                                }
                                            }
                                        } else if is_json {
                                            let html = cached_default_json_html(&pretty_cache, enable_folding());
                                            rsx! {
                                                if paged {
                                                    {paint_controls(resp.body.len(), total_len, start, end, paint_off)}
                                                }
                                                pre {
                                                    class: "response-body response-body-json",
                                                    dangerous_inner_html: "{html}",
                                                }
                                            }
                                        } else {
                                            rsx! {
                                                if paged {
                                                    {paint_controls(resp.body.len(), total_len, start, end, paint_off)}
                                                }
                                                pre {
                                                    class: "response-body response-body-lines",
                                                    dangerous_inner_html: "{number_lines(&html_escape(&pretty))}",
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        },
                        BodyMode::Raw => {
                            let query = debounced_search();
                            let paint_key = resp.body.len();
                            let off = if paint_off().0 == paint_key { paint_off().1 } else { 0 };
                            let (start, end) = json_paint_range(&resp.body, off);
                            let slice = &resp.body[start..end];
                            let paged = start > 0 || end < paint_key;
                            if !query.is_empty() {
                                let highlighted = highlight_search_matches(slice, &query);
                                rsx! {
                                    if paged {
                                        {paint_controls(paint_key, paint_key, start, end, paint_off)}
                                    }
                                    pre {
                                        class: "response-body",
                                        dangerous_inner_html: "{highlighted}",
                                    }
                                }
                            } else {
                                rsx! {
                                    if paged {
                                        {paint_controls(paint_key, paint_key, start, end, paint_off)}
                                    }
                                    pre { class: "response-body",
                                        if resp.body.is_empty() && resp.error.is_none() {
                                            "(empty body)"
                                        } else {
                                            "{slice}"
                                        }
                                    }
                                }
                            }
                        },
                        BodyMode::Visualize => rsx! {
                            Visualizer { html: resp.visualizer_html.clone() }
                        },
                        BodyMode::Preview => rsx! {
                            if looks_like_html(&resp.body) {
                                iframe {
                                    class: "response-preview-frame",
                                    title: "HTML preview",
                                    // No permissions: the page cannot run scripts or reach the app.
                                    "sandbox": "",
                                    srcdoc: "{resp.body}",
                                }
                            } else {
                                p { class: "hint", "Preview works for HTML responses. This one is shown as formatted text." }
                                {
                                    let paint_key = resp.body.len();
                                    let off = if paint_off().0 == paint_key { paint_off().1 } else { 0 };
                                    ensure_pretty_cache(&pretty_cache, resp, off);
                                    let (pretty, start, end, total_len, is_json, paged) = {
                                        let c = pretty_cache.borrow();
                                        (c.pretty.clone(), c.start, c.end, c.total_len, c.is_json, c.paged)
                                    };
                                    if !paged && is_json {
                                        let html = cached_default_json_html(&pretty_cache, true);
                                        rsx! {
                                            pre {
                                                class: "response-body response-body-json",
                                                dangerous_inner_html: "{html}",
                                            }
                                        }
                                    } else {
                                        rsx! {
                                            {paint_controls(resp.body.len(), total_len, start, end, paint_off)}
                                            pre { class: "response-body", "{pretty}" }
                                        }
                                    }
                                }
                            }
                        },
                    },
                    RespTab::Headers => rsx! {
                        div { class: "response-body",
                            if let Some(msg) = bound_feedback() {
                                div {
                                    class: "jsonpath-status status-ok jsonpath-status-row",
                                    "✓ Bound {{{{{msg}}}}} to variables"
                                }
                            }
                            if resp.headers.is_empty() {
                                "(no headers)"
                            } else {
                                div { class: "resp-hdr-list",
                                    for (hi, (k, v)) in resp.headers.iter().enumerate() {
                                        {
                                            let hk = k.clone();
                                            let hv = v.clone();
                                            let var_key: String = k
                                                .chars()
                                                .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
                                                .collect::<String>()
                                                .trim_matches('_')
                                                .to_string();
                                            let var_key = if var_key.is_empty() { "header_val".to_string() } else { var_key };
                                            let bind_k = var_key.clone();
                                            let bind_v = hv.clone();
                                            let copy_v = hv.clone();
                                            rsx! {
                                                div {
                                                    key: "resp-hdr-{hi}-{hk}",
                                                    class: "resp-hdr-row",
                                                    div { class: "resp-hdr-kv",
                                                        span { class: "resp-hdr-key", "{hk}: " }
                                                        span { class: "resp-hdr-val", "{hv}" }
                                                    }
                                                    div { class: "resp-hdr-actions",
                                                        button {
                                                            class: "btn btn-sm btn-ghost",
                                                            r#type: "button",
                                                            title: "Copy header value",
                                                            onclick: move |_| {
                                                                crate::ui::copy_to_clipboard(&copy_v);
                                                            },
                                                            "Copy"
                                                        }
                                                        button {
                                                            class: "btn btn-sm btn-ghost",
                                                            r#type: "button",
                                                            title: "Bind header value to {{{{{var_key}}}}}",
                                                            onclick: move |_| {
                                                                on_set_variable.call((bind_k.clone(), bind_v.clone()));
                                                                bound_feedback.set(Some(bind_k.clone()));
                                                                spawn(async move {
                                                                    tokio::time::sleep(std::time::Duration::from_millis(1800)).await;
                                                                    bound_feedback.set(None);
                                                                });
                                                            },
                                                            "→ {{{{{var_key}}}}}"
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                    RespTab::Cookies => rsx! {
                        pre { class: "response-body",
                            {
                                let cookies: Vec<_> = resp
                                    .headers
                                    .iter()
                                    .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
                                    .map(|(_, v)| v.clone())
                                    .collect();
                                if cookies.is_empty() {
                                    rsx! { "(no Set-Cookie — use Cookies manager in toolbar)" }
                                } else {
                                    let text = cookies.join("\n");
                                    rsx! { "{text}" }
                                }
                            }
                        }
                    },
                    RespTab::Tests => rsx! {
                        div { class: "test-results",
                            if resp.test_results.is_empty() {
                                p { class: "hint",
                                    "No test results. Add pm.test(\"name\", function() {{ … }}) in Scripts."
                                }
                            } else {
                                for (i, t) in resp.test_results.iter().enumerate() {
                                    div {
                                        key: "{t.name}-{i}",
                                        class: if t.passed { "test-pass" } else { "test-fail" },
                                        span { if t.passed { "PASS" } else { "FAIL" } }
                                        " {t.name} — {t.message}"
                                    }
                                }
                            }
                            if !resp.pipeline_log.is_empty() {
                                p { class: "hint", "Pipeline: {resp.pipeline_log.join(\" → \")}" }
                            }
                        }
                    },
                    RespTab::Diff => {
                        let cur_base = diff_baseline();
                        let select_val = match cur_base {
                            DiffBaseline::PreviousRun => "prev".to_string(),
                            DiffBaseline::Example(id) => format!("ex:{id}"),
                        };

                        let baseline_data: Option<(String, u16, String, Option<u128>, String)> = match cur_base {
                            DiffBaseline::PreviousRun => prev_response.as_ref().map(|p| {
                                (
                                    "Previous run".to_string(),
                                    p.status,
                                    p.status_text.clone(),
                                    Some(p.elapsed_ms),
                                    p.body.clone(),
                                )
                            }),
                            DiffBaseline::Example(id) => examples
                                .iter()
                                .find(|e| e.id == id)
                                .or_else(|| examples.first())
                                .map(|ex| {
                                    (
                                        format!("Example: {}", ex.name),
                                        ex.status,
                                        ex.status_text.clone(),
                                        None,
                                        ex.body.clone(),
                                    )
                                }),
                        };

                        let computed_diff = baseline_data.as_ref().map(|(_, _, _, _, old_body)| {
                            diff_bodies(old_body, &resp.body)
                        });

                        rsx! {
                            div { class: "response-diff-pane",
                                div { class: "response-diff-toolbar",
                                    span { class: "hint", "Compare against:" }
                                    SelectMenu {
                                        class: "response-diff-select".to_string(),
                                        value: select_val.to_string(),
                                        on_change: move |val: String| {
                                            if val == "prev" {
                                                diff_baseline.set(DiffBaseline::PreviousRun);
                                            } else if let Some(uuid_str) = val.strip_prefix("ex:") {
                                                if let Ok(id) = Uuid::parse_str(uuid_str) {
                                                    diff_baseline.set(DiffBaseline::Example(id));
                                                }
                                            }
                                        },
                                        options: std::iter::once(SelectOption::new(
                                                "prev",
                                                if prev_response.is_some() { "Previous run" } else { "Previous run (none yet)" },
                                            ))
                                            .chain(examples.iter().map(|ex| {
                                                SelectOption::new(format!("ex:{}", ex.id), format!("Saved Example: {} ({})", ex.name, ex.status))
                                            }))
                                            .collect::<Vec<_>>(),
                                    }
                                    if let (Some((_, old_status, _, old_ms, _)), Some((_, ref stats))) = (&baseline_data, &computed_diff) {
                                        {
                                            let status_delta = if *old_status == resp.status {
                                                format!("Status {}", resp.status)
                                            } else {
                                                format!("Status {} → {}", old_status, resp.status)
                                            };
                                            let time_delta = old_ms.map(|old_t| {
                                                let diff_ms = resp.elapsed_ms as i128 - old_t as i128;
                                                if diff_ms >= 0 {
                                                    format!("+{diff_ms} ms")
                                                } else {
                                                    format!("{diff_ms} ms")
                                                }
                                            });
                                            rsx! {
                                                div { class: "response-diff-summary",
                                                    span { class: "diff-badge diff-badge-neutral", "{status_delta}" }
                                                    if let Some(td) = time_delta {
                                                        span { class: "diff-badge diff-badge-neutral", "{td}" }
                                                    }
                                                    span { class: "diff-badge diff-badge-add", "+{stats.added}" }
                                                    span { class: "diff-badge diff-badge-del", "-{stats.removed}" }
                                                }
                                            }
                                        }
                                    }
                                }

                                if let (Some((label, _, _, _, _)), Some((lines, stats))) = (baseline_data, computed_diff) {
                                    {
                                        if stats.added == 0 && stats.removed == 0 {
                                            rsx! {
                                                p { class: "hint", "No differences between {label} and current response (JSON keys normalized)." }
                                            }
                                        } else {
                                            let total_lines = lines.len();
                                            let max_diff_lines = 2_000usize;
                                            rsx! {
                                                div { class: "response-diff-lines",
                                                    for (idx, line) in lines.into_iter().take(max_diff_lines).enumerate() {
                                                        match line {
                                                            DiffLine::Same(text) => rsx! {
                                                                div { key: "{idx}", class: "diff-line diff-line-same",
                                                                    span { class: "diff-sign", " " }
                                                                    span { class: "diff-text", "{text}" }
                                                                }
                                                            },
                                                            DiffLine::Add(text) => rsx! {
                                                                div { key: "{idx}", class: "diff-line diff-line-add",
                                                                    span { class: "diff-sign", "+" }
                                                                    span { class: "diff-text", "{text}" }
                                                                }
                                                            },
                                                            DiffLine::Del(text) => rsx! {
                                                                div { key: "{idx}", class: "diff-line diff-line-del",
                                                                    span { class: "diff-sign", "-" }
                                                                    span { class: "diff-text", "{text}" }
                                                                }
                                                            },
                                                        }
                                                    }
                                                    if total_lines > max_diff_lines {
                                                        div { class: "hint resp-diff-truncated", "… showing first {max_diff_lines} of {total_lines} diff lines" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                } else {
                                    p { class: "hint",
                                        "Send this request a second time or click 'Save to Mock' to create a baseline for comparison."
                                    }
                                }
                            }
                        }
                    },
                    RespTab::Timeline => rsx! {
                        div { class: "timeline-pane",
                            div { style: "display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; margin-bottom: 8px;",
                                p { class: "hint", style: "margin: 0;", "Timing phases approximated from total / TTFB (reqwest blocking)." }
                                div { style: "display: flex; align-items: center; gap: 6px;",
                                    if let Some(msg) = har_feedback() {
                                        span { class: "hint", "{msg}" }
                                    }
                                    button {
                                        class: "btn btn-ghost btn-sm",
                                        title: "Copy sanitized HAR 1.2 JSON to clipboard",
                                        onclick: {
                                            let draft_clone = draft.clone();
                                            let resp_clone = resp.clone();
                                            move |_| {
                                                let har = crate::core::export_har_entry(
                                                    draft_clone.as_ref(),
                                                    &resp_clone,
                                                    true,
                                                );
                                                crate::ui::copy_to_clipboard(&har);
                                                har_feedback.set(Some("HAR copied (sanitized)".into()));
                                            }
                                        },
                                        "Copy HAR"
                                    }
                                    button {
                                        class: "btn btn-ghost btn-sm",
                                        title: "Save sanitized HAR 1.2 file",
                                        onclick: {
                                            let draft_clone = draft.clone();
                                            let resp_clone = resp.clone();
                                            move |_| {
                                                let har = crate::core::export_har_entry(
                                                    draft_clone.as_ref(),
                                                    &resp_clone,
                                                    true,
                                                );
                                                if let Some(path) = rfd::FileDialog::new()
                                                    .add_filter("HAR", &["har", "json"])
                                                    .set_file_name("putman-timeline.har")
                                                    .save_file()
                                                {
                                                    match std::fs::write(&path, har) {
                                                        Ok(()) => har_feedback.set(Some(format!(
                                                            "Saved {}",
                                                            path.file_name()
                                                                .and_then(|n| n.to_str())
                                                                .unwrap_or("timeline.har")
                                                        ))),
                                                        Err(e) => har_feedback.set(Some(format!("Save error: {e}"))),
                                                    }
                                                }
                                            }
                                        },
                                        "Export HAR"
                                    }
                                }
                            }
                            {
                                let t = &resp.timing;
                                let total = t.total_ms.max(1);
                                rsx! {
                                    div { class: "timeline-bars",
                                        TimelineBar { label: "DNS", ms: t.dns_ms, total: total }
                                        TimelineBar { label: "Connect", ms: t.connect_ms, total: total }
                                        TimelineBar { label: "TLS", ms: t.tls_ms, total: total }
                                        TimelineBar { label: "TTFB", ms: t.ttfb_ms, total: total }
                                        TimelineBar { label: "Download", ms: t.download_ms, total: total }
                                        TimelineBar { label: "Total", ms: t.total_ms, total: total }
                                    }
                                }
                            }
                        }
                    },
                }
            } else {
                div { class: "response-head",
                    span { class: "response-head-title", "Response" }
                    PastCallsMenu { calls: past_calls.clone(), picked, has_current, on_pick: on_past_call }
                }
                if let Some(note) = past.as_ref().filter(|p| p.missing) {
                    div { class: "response-empty",
                        super::icons::ActionIcon { name: "history", size: 40 }
                        p {
                            if let Some(s) = note.status { "{s} " {http::StatusCode::from_u16(s).ok().and_then(|s| s.canonical_reason()).unwrap_or("")} }
                            if let Some(ms) = note.elapsed_ms { " · {ms} ms" }
                        }
                        p { "This response was not saved, so only its status and time are known." }
                        span { class: "hint", "Turn on Save responses in the History menu to keep the next ones, or click Send to call it again." }
                    }
                } else {
                    div { class: "response-empty",
                        super::icons::ActionIcon { name: "send", size: 40 }
                        p { "Click Send to get a response" }
                        span { class: "hint", "or press ⌘↵" }
                    }
                }
            }
        }
    }
}

fn is_open_tab(open: RespTab, tab: RespTab) -> bool {
    open == tab
}

/// Takes the way back to the app out of the page's reach before its own scripts run.
const NO_BRIDGE: &str = "<script>for (const k of ['ipc', 'webkit', 'chrome', 'external']) { try { Object.defineProperty(window, k, { value: undefined, writable: false, configurable: false }); } catch (e) {} }</script>";

#[component]
fn Visualizer(html: String) -> Element {
    let mut source = use_signal(|| false);
    let mut scripts = use_signal(|| false);
    if html.is_empty() {
        return rsx! { p { class: "hint", "A script can show the response as a page: pm.visualizer.set(template, data) in the Post-response script. Handlebars places such as {{{{title}}}} are filled from the data." } };
    }
    let has_scripts = html.to_ascii_lowercase().contains("<script");
    let page = if scripts() { format!("{NO_BRIDGE}{html}") } else { html.clone() };
    let mode = if scripts() { "on" } else { "off" };
    rsx! {
        div { class: "visualizer-pane",
            div { class: "ws-row wrap",
                button { class: "link-btn", r#type: "button", onclick: move |_| source.toggle(), if source() { "Show page" } else { "Show source" } }
                if has_scripts && !source() {
                    span { class: "hint", if scripts() { "Scripts of this page run." } else { "This page has scripts, which are off." } }
                    button { class: "link-btn", r#type: "button", title: "Only do this for scripts you trust", onclick: move |_| scripts.toggle(), if scripts() { "Turn scripts off" } else { "Run scripts" } }
                }
            }
            if source() {
                pre { class: "response-body", "{html}" }
            } else {
                iframe { key: "{mode}", class: "visualizer-rendered", title: "Visualization", "sandbox": if scripts() { "allow-scripts" } else { "" }, srcdoc: "{page}" }
            }
        }
    }
}

fn body_format_label(resp: &ResponseView) -> &'static str {
    let content_type = resp
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.to_ascii_lowercase())
        .unwrap_or_default();
    let start = resp.body.trim_start().chars().next();
    if content_type.contains("json") || matches!(start, Some('{' | '[')) {
        "JSON"
    } else if content_type.contains("html") || looks_like_html(&resp.body) {
        "HTML"
    } else if content_type.contains("xml") {
        "XML"
    } else {
        "Text"
    }
}

/// Each phase of the request as (label, colour class, start %, length %, ms).
fn waterfall(t: &crate::core::request::TimingBreakdown) -> Vec<(&'static str, &'static str, f64, f64, u128)> {
    let phases = [
        ("DNS lookup", "is-dns", t.dns_ms),
        ("TCP handshake", "is-connect", t.connect_ms),
        ("SSL handshake", "is-connect", t.tls_ms),
        ("Waiting (TTFB)", "is-wait", t.ttfb_ms),
        ("Download", "is-download", t.download_ms),
    ];
    let total = phases.iter().map(|p| p.2).sum::<u128>().max(1) as f64;
    let mut start = 0.0;
    phases
        .into_iter()
        .map(|(label, class, ms)| {
            let len = ms as f64 / total * 100.0;
            let row = (label, class, start, len, ms);
            start += len;
            row
        })
        .collect()
}

fn format_ms(ms: u128) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.2} s", ms as f64 / 1000.0)
    }
}

fn format_bytes(n: usize) -> String {
    const KB: f64 = 1024.0;
    let n_f = n as f64;
    if n_f < KB {
        format!("{n} B")
    } else if n_f < KB * KB {
        format!("{:.2} KB", n_f / KB)
    } else {
        format!("{:.2} MB", n_f / (KB * KB))
    }
}

fn status_hint(status: u16) -> &'static str {
    match status {
        200 => "The request succeeded.",
        201 => "The request succeeded and a new resource was created.",
        204 => "The request succeeded. There is no body to show.",
        304 => "The resource has not changed since it was last fetched.",
        400 => "The server could not understand the request.",
        401 => "The request needs valid authentication.",
        403 => "The server understood the request but refuses to allow it.",
        404 => "The server could not find the requested resource.",
        405 => "This resource does not support the request method.",
        409 => "The request conflicts with the current state of the resource.",
        422 => "The request was well formed but its content could not be processed.",
        429 => "Too many requests were sent in a short time.",
        500 => "The server hit an unexpected error.",
        502 => "A gateway got an invalid response from the server behind it.",
        503 => "The server is not ready to handle the request.",
        504 => "A gateway did not get a response in time.",
        _ => match status / 100 {
            2 => "The request succeeded.",
            3 => "The client must take another step, usually follow a redirect.",
            4 => "The request has a problem the client must fix.",
            5 => "The server failed to complete the request.",
            _ => "This is not a standard status code.",
        },
    }
}

#[component]
fn TimelineBar(label: &'static str, ms: u128, total: u128) -> Element {
    let pct = ((ms as f64 / total as f64) * 100.0).clamp(2.0, 100.0);
    rsx! {
        div { class: "timeline-row",
            span { class: "timeline-label", "{label}" }
            div { class: "timeline-track",
                div {
                    class: "timeline-fill",
                    style: "width: {pct}%",
                }
            }
            span { class: "timeline-ms", "{ms} ms" }
        }
    }
}

fn pretty_body(body: &str, offset: usize) -> (String, usize, usize, usize, Option<serde_json::Value>) {
    let trimmed = body.trim().trim_start_matches('\u{feff}').trim();
    if !trimmed.is_empty() && trimmed.len() <= 2 * 1024 * 1024 {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Some(beautified) = pretty_json(&v) {
                let total_len = beautified.len();
                let (start, end) = json_paint_range(&beautified, offset);
                return (
                    beautified[start..end].to_string(),
                    start,
                    end,
                    total_len,
                    Some(v),
                );
            }
        }
    }
    let total_len = body.len();
    let (start, end) = json_paint_range(body, offset);
    (body[start..end].to_string(), start, end, total_len, None)
}

fn paint_controls(
    paint_key: usize,
    len: usize,
    start: usize,
    end: usize,
    mut paint_off: Signal<(usize, usize)>,
) -> Element {
    if start == 0 && end == len {
        return rsx! {};
    }
    let earlier = start.saturating_sub(JSON_PAINT_CAP);
    let later = end;
    rsx! {
        div { class: "json-large-warning",
            button {
                class: "btn btn-ghost btn-sm",
                disabled: start == 0,
                onclick: move |_| paint_off.set((paint_key, earlier)),
                "Earlier"
            }
            " bytes {start}–{end} of {len}. Stored body is complete. "
            button {
                class: "btn btn-ghost btn-sm",
                disabled: end == len,
                onclick: move |_| paint_off.set((paint_key, later)),
                "Later"
            }
        }
    }
}

fn looks_like_html(body: &str) -> bool {
    let t = body.trim_start().to_ascii_lowercase();
    t.starts_with("<!doctype html") || t.starts_with("<html") || t.contains("<body")
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn count_matches(text: &str, query: &str) -> usize {
    if query.is_empty() {
        return 0;
    }
    match regex::RegexBuilder::new(&regex::escape(query))
        .case_insensitive(true)
        .build()
    {
        Ok(re) => re.find_iter(text).count(),
        Err(_) => 0,
    }
}

fn highlight_search_matches(text: &str, query: &str) -> String {
    if query.is_empty() {
        return html_escape(text);
    }
    let Ok(re) = regex::RegexBuilder::new(&regex::escape(query))
        .case_insensitive(true)
        .build()
    else {
        return html_escape(text);
    };
    let mut result = String::with_capacity(text.len() + 64);
    let mut last_idx = 0;

    for m in re.find_iter(text) {
        result.push_str(&html_escape(&text[last_idx..m.start()]));
        result.push_str("<mark class=\"search-match\">");
        result.push_str(&html_escape(m.as_str()));
        result.push_str("</mark>");
        last_idx = m.end();
    }
    result.push_str(&html_escape(&text[last_idx..]));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waterfall_phases_follow_each_other() {
        let timing = crate::core::request::TimingBreakdown {
            dns_ms: 10,
            connect_ms: 0,
            tls_ms: 0,
            ttfb_ms: 30,
            download_ms: 60,
            ..Default::default()
        };
        let rows = waterfall(&timing);
        assert_eq!((rows[0].2, rows[0].3), (0.0, 10.0));
        assert_eq!((rows[3].2, rows[3].3), (10.0, 30.0));
        assert_eq!((rows[4].2, rows[4].3), (40.0, 60.0));
    }

    #[test]
    fn metrics_use_readable_units() {
        assert_eq!(format_ms(999), "999 ms");
        assert_eq!(format_ms(1230), "1.23 s");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1290), "1.26 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.00 MB");
    }

    #[test]
    fn saved_body_gets_a_name_from_the_url_and_type() {
        let mut resp = ResponseView::error("", vec![]);
        resp.resolved_url = "https://api.dev/v1/users?limit=1".into();
        resp.headers = vec![("Content-Type".into(), "application/json".into())];
        assert_eq!(body_file_name(&resp), "users.json");
        resp.resolved_url = "https://api.dev/logo.svg#x".into();
        assert_eq!(body_file_name(&resp), "logo.svg");
        resp.resolved_url = "https://api.dev".into();
        resp.headers.clear();
        assert_eq!(body_file_name(&resp), "response.txt");
    }

    #[test]
    fn highlight_search_matches_handles_unicode_case_folding() {
        // 'İ' (2 bytes) lowercases to 'i\u{307}' (3 bytes) in to_lowercase()
        let text = "İstanbul and API key";
        let out = highlight_search_matches(text, "api");
        assert!(out.contains("<mark class=\"search-match\">API</mark>"));
        assert_eq!(count_matches(text, "api"), 1);
    }

    #[test]
    fn pretty_body_beautifies_bom_and_large_minified_json() {
        let bom_json = "\u{feff}{\"user\":{\"name\":\"ada\",\"roles\":[\"admin\"]}}";
        let (pretty, start, end, total, parsed) = pretty_body(bom_json, 0);
        assert!(parsed.is_some());
        assert_eq!(start, 0);
        assert_eq!(end, total);
        assert!(pretty.contains('\n'));
        assert!(pretty.contains("    \"user\": {"));

        // Large minified JSON > JSON_PAINT_CAP still beautifies first before paging
        let mut items = Vec::new();
        for i in 0..12_000 {
            items.push(format!("{{\"id\":{i},\"name\":\"user_{i}\"}}"));
        }
        let huge = format!("[{}]", items.join(","));
        assert!(huge.len() > JSON_PAINT_CAP);
        let (pretty_huge, s2, e2, total2, parsed2) = pretty_body(&huge, 0);
        assert!(parsed2.is_some());
        assert_eq!(s2, 0);
        assert!(e2 < total2);
        assert!(pretty_huge.contains("{\n        \"id\": 0"));
    }
}
