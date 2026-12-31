use dioxus::prelude::*;

use std::sync::Arc;

use crate::core::{ConsoleLevel, ConsoleLine, NetRecord};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConsoleFilter {
    #[default]
    All,
    Network,
    Cloud,
    Errors,
    Scripts,
}

#[component]
pub fn ConsolePanel(
    open: bool,
    /// Request whose last call is opened, with a number that grows at each ask.
    #[props(default)] focus: Option<(uuid::Uuid, u64)>,
    lines: Vec<ConsoleLine>,
    resizing: bool,
    on_toggle: EventHandler<()>,
    on_clear: EventHandler<()>,
    on_resize_start: EventHandler<f64>,
    #[props(default)] log_error_details: bool,
    #[props(default)] on_toggle_log_errors: EventHandler<bool>,
) -> Element {
    let mut filter = use_signal(|| ConsoleFilter::All);
    let mut search = use_signal(String::new);
    let mut copied = use_signal(|| false);
    // The calls that are open, by their address in memory: it stays when older lines go.
    let mut opened = use_signal(Vec::<usize>::new);
    let mut show_secrets = use_signal(|| false);
    let mut seen = use_signal(|| 0u64);
    if let Some((id, n)) = focus.filter(|f| f.1 != *seen.peek()) {
        seen.set(n);
        if let Some(r) = lines.iter().rev().filter_map(|l| l.record.as_ref()).find(|r| r.request == id) {
            let key = Arc::as_ptr(r) as usize;
            opened.with_mut(|o| if !o.contains(&key) { o.push(key) });
            filter.set(ConsoleFilter::All);
            search.set(String::new());
            let _ = document::eval(&format!("setTimeout(() => document.getElementById('call-{key}')?.scrollIntoView({{ block: 'start' }}), 80);"));
        }
    }
    // Closed: the footer's Console button is the only trace.
    if !open {
        return rsx! {};
    }

    let err_count = lines
        .iter()
        .filter(|l| l.level == ConsoleLevel::Error || l.level == ConsoleLevel::Warn)
        .count();
    let net_count = lines
        .iter()
        .filter(|l| l.level == ConsoleLevel::Network)
        .count();
    let cloud_count = lines
        .iter()
        .filter(|l| l.level == ConsoleLevel::Cloud)
        .count();
    let script_count = lines
        .iter()
        .filter(|l| l.level == ConsoleLevel::Script)
        .count();
    let all_count = lines.len();

    let cur_filter = filter();
    let cur_search = search().trim().to_lowercase();

    let filtered: Vec<&ConsoleLine> = lines
        .iter()
        .filter(|l| match cur_filter {
            ConsoleFilter::All => true,
            ConsoleFilter::Network => l.level == ConsoleLevel::Network,
            ConsoleFilter::Cloud => l.level == ConsoleLevel::Cloud,
            ConsoleFilter::Errors => {
                l.level == ConsoleLevel::Error || l.level == ConsoleLevel::Warn
            }
            ConsoleFilter::Scripts => l.level == ConsoleLevel::Script,
        })
        .filter(|l| {
            if cur_search.is_empty() {
                true
            } else {
                l.message.to_lowercase().contains(&cur_search)
            }
        })
        .collect();

    let copy_text = filtered
        .iter()
        .map(|l| {
            let tag = match l.level {
                ConsoleLevel::Error => "ERR",
                ConsoleLevel::Warn => "WARN",
                ConsoleLevel::Script => "SCRIPT",
                ConsoleLevel::Network => "NET",
                ConsoleLevel::Cloud => "CLOUD",
                ConsoleLevel::Info => "INFO",
            };
            format!("[{}] [{tag}] {}", l.at.with_timezone(&chrono::Local).format("%H:%M:%S%.3f"), l.message)
        })
        .collect::<Vec<_>>()
        .join("\n");

    rsx! {
        div { class: "console-wrap",
            div {
                class: if resizing {
                    "console-resize active"
                } else {
                    "console-resize"
                },
                title: "Drag to resize console",
                onmousedown: move |evt| {
                    evt.prevent_default();
                    evt.stop_propagation();
                    on_resize_start.call(evt.client_coordinates().y);
                },
            }
            div { class: "console-bar",
                div { class: "console-bar-left",
                    span { class: "console-title",
                        super::icons::ActionIcon { name: "terminal", size: 13 }
                        "Console"
                    }
                    if open {
                        div { class: "console-filters",
                            button {
                                class: if cur_filter == ConsoleFilter::All { "console-filter-pill active" } else { "console-filter-pill" },
                                onclick: move |_| filter.set(ConsoleFilter::All),
                                "All ({all_count})"
                            }
                            button {
                                class: if cur_filter == ConsoleFilter::Network { "console-filter-pill active" } else { "console-filter-pill" },
                                onclick: move |_| filter.set(ConsoleFilter::Network),
                                "Net ({net_count})"
                            }
                            button {
                                class: if cur_filter == ConsoleFilter::Cloud { "console-filter-pill active" } else { "console-filter-pill" },
                                onclick: move |_| filter.set(ConsoleFilter::Cloud),
                                "Cloud ({cloud_count})"
                            }
                            button {
                                class: if cur_filter == ConsoleFilter::Errors { "console-filter-pill active" } else { "console-filter-pill" },
                                onclick: move |_| filter.set(ConsoleFilter::Errors),
                                "Errors ({err_count})"
                            }
                            button {
                                class: if cur_filter == ConsoleFilter::Scripts { "console-filter-pill active" } else { "console-filter-pill" },
                                onclick: move |_| filter.set(ConsoleFilter::Scripts),
                                "Scripts ({script_count})"
                            }
                        }
                    }
                }
                if open {
                    div { class: "console-bar-right",
                        label {
                            class: "console-checkbox-label",
                            title: "Keep headers and bodies of each call, so that you can open it here",
                            input {
                                r#type: "checkbox",
                                class: "console-checkbox",
                                checked: log_error_details,
                                onchange: move |evt: Event<FormData>| on_toggle_log_errors.call(evt.checked()),
                            }
                            span { "Keep headers and bodies" }
                        }
                        label { class: "console-checkbox-label", title: "Tokens, passwords, cookies and vault values are hidden otherwise",
                            input { r#type: "checkbox", class: "console-checkbox", checked: show_secrets(), onchange: move |e: Event<FormData>| show_secrets.set(e.checked()) }
                            span { "Show secrets" }
                        }
                        input {
                            class: "console-search-input",
                            r#type: "text",
                            placeholder: "Search console…",
                            value: "{search()}",
                            oninput: move |evt| search.set(evt.value()),
                        }
                        if !cur_search.is_empty() {
                            button {
                                class: "console-btn-text console-btn-clear-search",
                                r#type: "button",
                                title: "Clear search query",
                                onclick: move |_| search.set(String::new()),
                                super::icons::ActionIcon { name: "close", size: 13 }
                            }
                        }
                        button {
                            class: if copied() { "console-btn-text console-btn-copied" } else { "console-btn-text" },
                            r#type: "button",
                            disabled: copy_text.is_empty(),
                            title: "Copy filtered logs to clipboard",
                            onclick: {
                                let txt = copy_text.clone();
                                move |_| {
                                    if !txt.is_empty() {
                                        crate::ui::copy_to_clipboard(&txt);
                                        copied.set(true);
                                        spawn(async move {
                                            tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
                                            copied.set(false);
                                        });
                                    }
                                }
                            },
                            if copied() { "✓ Copied" } else { "Copy" }
                        }
                        button {
                            class: "console-btn-text console-btn-danger",
                            r#type: "button",
                            disabled: all_count == 0,
                            title: "Clear all logs",
                            onclick: move |_| on_clear.call(()),
                            "Clear"
                        }
                        button {
                            class: "btn-icon",
                            r#type: "button",
                            title: "Close console (⌘⌥C)",
                            aria_label: "Close console",
                            onclick: move |_| on_toggle.call(()),
                            super::icons::ActionIcon { name: "close", size: 13 }
                        }
                    }
                }
            }
            if open {
                div { class: "console-body",
                    if filtered.is_empty() {
                        span { class: "hint",
                            if all_count == 0 {
                                "Send a request or sync cloud — network telemetry, errors, cloud events, and script logs appear here."
                            } else {
                                "No logs match the current filter or search query."
                            }
                        }
                    } else {
                        {filtered.iter().enumerate().map(|(idx, line)| {
                                let cls = match line.level {
                                    ConsoleLevel::Error => "console-err",
                                    ConsoleLevel::Warn => "console-warn",
                                    ConsoleLevel::Script => "console-script",
                                    ConsoleLevel::Network => "console-network",
                                    ConsoleLevel::Cloud => "console-cloud",
                                    ConsoleLevel::Info => "console-info",
                                };
                                let ts = line.at.with_timezone(&chrono::Local).format("%H:%M:%S%.3f").to_string();
                                if let Some(r) = line.record.clone() {
                                    let key = Arc::as_ptr(&r) as usize;
                                    let is_open = opened.read().contains(&key);
                                    let arrow = if is_open { "chevron-down" } else { "chevron-right" };
                                    return rsx! {
                                        div { key: "call-{key}", id: "call-{key}", class: "{cls} console-call",
                                            button {
                                                r#type: "button",
                                                aria_expanded: if is_open { "true" } else { "false" },
                                                onclick: move |_| opened.with_mut(|o| if let Some(i) = o.iter().position(|k| *k == key) { o.remove(i); } else { o.push(key); }),
                                                super::icons::ActionIcon { name: arrow, size: 12 }
                                                span { class: "console-ts", "[{ts}] " }
                                                "{line.message}"
                                            }
                                            if is_open { CallDetails { record: r, show_secrets: show_secrets() } }
                                        }
                                    };
                                }
                                rsx! {
                                    div { key: "{idx}", class: "{cls}",
                                        span { class: "console-ts", "[{ts}] " }
                                        "{line.message}"
                                    }
                                }
                        })}
                    }
                }
            }
        }
    }
}

/// Network, headers and bodies of one call.
#[component]
fn CallDetails(record: Arc<NetRecord>, show_secrets: bool) -> Element {
    let r = record;
    let hide = |t: &str| -> String { if show_secrets { t.to_string() } else { r.hide(t) } };
    let rows = |list: &[(String, String)]| -> Vec<(String, String)> { list.iter().map(|(k, v)| (k.clone(), if show_secrets { v.clone() } else { r.header(k, v) })).collect() };
    let t = &r.timing;
    let network = vec![
        ("Address".to_string(), hide(&r.url)),
        ("Status".to_string(), if r.status == 0 { r.status_text.clone() } else { format!("{} {}", r.status, r.status_text) }),
        ("Time".to_string(), format!("{} ms (DNS {}, connect {}, TLS {}, first byte {}, download {})", t.total_ms, t.dns_ms, t.connect_ms, t.tls_ms, t.ttfb_ms, t.download_ms)),
        ("Response size".to_string(), format!("{} bytes", r.body_bytes)),
    ];
    let pretty = |t: &str| crate::core::beautify_json_body(t).unwrap_or_else(|| t.to_string());
    let bodies = [("Request body", hide(&pretty(&r.sent_body))), ("Response body", hide(&pretty(&r.body)))];
    let tables = [("Network", network, true), ("Request headers", rows(&r.sent_headers), true), ("Response headers", rows(&r.headers), false)];
    rsx! {
        div { class: "console-details",
            if let Some(e) = r.error.as_ref().map(|e| hide(e)) { p { class: "ws-error", "{e}" } }
            for (title, list, open) in tables {
                details { key: "{title}", open,
                    summary { "{title}" }
                    if list.is_empty() { p { class: "hint", "Nothing was kept." } }
                    table { class: "ws-table", tbody { for (i, (k, v)) in list.into_iter().enumerate() { tr { key: "{i}", td { "{k}" } td { "{v}" } } } } }
                }
            }
            for (title, text) in bodies {
                if !text.is_empty() { details { key: "{title}", summary { "{title}" } pre { "{text}" } } }
            }
        }
    }
}
