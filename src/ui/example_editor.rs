//! Page of a saved example: the request on top, its response below, both editable.

use dioxus::prelude::*;
use uuid::Uuid;

use crate::core::{HttpMethod, KeyValue, RequestDraft, RequestProtocol, SavedExample, VariableContext};
use crate::ui::icons::ActionIcon;
use crate::ui::request_builder::{BodyEditor, KvEditor};
use crate::ui::{CommentableTextarea, SelectMenu, SelectOption};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReqTab {
    Params,
    Headers,
    Body,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RespTab {
    Body,
    Headers,
}

fn reason(code: u16) -> &'static str {
    http::StatusCode::from_u16(code).ok().and_then(|s| s.canonical_reason()).unwrap_or("")
}

fn count(rows: &[KeyValue]) -> String {
    match rows.iter().filter(|r| r.enabled && !r.key.trim().is_empty()).count() {
        0 => String::new(),
        n => n.to_string(),
    }
}

/// Codes offered in the menu, plus the one in use.
fn status_options(current: u16) -> Vec<SelectOption> {
    let mut codes: Vec<u16> = (200..600).filter(|c| !reason(*c).is_empty()).collect();
    if !codes.contains(&current) {
        codes.push(current);
        codes.sort_unstable();
    }
    codes.into_iter().map(|c| SelectOption::new(c.to_string(), format!("{c} {}", reason(c)).trim().to_string())).collect()
}

#[component]
pub fn ExampleEditor(
    example: SavedExample,
    /// The request the example belongs to. Shown when the example has none of its own.
    request: RequestDraft,
    /// Collection and folders above the request.
    path: Vec<String>,
    vars: VariableContext,
    data_root: String,
    on_change: EventHandler<SavedExample>,
    on_open_request: EventHandler<()>,
    /// Opens the example's request in a new tab, ready to send.
    on_try: EventHandler<RequestDraft>,
    on_delete: EventHandler<()>,
) -> Element {
    let mut req_tab = use_signal(|| ReqTab::Params);
    let mut resp_tab = use_signal(|| RespTab::Body);
    let mut live = use_signal(|| example.clone());
    if *live.peek() != example {
        live.set(example.clone());
    }
    let id = example.id;
    let has_own_request = example.request.is_some();
    let req = example.request.as_deref().cloned().unwrap_or_else(|| request.as_example_request());
    let base = req.clone();
    // Changing anything of the request gives the example its own copy.
    let edit_req = use_callback(move |change: ReqEdit| {
        let mut ex = live.peek().clone();
        let mut r = ex.request.take().map(|r| *r).unwrap_or_else(|| request_base(&base));
        change.apply(&mut r);
        ex.request = Some(Box::new(r));
        live.set(ex.clone());
        on_change.call(ex);
    });
    let mut edit = move |f: &dyn Fn(&mut SavedExample)| {
        let mut ex = live.peek().clone();
        f(&mut ex);
        live.set(ex.clone());
        on_change.call(ex);
    };
    let resp_headers: Vec<KeyValue> = example.headers.iter().map(|(k, v)| KeyValue::new(k, v)).collect();
    let try_draft = RequestDraft {
        id: Uuid::new_v4(),
        name: request.name.clone(),
        auth: request.auth.clone(),
        settings: request.settings.clone(),
        ..req.clone()
    };
    let status_tone = match example.status {
        200..=299 => "status-2xx",
        300..=399 => "status-3xx",
        400..=499 => "status-4xx",
        _ => "status-5xx",
    };

    rsx! {
        div { class: "item-page example-page",
            div { class: "item-page-head",
                span { class: "tree-eg {status_tone}", "eg" }
                div { class: "example-crumbs",
                    for (i, p) in path.iter().enumerate() {
                        span { key: "{i}", class: "hint", "{p} /" }
                    }
                    button { class: "link-btn", title: "Open the request", onclick: move |_| on_open_request.call(()), "{request.name}" }
                    span { class: "hint", "/" }
                    input {
                        class: "example-name",
                        aria_label: "Example name",
                        value: "{example.name}",
                        oninput: move |evt| {
                            let name = evt.value();
                            edit(&|ex| ex.name = name.clone());
                        },
                        onblur: move |_| {
                            if live.peek().name.trim().is_empty() {
                                edit(&|ex| ex.name = "Example".into());
                            }
                        },
                    }
                }
                button {
                    class: "btn btn-ghost",
                    title: "Delete this example",
                    onclick: move |_| on_delete.call(()),
                    "Delete"
                }
                button {
                    class: "btn btn-primary",
                    title: "Open this request in a new tab, ready to send",
                    onclick: move |_| on_try.call(try_draft.clone()),
                    "Try"
                }
            }
            super::description_editor::DescriptionEditor {
                key: "{id}",
                id: "example-{id}",
                value: example.description.clone(),
                placeholder: "Describe this example",
                on_change: move |t: String| edit(&|ex| ex.description = t.clone()),
            }
            div { class: "example-split",
                section { class: "example-request", aria_label: "Example request",
                    div { class: "example-url",
                        if req.protocol == RequestProtocol::Http {
                            SelectMenu {
                                class: "example-method method-{crate::ui::workbench::method_class(req.method)}",
                                aria_label: "Method".to_string(),
                                value: req.method.as_str().to_string(),
                                on_change: move |v: String| {
                                    if let Some(m) = HttpMethod::all().iter().find(|m| m.as_str() == v) {
                                        edit_req.call(ReqEdit::Method(*m));
                                    }
                                },
                                options: HttpMethod::all().iter().map(|m| SelectOption::new(m.as_str(), m.as_str())).collect::<Vec<_>>(),
                            }
                        } else {
                            span { class: "method-badge method-{req.protocol.badge_class()}", "{req.protocol.badge_label()}" }
                        }
                        input {
                            class: "input-text",
                            aria_label: "Request URL",
                            placeholder: "https://api.example.com/path",
                            value: "{req.url}",
                            oninput: move |evt| edit_req.call(ReqEdit::Url(evt.value())),
                        }
                    }
                    div { class: "builder-tabs", role: "tablist",
                        for (label, t, n) in [
                            ("Params", ReqTab::Params, count(&req.params)),
                            ("Headers", ReqTab::Headers, count(&req.headers)),
                            ("Body", ReqTab::Body, String::new()),
                        ] {
                            button {
                                key: "{label}",
                                role: "tab",
                                aria_selected: if req_tab() == t { "true" } else { "false" },
                                class: if req_tab() == t { "builder-tab active" } else { "builder-tab" },
                                onclick: move |_| req_tab.set(t),
                                "{label}"
                                if !n.is_empty() {
                                    span { class: "builder-tab-count", "{n}" }
                                }
                            }
                        }
                        if !has_own_request {
                            span { class: "hint example-note", "This example has no request of its own. It shows the request as it is now." }
                        }
                    }
                    div { class: "builder-pane example-pane",
                        match req_tab() {
                            ReqTab::Params => rsx! {
                                KvEditor {
                                    key: "params-{id}",
                                    rows: req.params.clone(),
                                    vars: vars.clone(),
                                    title: "Query Params",
                                    on_var_edit: move |_| {},
                                    on_change: move |rows| edit_req.call(ReqEdit::Params(rows)),
                                }
                            },
                            ReqTab::Headers => rsx! {
                                KvEditor {
                                    key: "headers-{id}",
                                    rows: req.headers.clone(),
                                    vars: vars.clone(),
                                    title: "Headers",
                                    on_var_edit: move |_| {},
                                    on_change: move |rows| edit_req.call(ReqEdit::Headers(rows)),
                                }
                            },
                            ReqTab::Body => rsx! {
                                BodyEditor {
                                    key: "body-{id}",
                                    mode: req.body_mode,
                                    body: req.body.clone(),
                                    binary_path: req.binary_path.clone(),
                                    urlencoded: req.body_urlencoded.clone(),
                                    formdata: req.body_formdata.clone(),
                                    graphql_query: req.graphql_query.clone(),
                                    graphql_variables: req.graphql_variables.clone(),
                                    vars: vars.clone(),
                                    data_root,
                                    on_var_edit: move |_| {},
                                    raw_language: req.raw_language,
                                    on_language: move |language| {
                                        edit_req.call(ReqEdit::Body(Box::new(move |d: &mut RequestDraft| d.raw_language = language)))
                                    },
                                    on_change: move |(mode, body, binary_path, urlencoded, formdata, query, variables)| {
                                        edit_req.call(ReqEdit::Body(Box::new(move |d: &mut RequestDraft| {
                                            d.body_mode = mode;
                                            d.body = body;
                                            d.binary_path = binary_path;
                                            d.body_urlencoded = urlencoded;
                                            d.body_formdata = formdata;
                                            d.graphql_query = query;
                                            d.graphql_variables = variables;
                                        })))
                                    },
                                }
                            },
                        }
                    }
                }
                section { class: "example-response", aria_label: "Example response",
                    div { class: "example-response-head",
                        span { class: "response-head-title", "Response" }
                        div { class: "builder-tabs", role: "tablist",
                            for (label, t, n) in [("Body", RespTab::Body, String::new()), ("Headers", RespTab::Headers, count(&resp_headers))] {
                                button {
                                    key: "{label}",
                                    role: "tab",
                                    aria_selected: if resp_tab() == t { "true" } else { "false" },
                                    class: if resp_tab() == t { "builder-tab active" } else { "builder-tab" },
                                    onclick: move |_| resp_tab.set(t),
                                    "{label}"
                                    if !n.is_empty() {
                                        span { class: "builder-tab-count", "{n}" }
                                    }
                                }
                            }
                        }
                        SelectMenu {
                            class: "example-status {status_tone}",
                            aria_label: "Status code".to_string(),
                            value: example.status.to_string(),
                            on_change: move |v: String| {
                                if let Ok(code) = v.parse::<u16>() {
                                    edit(&|ex| {
                                        ex.status = code;
                                        ex.status_text = reason(code).to_string();
                                    });
                                }
                            },
                            options: status_options(example.status),
                        }
                        if resp_tab() == RespTab::Body {
                            button {
                                class: "btn-icon",
                                title: "Format JSON",
                                aria_label: "Format JSON",
                                onclick: move |_| {
                                    let body = live.peek().body.clone();
                                    if let Some(nice) = crate::core::beautify_json_body(&body) {
                                        edit(&|ex| ex.body = nice.clone());
                                    }
                                },
                                ActionIcon { name: "format", size: 14 }
                            }
                        }
                    }
                    div { class: "builder-pane example-pane",
                        match resp_tab() {
                            RespTab::Body => rsx! {
                                CommentableTextarea {
                                    key: "resp-{id}",
                                    class: "body-editor example-body".to_string(),
                                    value: example.body.clone(),
                                    placeholder: "Response body".to_string(),
                                    on_change: move |body: String| edit(&|ex| ex.body = body.clone()),
                                }
                            },
                            RespTab::Headers => rsx! {
                                KvEditor {
                                    key: "resp-headers-{id}",
                                    rows: resp_headers,
                                    vars: vars.clone(),
                                    title: "Response headers",
                                    on_var_edit: move |_| {},
                                    on_change: move |rows: Vec<KeyValue>| {
                                        let headers: Vec<(String, String)> = rows
                                            .into_iter()
                                            .filter(|r| r.enabled && !(r.key.is_empty() && r.value.is_empty()))
                                            .map(|r| (r.key, r.value))
                                            .collect();
                                        edit(&|ex| ex.headers = headers.clone());
                                    },
                                }
                            },
                        }
                    }
                }
            }
        }
    }
}

fn request_base(req: &RequestDraft) -> RequestDraft {
    req.as_example_request()
}

enum ReqEdit {
    Method(HttpMethod),
    Url(String),
    Params(Vec<KeyValue>),
    Headers(Vec<KeyValue>),
    Body(Box<dyn FnOnce(&mut RequestDraft)>),
}

impl ReqEdit {
    fn apply(self, r: &mut RequestDraft) {
        match self {
            Self::Method(m) => r.method = m,
            Self::Url(url) => {
                let (_, mut params) = crate::core::extract_url_query_params(&url);
                crate::core::carry_descriptions(&mut params, &r.params);
                r.params = params;
                r.path_params = crate::core::sync_path_params(&url, &r.path_params);
                r.url = url;
            }
            Self::Params(rows) => {
                r.params = rows;
                r.url = crate::core::build_url_with_params(&r.url, &r.params);
            }
            Self::Headers(rows) => r.headers = rows,
            Self::Body(change) => change(r),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_and_params_follow_each_other() {
        let mut r = RequestDraft::default().as_example_request();
        ReqEdit::Url("https://x/users/:id?page=2".into()).apply(&mut r);
        assert_eq!((r.params[0].key.as_str(), r.params[0].value.as_str()), ("page", "2"));
        assert_eq!(r.path_params[0].key, "id");
        ReqEdit::Params(vec![KeyValue::new("page", "3")]).apply(&mut r);
        assert_eq!(r.url, "https://x/users/:id?page=3");
    }

    #[test]
    fn an_unusual_status_stays_selectable() {
        assert!(status_options(299).iter().any(|o| o.value == "299"));
        assert_eq!(status_options(404).iter().find(|o| o.value == "404").unwrap().label, "404 Not Found");
    }
}
