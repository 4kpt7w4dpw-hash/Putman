use dioxus::prelude::*;
use super::auth_editor::AuthEditor;
use super::{SelectMenu, SelectOption};

use crate::core::{
    AuthType, BodyMode, FormDataField, HttpMethod, KeyValue,
    RawLanguage, RequestDraft, RequestProtocol, RequestSettings, VariableContext,
};
use super::var_hover::{VarEditEvent, VarHoverInput};
use super::code_editor::{EditorSyntax, MultilineCodeField};
use super::{DismissBackdrop, ScriptCodeEditor};


#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BuilderTab {
    Message,
    /// Events or topics to listen to.
    Watch,
    Params,
    Headers,
    Body,
    Auth,
    Tests,
    Scripts,
    Docs,
    Settings,
}

#[derive(Clone, Copy)]
struct BuilderTabItem {
    label: &'static str,
    tab: BuilderTab,
    dot: bool,
    count: usize,
}

impl BuilderTabItem {
    fn dot(label: &'static str, tab: BuilderTab, dot: bool) -> Self {
        Self { label, tab, dot, count: 0 }
    }

    fn count(label: &'static str, tab: BuilderTab, count: usize) -> Self {
        Self { label, tab, dot: false, count }
    }
}

#[component]
pub fn RequestBuilder(
    draft: RequestDraft,
    /// Collection and folder names above this request; empty when it is not saved yet.
    #[props(default)] breadcrumb: Vec<String>,
    #[props(default)] ancestor_origin: Option<crate::core::AncestorAuthOrigin>,
    #[props(default)] on_edit_parent_auth: EventHandler<uuid::Uuid>,
    on_change: EventHandler<RequestDraft>,
    on_send: EventHandler<()>,
    /// `sse_listen` or `sse_stop`
    on_protocol_action: EventHandler<String>,
    sending: bool,
    protocol_log: Vec<String>,
    vars: VariableContext,
    #[props(default)] data_root: String,
    #[props(default)] is_dirty: bool,
    on_var_edit: EventHandler<VarEditEvent>,
    #[props(default)] on_save: EventHandler<()>,
    #[props(default)] on_save_as: EventHandler<()>,
    #[props(default)] on_send_download: EventHandler<()>,
    #[props(default)] on_open_cookies: EventHandler<()>,
    #[props(default)] on_beautify_error: Option<EventHandler<String>>,
) -> Element {
    let default_tab = match draft.protocol {
        RequestProtocol::Http => BuilderTab::Params,
        _ => BuilderTab::Message,
    };
    let mut tab = use_signal(move || default_tab);
    let mut live_draft = use_signal(|| draft.clone());
    if *live_draft.peek() != draft {
        live_draft.set(draft.clone());
    }
    let mut save_menu_open = use_signal(|| false);
    let mut send_menu_open = use_signal(|| false);
    let mut name_edit = use_signal(|| None::<String>);
    let mut pasted_curl = use_signal(|| false);
    let mut proto_menu_open = use_signal(|| false);
    let mut method_menu_open = use_signal(|| false);

    let proto_class = protocol_class(draft.protocol);
    let method_class = method_class_name(draft.method);

    let synced_path_params = crate::core::sync_path_params(&draft.url, &draft.path_params);
    let params_n = draft.params.iter().filter(|kv| kv.enabled && !kv.key.trim().is_empty()).count()
        + synced_path_params.iter().filter(|kv| kv.enabled && !kv.key.trim().is_empty()).count();
    let headers_n = draft.headers.iter().filter(|kv| kv.enabled && !kv.key.trim().is_empty()).count();
    let tests_n = draft.assertions.iter().filter(|a| a.enabled).count();
    let has_body = draft.body_mode != BodyMode::None;
    let has_auth = !matches!(draft.auth.auth_type, AuthType::Inherit | AuthType::NoAuth);
    let has_scripts = !draft.pre_request_script.trim().is_empty() || !draft.test_script.trim().is_empty();

    let auto_n = effective_auto_headers(draft.protocol, Some(draft.body_mode), draft.raw_language)
        .iter()
        .filter(|(k, _)| {
            !draft.headers.iter().any(|h| h.enabled && h.key.trim().eq_ignore_ascii_case(k))
        })
        .count();

    let params_tab = BuilderTabItem::dot("Params", BuilderTab::Params, params_n > 0);
    let headers_tab = BuilderTabItem::count("Headers", BuilderTab::Headers, headers_n + auto_n);
    let auth_tab = BuilderTabItem::dot("Authorization", BuilderTab::Auth, has_auth);
    let scripts_tab = BuilderTabItem::dot("Scripts", BuilderTab::Scripts, has_scripts);
    let docs_tab = BuilderTabItem::dot("Docs", BuilderTab::Docs, !draft.description.trim().is_empty());
    let settings_tab = BuilderTabItem::dot("Settings", BuilderTab::Settings, false);
    let message_tab = |label| BuilderTabItem::dot(label, BuilderTab::Message, false);
    let watch_tab = |label, n| BuilderTabItem::count(label, BuilderTab::Watch, n);

    let tab_list: Vec<BuilderTabItem> = match draft.protocol {
        RequestProtocol::Http => vec![
            docs_tab,
            params_tab,
            auth_tab,
            headers_tab,
            BuilderTabItem::dot("Body", BuilderTab::Body, has_body),
            scripts_tab,
            settings_tab,
            // PutMan only: no-code checks, kept apart from the Postman tabs.
            BuilderTabItem::count("PutMan Tests", BuilderTab::Tests, tests_n),
        ],
        RequestProtocol::WebSocket => vec![
            message_tab("Message"),
            docs_tab,
            params_tab,
            auth_tab,
            headers_tab,
            scripts_tab,
            settings_tab,
        ],
        RequestProtocol::Grpc => vec![
            message_tab("Message"),
            docs_tab,
            auth_tab,
            BuilderTabItem::count("Metadata", BuilderTab::Headers, headers_n),
            scripts_tab,
            settings_tab,
        ],
        RequestProtocol::GraphqlWs => vec![
            message_tab("Query"),
            docs_tab,
            params_tab,
            auth_tab,
            headers_tab,
            scripts_tab,
            settings_tab,
        ],
        RequestProtocol::Sse => vec![
            message_tab("Stream"),
            docs_tab,
            params_tab,
            auth_tab,
            headers_tab,
            scripts_tab,
            settings_tab,
        ],
        RequestProtocol::Mqtt => vec![
            message_tab("Message"),
            watch_tab("Topics", draft.live.mqtt_topics.len()),
            docs_tab,
            auth_tab,
            scripts_tab,
            settings_tab,
        ],
        RequestProtocol::SocketIo => vec![
            message_tab("Message"),
            watch_tab("Events", draft.live.sio_events.len()),
            docs_tab,
            params_tab,
            auth_tab,
            headers_tab,
            scripts_tab,
            settings_tab,
        ],
        RequestProtocol::Mcp => vec![message_tab("Message"), docs_tab, auth_tab, headers_tab, scripts_tab, settings_tab],
    };

    let active_tab = if tab_list.iter().any(|t| t.tab == tab()) {
        tab()
    } else {
        tab_list.first().map(|t| t.tab).unwrap_or(BuilderTab::Params)
    };

    let mut commit_name = move || {
        let Some(text) = name_edit.take() else {
            return;
        };
        let next = text.trim();
        let mut d = live_draft.peek().clone();
        if !next.is_empty() && d.name != next {
            d.name = next.to_string();
            live_draft.set(d.clone());
            on_change.call(d);
        }
    };

    rsx! {
        if proto_menu_open() || method_menu_open() || save_menu_open() || send_menu_open() {
            DismissBackdrop {
                z_index: 900,
                on_dismiss: move |_| {
                    proto_menu_open.set(false);
                    method_menu_open.set(false);
                    save_menu_open.set(false);
                    send_menu_open.set(false);
                },
            }
        }
        div { class: "req-head",
            div { class: "picker-wrap",
                button {
                    r#type: "button",
                    class: "req-protocol protocol-pill-{proto_class}",
                    title: "Protocol: {draft.protocol}. Click to change.",
                    aria_label: "Change protocol",
                    onclick: move |_| {
                        method_menu_open.set(false);
                        proto_menu_open.set(!proto_menu_open());
                    },
                    "{draft.protocol.badge_label()}"
                }
                if proto_menu_open() {
                    div { class: "picker-menu protocol-menu",
                        div { class: "picker-menu-head", "Request Protocol" }
                        for p in RequestProtocol::all() {
                            {
                                let p_val = *p;
                                let p_cls = protocol_class(p_val);
                                let (badge, desc) = protocol_meta(p_val);
                                let is_sel = p_val == draft.protocol;
                                let d_base = draft.clone();
                                rsx! {
                                    button {
                                        key: "{p_val}",
                                        r#type: "button",
                                        class: if is_sel { "picker-row active" } else { "picker-row" },
                                        onclick: move |_| {
                                            proto_menu_open.set(false);
                                            let mut d = d_base.clone();
                                            d.apply_protocol_defaults(p_val);
                                            on_change.call(d);
                                        },
                                        span { class: "picker-badge protocol-pill-{p_cls}", "{badge}" }
                                        div { class: "picker-row-info",
                                            span { class: "picker-row-title", "{p_val}" }
                                            span { class: "picker-row-sub", "{desc}" }
                                        }
                                        if is_sel {
                                            span { class: "picker-check", "✓" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "req-crumbs",
                for (i, part) in breadcrumb.iter().enumerate() {
                    span { key: "{i}", class: "req-crumb", title: "{part}", "{part}" }
                    span { class: "req-crumb-sep", aria_hidden: "true", "/" }
                }
                if let Some(text) = name_edit() {
                    input {
                        class: "req-name-input",
                        aria_label: "Request name",
                        value: "{text}",
                        onmounted: move |evt| async move {
                            let _ = evt.set_focus(true).await;
                        },
                        oninput: move |evt: Event<FormData>| name_edit.set(Some(evt.value())),
                        onblur: move |_| commit_name(),
                        onkeydown: move |evt: Event<KeyboardData>| match evt.key() {
                            Key::Enter => commit_name(),
                            Key::Escape => {
                                evt.stop_propagation();
                                name_edit.set(None);
                            }
                            _ => {}
                        },
                    }
                } else {
                    button {
                        class: "req-name",
                        r#type: "button",
                        title: "Click to rename",
                        onclick: move |_| name_edit.set(Some(live_draft.peek().name.clone())),
                        "{draft.name}"
                    }
                }
            }
            div { class: "req-save picker-wrap",
                button {
                    class: if is_dirty { "req-save-main is-dirty" } else { "req-save-main" },
                    r#type: "button",
                    title: if is_dirty { "Save request (⌘S)" } else { "No changes to save" },
                    onclick: move |_| on_save.call(()),
                    super::icons::ActionIcon { name: "save", size: 14 }
                    "Save"
                }
                button {
                    class: "req-save-more",
                    r#type: "button",
                    title: "More save options",
                    aria_label: "More save options",
                    onclick: move |_| save_menu_open.set(!save_menu_open()),
                    super::icons::ActionIcon { name: "chevron-down", size: 13 }
                }
                if save_menu_open() {
                    div { class: "picker-menu req-menu",
                        button {
                            class: "menu-item",
                            onclick: move |_| {
                                save_menu_open.set(false);
                                on_save_as.call(());
                            },
                            "Save As…"
                        }
                    }
                }
            }
        }
        div { class: "request-row",
            div { class: "url-box",
            if draft.protocol == RequestProtocol::Http || draft.protocol == RequestProtocol::Sse {
                div { class: "picker-wrap",
                    button {
                        r#type: "button",
                        class: "url-method method-{method_class}",
                        title: "Select HTTP method",
                        onclick: move |_| {
                            proto_menu_open.set(false);
                            method_menu_open.set(!method_menu_open());
                        },
                        span { class: "picker-pill-text", "{draft.method}" }
                        super::icons::ActionIcon { name: "chevron-down", size: 14, class: "picker-caret".to_string() }
                    }
                    if method_menu_open() {
                        div { class: "picker-menu method-menu",
                            div { class: "picker-menu-head", "HTTP Method" }
                            for m in HttpMethod::all() {
                                {
                                    let m_val = *m;
                                    let m_cls = method_class_name(m_val);
                                    let hint = method_hint(m_val);
                                    let is_sel = m_val == draft.method;
                                    let d_base = draft.clone();
                                    rsx! {
                                        button {
                                            key: "{m_val}",
                                            r#type: "button",
                                            class: if is_sel { "picker-row active" } else { "picker-row" },
                                            onclick: move |_| {
                                                method_menu_open.set(false);
                                                let mut d = d_base.clone();
                                                d.method = m_val;
                                                on_change.call(d);
                                            },
                                            span { class: "picker-badge method-pill-{m_cls}", "{m_val}" }
                                            span { class: "picker-row-sub", "{hint}" }
                                            if is_sel {
                                                span { class: "picker-check", "✓" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            VarHoverInput {
                class: "url-input".to_string(),
                value: draft.url.clone(),
                placeholder: match draft.protocol {
                    RequestProtocol::Http => "https://api.example.com/{{path}}".to_string(),
                    RequestProtocol::WebSocket => "wss://echo.websocket.events".to_string(),
                    RequestProtocol::Grpc => "http://127.0.0.1:50051".to_string(),
                    RequestProtocol::Mqtt => "mqtt://127.0.0.1:1883".to_string(),
                    RequestProtocol::Mcp if draft.live.mcp_transport == "http" => "https://example.com/mcp".to_string(),
                    RequestProtocol::Mcp => "Set the command below, or choose HTTP".to_string(),
                    RequestProtocol::SocketIo => "http://127.0.0.1:3000".to_string(),
                    RequestProtocol::Sse => "https://example.com/events".to_string(),
                    RequestProtocol::GraphqlWs => "ws://127.0.0.1:4000/graphql".to_string(),
                },
                input_id: "np-url-input".to_string(),
                vars: vars.clone(),
                on_input: {
                    move |url: String| {
                        let cur_draft = live_draft.peek().clone();
                        let trimmed = url.trim_start_matches(|c: char| c.is_whitespace() || c == '#');
                        let lower_head: String = trimmed.chars().take(12).collect::<String>().to_ascii_lowercase();
                        // Smart cURL Paste detection (case-insensitive, supports curl / curl.exe / multiline)
                        if lower_head.starts_with("curl ")
                            || lower_head.starts_with("curl\t")
                            || lower_head.starts_with("curl\n")
                            || lower_head.starts_with("curl\r")
                            || lower_head.starts_with("curl.exe ")
                        {
                            if let Ok(mut imported) = crate::core::impex::import_curl(trimmed) {
                                imported.id = cur_draft.id;
                                if !cur_draft.name.trim().is_empty()
                                    && cur_draft.name != "New Request"
                                    && cur_draft.name != "Untitled"
                                {
                                    imported.name = cur_draft.name.clone();
                                }
                                if imported.url.contains('?') && imported.params.is_empty() {
                                    let (_, params) = crate::core::extract_url_query_params(&imported.url);
                                    imported.params = params;
                                }
                                imported.path_params = crate::core::sync_path_params(
                                    &imported.url,
                                    &imported.path_params,
                                );
                                live_draft.set(imported.clone());
                                on_change.call(imported);
                                pasted_curl.set(true);
                                spawn(async move {
                                    tokio::time::sleep(std::time::Duration::from_millis(2000)).await;
                                    pasted_curl.set(false);
                                });
                                return;
                            }
                        }

                        let mut d = cur_draft;
                        // Auto-detect protocol schemes if currently HTTP
                        if d.protocol == RequestProtocol::Http {
                            let lower = url.trim().to_lowercase();
                            if lower.starts_with("ws://") || lower.starts_with("wss://") || lower.contains("socket_endpoint") {
                                d.apply_protocol_defaults(RequestProtocol::WebSocket);
                            } else if lower.starts_with("grpc://") || lower.starts_with("grpcs://") {
                                d.apply_protocol_defaults(RequestProtocol::Grpc);
                            } else if lower.starts_with("mqtt://") || lower.starts_with("mqtts://") {
                                d.apply_protocol_defaults(RequestProtocol::Mqtt);
                            } else if lower.starts_with("sse://") {
                                d.apply_protocol_defaults(RequestProtocol::Sse);
                            } else if lower.contains("socket.io") {
                                d.apply_protocol_defaults(RequestProtocol::SocketIo);
                            }
                        }
                        // Bi-directional URL -> Params sync
                        if url.contains('?') {
                            let (_, mut params) = crate::core::extract_url_query_params(&url);
                            crate::core::carry_descriptions(&mut params, &d.params);
                            d.params = params;
                        } else if !d.params.is_empty() && !url.ends_with('?') {
                            d.params.clear();
                        }
                        d.path_params = crate::core::sync_path_params(&url, &d.path_params);
                        d.url = url;
                        live_draft.set(d.clone());
                        on_change.call(d);
                    }
                },
                on_var_edit,
            }
            if pasted_curl() {
                span {
                    class: "status-chip status-2xx",
                    style: "font-size: 10.5px; padding: 3px 8px; flex-shrink: 0;",
                    "✓ cURL Imported"
                }
            }
            } // .url-box
            if draft.protocol == RequestProtocol::Http || draft.protocol == RequestProtocol::Grpc {
                div { class: "send-split picker-wrap",
                button {
                    class: if sending { "btn btn-ghost btn-cancel" } else { "btn btn-send" },
                    r#type: "button",
                    title: if sending { "Cancel in-flight request" } else { "Send request (⌘↵)" },
                    onclick: move |_| on_send.call(()),
                    if sending {
                        span { class: "loading-spinner-cancel" }
                        span { "Cancel" }
                    } else if draft.protocol == RequestProtocol::Grpc {
                        "Invoke"
                    } else {
                        span { "Send" }
                    }
                }
                if !sending && draft.protocol == RequestProtocol::Http {
                    button {
                        class: "btn btn-send send-more",
                        r#type: "button",
                        title: "More send options",
                        aria_label: "More send options",
                        onclick: move |_| send_menu_open.set(!send_menu_open()),
                        super::icons::ActionIcon { name: "chevron-down", size: 14 }
                    }
                }
                if send_menu_open() {
                    div { class: "picker-menu req-menu",
                        button {
                            class: "menu-item",
                            onclick: move |_| {
                                send_menu_open.set(false);
                                on_send.call(());
                            },
                            "Send"
                            span { class: "menu-kbd", "⌘↵" }
                        }
                        button {
                            class: "menu-item",
                            onclick: move |_| {
                                send_menu_open.set(false);
                                on_send_download.call(());
                            },
                            "Send and Download"
                        }
                    }
                }
                }
            } else if draft.protocol != RequestProtocol::Sse {
                super::live_pane::ConnectButton { key: "connect-{draft.id}", draft: draft.clone() }
            } else {
                button {
                    class: if sending { "btn btn-ghost btn-cancel" } else { "btn btn-send" },
                    r#type: "button",
                    title: if sending { "Disconnect SSE stream" } else { "Connect & stream SSE events" },
                    onclick: move |_| {
                        if sending {
                            on_protocol_action.call("sse_stop".into());
                        } else {
                            on_protocol_action.call("sse_listen".into());
                        }
                    },
                    if sending {
                        span { class: "loading-spinner-cancel" }
                        span { "Disconnect" }
                    } else {
                        span { "Stream" }
                    }
                }
            }
        }

        div { class: "builder-tabs",
            for item in tab_list.iter().copied() {
                button {
                    key: "{item.label}",
                    class: if active_tab == item.tab { "builder-tab active" } else { "builder-tab" },
                    class: if item.tab == BuilderTab::Tests { "builder-tab-extra" },
                    onclick: move |_| tab.set(item.tab),
                    if item.tab == BuilderTab::Docs {
                        super::icons::ActionIcon { name: "text", size: 13 }
                    }
                    "{item.label}"
                    if item.dot {
                        span { class: "builder-tab-dot", title: "Has content" }
                    }
                    if item.count > 0 {
                        span { class: "builder-tab-count", "{item.count}" }
                    }
                }
            }
            button {
                class: "link-btn builder-tabs-end",
                r#type: "button",
                title: "Manage cookies",
                onclick: move |_| on_open_cookies.call(()),
                "Cookies"
            }
        }

        div { class: "builder-pane",
            match active_tab {
                BuilderTab::Message => rsx! {
                    match draft.protocol {
                        RequestProtocol::Sse => rsx! {
                            div { class: "builder-pane protocol-pane",
                                SseWorkbench {
                                    draft: draft.clone(),
                                    vars: Some(vars.clone()),
                                    sending,
                                    protocol_log: protocol_log.clone(),
                                    on_change,
                                    on_protocol_action,
                                    on_beautify_error,
                                }
                            }
                        },
                        RequestProtocol::Grpc => rsx! {
                            super::live_pane::GrpcPane { key: "grpc-{draft.id}", draft: draft.clone(), vars: vars.clone(), on_change }
                        },
                        _ => rsx! {
                            super::live_pane::LivePane { key: "live-{draft.id}", draft: draft.clone(), vars: vars.clone(), on_change, on_save }
                        },
                    }
                },
                BuilderTab::Watch => rsx! {
                    super::live_pane::WatchList { key: "watch-{draft.id}", draft: draft.clone(), on_change }
                },
                BuilderTab::Params => {
                    let path_vars = crate::core::sync_path_params(&draft.url, &draft.path_params);
                    let url_has_query = draft.url.contains('?');
                    rsx! {
                        div { class: "params-section",
                            KvEditor {
                                rows: draft.params.clone(),
                                vars: vars.clone(),
                                title: "Query Params",
                                has_menu: true,
                                on_var_edit,
                                on_change: move |rows| {
                                    let mut d = live_draft.peek().clone();
                                    d.params = rows;
                                    d.url = crate::core::build_url_with_params(&d.url, &d.params);
                                    live_draft.set(d.clone());
                                    on_change.call(d);
                                },
                                button {
                                    class: "menu-item",
                                    r#type: "button",
                                    title: "Add query values from the URL to the table, then rebuild the URL from the table",
                                    onclick: move |_| {
                                        let mut d = live_draft.peek().clone();
                                        if d.url.contains('?') {
                                            let (_, url_params) = crate::core::extract_url_query_params(&d.url);
                                            for up in url_params {
                                                if !d.params.iter().any(|p| p.key == up.key && p.value == up.value) {
                                                    d.params.push(up);
                                                }
                                            }
                                        }
                                        d.url = crate::core::build_url_with_params(&d.url, &d.params);
                                        on_change.call(d);
                                    },
                                    "Sync URL and params"
                                }
                                if url_has_query {
                                    button {
                                        class: "menu-item",
                                        r#type: "button",
                                        title: "Move ?query from the URL into the table and keep the base URL",
                                        onclick: move |_| {
                                            let mut d = live_draft.peek().clone();
                                            let (base_url, url_params) = crate::core::extract_url_query_params(&d.url);
                                            for up in url_params {
                                                if !d.params.iter().any(|p| p.key == up.key && p.value == up.value) {
                                                    d.params.push(up);
                                                }
                                            }
                                            d.url = base_url;
                                            on_change.call(d);
                                        },
                                        "Remove query from URL"
                                    }
                                }
                            }
                        }
                        if !path_vars.is_empty() {
                            {
                                let unset_count = path_vars
                                    .iter()
                                    .filter(|r| r.enabled && r.value.trim().is_empty())
                                    .count();
                                rsx! {
                                    div { class: "params-section", style: "margin-top: 18px;",
                                        div {
                                            style: "display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 6px;",
                                            div {
                                                style: "display: flex; align-items: center; gap: 8px;",
                                                div { class: "section-subtitle", style: "margin: 0;", "Path Variables" }
                                                if unset_count > 0 {
                                                    span {
                                                        class: "status-chip status-4xx",
                                                        style: "font-size: 10px; padding: 1px 6px;",
                                                        title: "One or more :param segments in the URL have no value yet",
                                                        "{unset_count} unset"
                                                    }
                                                }
                                            }
                                            span { class: "hint", style: "font-size: 11px;", "From :param segments in URL" }
                                        }
                                        table { class: "kv-table",
                                            thead {
                                                tr {
                                                    th { "Key" }
                                                    th { "Value" }
                                                    th { "Description" }
                                                }
                                            }
                                            tbody {
                                                for (i, row) in path_vars.iter().enumerate() {
                                                    tr { key: "pv-{row.key}-{i}",
                                                        td {
                                                            div {
                                                                class: "path-var-key-cell",
                                                                style: "display: flex; align-items: center; gap: 4px; padding: 6px 10px; font-family: var(--mono); font-size: var(--fs-body); font-weight: 600; color: var(--var-path-fg);",
                                                                span { style: "opacity: 0.65;", ":" }
                                                                span { "{row.key}" }
                                                                if row.enabled && row.value.trim().is_empty() {
                                                                    span {
                                                                        style: "width: 6px; height: 6px; border-radius: 50%; background: var(--warn, #f59e0b); margin-left: 4px; flex-shrink: 0;",
                                                                        title: "Unset path variable",
                                                                    }
                                                                }
                                                            }
                                                        }
                                                        td {
                                                            VarHoverInput {
                                                                class: "kv-var-input".to_string(),
                                                                value: row.value.clone(),
                                                                placeholder: format!("Value for :{}", row.key),
                                                                input_id: format!("np-path-val-{i}"),
                                                                vars: vars.clone(),
                                                                on_input: {
                                                                    let row_key = row.key.clone();
                                                                    move |val: String| {
                                                                        let mut d = live_draft.peek().clone();
                                                                        d.path_params = crate::core::sync_path_params(&d.url, &d.path_params);
                                                                        if let Some(r) = d.path_params.iter_mut().find(|r| r.key == row_key) {
                                                                            r.value = val;
                                                                        }
                                                                        live_draft.set(d.clone());
                                                                        on_change.call(d);
                                                                    }
                                                                },
                                                                on_var_edit,
                                                            }
                                                        }
                                                        td {
                                                            input {
                                                                r#type: "text",
                                                                class: "kv-desc-input",
                                                                placeholder: "Description",
                                                                value: "{row.description}",
                                                                oninput: {
                                                                    let row_key = row.key.clone();
                                                                    move |evt: Event<FormData>| {
                                                                        let mut d = live_draft.peek().clone();
                                                                        d.path_params = crate::core::sync_path_params(&d.url, &d.path_params);
                                                                        if let Some(r) = d.path_params.iter_mut().find(|r| r.key == row_key) {
                                                                            r.description = evt.value();
                                                                        }
                                                                        live_draft.set(d.clone());
                                                                        on_change.call(d);
                                                                    }
                                                                },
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
                    }
                },
                BuilderTab::Headers => rsx! {
                    KvEditor {
                        rows: draft.headers.clone(),
                        vars: vars.clone(),
                        title: "Headers",
                        is_headers: true,
                        protocol: Some(draft.protocol),
                        body_mode: Some(draft.body_mode),
                        raw_language: draft.raw_language,
                        on_var_edit,
                        on_change: move |rows| {
                            let mut d = live_draft.peek().clone();
                            d.headers = rows;
                            live_draft.set(d.clone());
                            on_change.call(d);
                        }
                    }
                },
                BuilderTab::Body => rsx! {
                    BodyEditor {
                        key: "body-{draft.id}",
                        mode: draft.body_mode,
                        body: draft.body.clone(),
                        binary_path: draft.binary_path.clone(),
                        urlencoded: draft.body_urlencoded.clone(),
                        formdata: draft.body_formdata.clone(),
                        graphql_query: draft.graphql_query.clone(),
                        graphql_variables: draft.graphql_variables.clone(),
                        endpoint_url: vars.resolve_string(&draft.url),
                        request_headers: draft
                            .headers
                            .iter()
                            .filter(|h| h.enabled && !h.key.trim().is_empty())
                            .map(|h| (vars.resolve_string(&h.key), vars.resolve_string(&h.value)))
                            .collect(),
                        vars: vars.clone(),
                        data_root: data_root.clone(),
                        on_var_edit,
                        on_beautify_error,
                        raw_language: draft.raw_language,
                        on_language: move |language| {
                            let mut d = live_draft.peek().clone();
                            d.raw_language = language;
                            live_draft.set(d.clone());
                            on_change.call(d);
                        },
                        graphql_operation: draft.graphql_operation.clone(),
                        on_operation: move |name| {
                            let mut d = live_draft.peek().clone();
                            d.graphql_operation = name;
                            live_draft.set(d.clone());
                            on_change.call(d);
                        },
                        on_change: move |(mode, body, binary_path, urlencoded, formdata, gql_q, gql_v)| {
                            let mut d = live_draft.peek().clone();
                            d.body_mode = mode;
                            d.body = body;
                            d.binary_path = binary_path;
                            d.body_urlencoded = urlencoded;
                            d.body_formdata = formdata;
                            d.graphql_query = gql_q;
                            d.graphql_variables = gql_v;
                            live_draft.set(d.clone());
                            on_change.call(d);
                        }
                    }
                },
                BuilderTab::Auth => rsx! {
                    AuthEditor {
                        auth: draft.auth.clone(),
                        ancestor_origin: ancestor_origin.clone(),
                        vars: Some(vars.clone()),
                        on_var_edit: Some(on_var_edit),
                        on_edit_parent_auth,
                        on_change: move |auth| {
                            let mut d = live_draft.peek().clone();
                            d.auth = auth;
                            live_draft.set(d.clone());
                            on_change.call(d);
                        }
                    }
                },
                BuilderTab::Tests => rsx! {
                    super::AssertionsEditor {
                        assertions: draft.assertions.clone(),
                        on_change: move |list| {
                            let mut d = live_draft.peek().clone();
                            d.assertions = list;
                            live_draft.set(d.clone());
                            on_change.call(d);
                        }
                    }
                },
                BuilderTab::Scripts => rsx! {
                    ScriptsEditor {
                        key: "scripts-{draft.id}",
                        pre: draft.pre_request_script.clone(),
                        test: draft.test_script.clone(),
                        vars: vars.clone(),
                        on_change: move |(pre, test)| {
                            let mut d = live_draft.peek().clone();
                            d.pre_request_script = pre;
                            d.test_script = test;
                            live_draft.set(d.clone());
                            on_change.call(d);
                        }
                    }
                },
                BuilderTab::Docs => rsx! {
                    div {
                        key: "docs-{draft.id}",
                        style: "display: contents;",
                        super::description_editor::DescriptionEditor {
                            id: "request-{draft.id}",
                            value: draft.description.clone(),
                            placeholder: "Describe this request. Markdown works here.",
                            on_change: move |text: String| {
                                let mut d = live_draft.peek().clone();
                                d.description = text;
                                live_draft.set(d.clone());
                                on_change.call(d);
                            }
                        }
                    }
                },
                BuilderTab::Settings => rsx! {
                    if draft.protocol != RequestProtocol::Http {
                        super::live_pane::LiveSettingsForm { key: "live-settings-{draft.id}", draft: draft.clone(), on_change }
                    }
                    RequestSettingsEditor {
                        settings: draft.settings.clone(),
                        on_change: move |settings| {
                            let mut d = live_draft.peek().clone();
                            d.settings = settings;
                            live_draft.set(d.clone());
                            on_change.call(d);
                        }
                    }
                },
            }
        }
    }
}

fn protocol_meta(p: RequestProtocol) -> (&'static str, &'static str) {
    match p {
        RequestProtocol::Http => ("HTTP", "REST & GraphQL"),
        RequestProtocol::WebSocket => ("WS", "Bi-directional stream"),
        RequestProtocol::Grpc => ("gRPC", "Protobuf RPC"),
        RequestProtocol::Sse => ("SSE", "Server-Sent Events"),
        RequestProtocol::GraphqlWs => ("GQL", "GraphQL subscriptions"),
        RequestProtocol::Mqtt => ("MQTT", "Pub/Sub broker"),
        RequestProtocol::SocketIo => ("SIO", "Event rooms"),
        RequestProtocol::Mcp => ("MCP", "Model Context tools"),
    }
}

fn method_hint(m: HttpMethod) -> &'static str {
    match m {
        HttpMethod::Get => "Fetch resource",
        HttpMethod::Post => "Create / submit",
        HttpMethod::Put => "Replace resource",
        HttpMethod::Patch => "Partial update",
        HttpMethod::Delete => "Remove resource",
        HttpMethod::Head => "Headers only",
        HttpMethod::Options => "CORS / capabilities",
    }
}

fn protocol_class(p: RequestProtocol) -> &'static str {
    match p {
        RequestProtocol::Http => "http",
        RequestProtocol::WebSocket => "websocket",
        RequestProtocol::Grpc => "grpc",
        RequestProtocol::Mqtt => "mqtt",
        RequestProtocol::Mcp => "mcp",
        RequestProtocol::SocketIo => "socketio",
        RequestProtocol::Sse => "sse",
        RequestProtocol::GraphqlWs => "graphqlws",
    }
}

fn method_class_name(m: HttpMethod) -> &'static str {
    match m {
        HttpMethod::Get => "get",
        HttpMethod::Post => "post",
        HttpMethod::Put => "put",
        HttpMethod::Patch => "patch",
        HttpMethod::Delete => "delete",
        HttpMethod::Head => "head",
        HttpMethod::Options => "options",
    }
}

fn try_beautify_with_feedback(
    raw: &str,
    apply: impl FnOnce(String),
    on_error: &Option<EventHandler<String>>,
) {
    match crate::core::format_json_body(raw) {
        Ok(pretty) => apply(pretty),
        Err(err) => {
            if let Some(cb) = on_error {
                cb.call(err);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct SseParsedMeta {
    state: String,
    status: u16,
    status_text: String,
    connect_ms: Option<u64>,
    elapsed_ms: u64,
    ttfb_ms: Option<u64>,
    count: usize,
    warning: Option<String>,
    method: String,
    url: String,
}

#[derive(Clone, Debug, PartialEq)]
struct SseParsedEvent {
    index: usize,
    event: String,
    id: String,
    elapsed_ms: u64,
    data: String,
}

fn parse_sse_log(protocol_log: &[String]) -> (Option<SseParsedMeta>, Vec<SseParsedEvent>, Option<String>) {
    let mut meta = None;
    let mut events = Vec::new();
    let mut err_msg = None;

    for line in protocol_log {
        if let Some(raw) = line.strip_prefix("SSE_META:") {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) {
                let status = v.get("status").and_then(|x| x.as_u64()).unwrap_or(200) as u16;
                let default_state = if status == 0 { "connecting" } else { "completed" };
                meta = Some(SseParsedMeta {
                    state: v
                        .get("state")
                        .and_then(|x| x.as_str())
                        .unwrap_or(default_state)
                        .to_string(),
                    status,
                    status_text: v.get("status_text").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    connect_ms: v.get("connect_ms").and_then(|x| x.as_u64()),
                    elapsed_ms: v.get("elapsed_ms").and_then(|x| x.as_u64()).unwrap_or(0),
                    ttfb_ms: v.get("ttfb_ms").and_then(|x| x.as_u64()),
                    count: v.get("count").and_then(|x| x.as_u64()).unwrap_or(0) as usize,
                    warning: v.get("warning").and_then(|x| x.as_str()).map(|s| s.to_string()),
                    method: v.get("method").and_then(|x| x.as_str()).unwrap_or("GET").to_string(),
                    url: v.get("url").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                });
            }
        } else if let Some(raw) = line.strip_prefix("SSE_EVENT:") {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) {
                events.push(SseParsedEvent {
                    index: v.get("index").and_then(|x| x.as_u64()).unwrap_or((events.len() + 1) as u64) as usize,
                    event: v.get("event").and_then(|x| x.as_str()).unwrap_or("message").to_string(),
                    id: v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    elapsed_ms: v.get("elapsed_ms").and_then(|x| x.as_u64()).unwrap_or(0),
                    data: v.get("data").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                });
            }
        } else if let Some(raw) = line.strip_prefix("SSE_ERR:") {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) {
                err_msg = v.get("error").and_then(|x| x.as_str()).map(|s| s.to_string());
            } else {
                err_msg = Some(raw.to_string());
            }
        } else if err_msg.is_none() && !line.trim().is_empty() && meta.is_none() {
            err_msg = Some(line.clone());
        }
    }

    (meta, events, err_msg)
}

fn extract_ai_delta_text(data: &str) -> Option<String> {
    let trimmed = data.trim();
    if trimmed.is_empty() || trimmed == "[DONE]" {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    for ptr in [
        "/choices/0/delta/content",
        "/choices/0/delta/reasoning_content",
        "/choices/0/text",
        "/delta/text",
        "/message/content",
        "/response",
        "/content/0/text",
        "/token",
        "/text",
    ] {
        if let Some(s) = v.pointer(ptr).and_then(|x| x.as_str()) {
            if !s.is_empty() {
                return Some(s.to_string());
            }
        }
    }
    None
}

fn format_sse_data_display(data: &str) -> (String, bool) {
    let t = data.trim();
    if (t.starts_with('{') || t.starts_with('[')) && t != "[DONE]" {
        if let Some(pretty) = crate::core::beautify_json_body(t) {
            return (pretty, true);
        }
    }
    (data.to_string(), false)
}

#[component]
fn SseWorkbench(
    draft: RequestDraft,
    vars: Option<VariableContext>,
    sending: bool,
    protocol_log: Vec<String>,
    on_change: EventHandler<RequestDraft>,
    on_protocol_action: EventHandler<String>,
    #[props(default)] on_beautify_error: Option<EventHandler<String>>,
) -> Element {
    let mut live_draft = use_signal(|| draft.clone());
    if *live_draft.peek() != draft {
        live_draft.set(draft.clone());
    }
    let mut max_events = use_signal(|| 40usize);
    let mut timeout_secs = use_signal(|| 20u64);
    let mut event_filter = use_signal(String::new);
    let mut raw_view = use_signal(|| false);
    let mut copied_assembled = use_signal(|| false);

    let (meta_opt, events, err_opt) = parse_sse_log(&protocol_log);
    let has_done = events.iter().any(|e| e.data.trim() == "[DONE]");

    let assembled_ai_text: String = events
        .iter()
        .filter_map(|e| extract_ai_delta_text(&e.data))
        .collect();

    let filter_lc = event_filter().trim().to_ascii_lowercase();
    let filtered_events: Vec<&SseParsedEvent> = events
        .iter()
        .filter(|e| {
            filter_lc.is_empty()
                || e.event.to_ascii_lowercase().contains(&filter_lc)
                || e.data.to_ascii_lowercase().contains(&filter_lc)
                || e.id.to_ascii_lowercase().contains(&filter_lc)
        })
        .collect();

    let show_body_editor = draft.method != HttpMethod::Get && draft.method != HttpMethod::Head;
    let vctx = vars.unwrap_or_default();

    rsx! {
        div { class: "sse-workbench",
            div { class: "sse-control-bar",
                div { class: "sse-control-left",
                    span { class: "sse-proto-badge", "SSE STREAM" }
                    span { class: "sse-method-pill", "{draft.method}" }
                    span { class: "sse-hint-inline",
                        if show_body_editor {
                            "Streaming HTTP {draft.method} (AI / API JSON body + EventSource frames)"
                        } else {
                            "EventSource GET stream — switch method above to POST for AI / LLM streaming APIs"
                        }
                    }
                }
                div { class: "sse-control-right",
                    label { class: "sse-inline-field",
                        span { "Max events" }
                        SelectMenu {
                            class: "sse-compact-select".to_string(),
                            value: max_events().to_string(),
                            on_change: move |v: String| {
                                if let Ok(v) = v.parse::<usize>() {
                                    max_events.set(v);
                                }
                            },
                            options: ["20", "40", "100", "250"].map(|n| SelectOption::new(n, n)).to_vec(),
                        }
                    }
                    label { class: "sse-inline-field",
                        span { "Timeout" }
                        SelectMenu {
                            class: "sse-compact-select".to_string(),
                            value: timeout_secs().to_string(),
                            on_change: move |v: String| {
                                if let Ok(v) = v.parse::<u64>() {
                                    timeout_secs.set(v);
                                }
                            },
                            options: ["15", "20", "45", "90"].map(|n| SelectOption::new(n, format!("{n}s"))).to_vec(),
                        }
                    }
                    button {
                        class: if sending { "btn btn-ghost btn-cancel sse-stream-btn" } else { "btn btn-send sse-stream-btn" },
                        r#type: "button",
                        onclick: move |_| {
                            if sending {
                                on_protocol_action.call("sse_stop".into());
                            } else {
                                on_protocol_action.call(format!(
                                    "sse_listen:{}:{}",
                                    max_events(),
                                    timeout_secs() * 1000
                                ));
                            }
                        },
                        if sending { "Disconnect" } else { "Connect & Stream" }
                    }
                }
            }

            if show_body_editor {
                div { class: "sse-body-card",
                    div { class: "body-editor-toolbar",
                        div { class: "body-editor-tools-left",
                            span { class: "sse-section-title", "JSON Stream Request Payload" }
                            button {
                                class: "btn btn-sm btn-ghost",
                                r#type: "button",
                                title: "Insert OpenAI-compatible AI streaming request body",
                                onclick: {
                                    let draft = draft.clone();
                                    move |_| {
                                        let mut d = draft.clone();
                                        d.body_mode = BodyMode::Raw;
                                        d.body = "{\n  \"model\": \"gpt-4o-mini\",\n  \"stream\": true,\n  \"messages\": [\n    { \"role\": \"user\", \"content\": \"Hello!\" }\n  ]\n}".to_string();
                                        on_change.call(d);
                                    }
                                },
                                "✨ AI Stream Template"
                            }
                            button {
                                class: "btn btn-sm btn-ghost",
                                r#type: "button",
                                title: "Format and indent JSON body",
                                onclick: {
                                    let draft = draft.clone();
                                    move |_| {
                                        try_beautify_with_feedback(
                                            &draft.body,
                                            |pretty| {
                                                let mut d = draft.clone();
                                                d.body_mode = BodyMode::Raw;
                                                d.body = pretty;
                                                on_change.call(d);
                                            },
                                            &on_beautify_error,
                                        );
                                    }
                                },
                                "Beautify JSON"
                            }
                        }
                        div { class: "body-editor-tools-right",
                            match crate::core::lint_json_body(&draft.body) {
                                Ok(()) if !draft.body.trim().is_empty() => rsx! {
                                    span { class: "json-lint-badge json-lint-ok", "✓ Valid JSON" }
                                },
                                Err((line, col, msg)) => rsx! {
                                    span {
                                        class: "json-lint-badge json-lint-err",
                                        title: "Line {line}, Column {col}: {msg}",
                                        "⚠ Ln {line}, Col {col}: {msg}"
                                    }
                                },
                                _ => rsx! {}
                            }
                        }
                    }
                    MultilineCodeField {
                        key: "sse-body-{draft.id}",
                        class: "body-editor sse-body-editor".to_string(),
                        value: draft.body.clone(),
                        placeholder: "{\"stream\": true, \"messages\": [...]}".to_string(),
                        rows: Some("5"),
                        vars: Some(vctx),
                        syntax: EditorSyntax::Json,
                        on_change: move |text: String| {
                            let mut d = live_draft.peek().clone();
                            d.body_mode = BodyMode::Raw;
                            d.body = text;
                            live_draft.set(d.clone());
                            on_change.call(d);
                        }
                    }
                }
            }

            if let Some(ref err) = err_opt {
                div { class: "sse-error-card",
                    div { class: "sse-error-head", "⚠ SSE Stream Error" }
                    pre { class: "sse-error-body", "{err}" }
                    p { class: "sse-error-tip",
                        "Tip: Check HTTP method (GET vs POST for AI APIs), Authorization header, and Headers tab defaults (Accept: text/event-stream)."
                    }
                }
            }

            if let Some(ref meta) = meta_opt {
                div { class: "sse-telemetry-strip",
                    if meta.state == "connecting" || meta.status == 0 {
                        span { class: "sse-chip", "◌ Connecting…" }
                        if !meta.url.is_empty() {
                            span { class: "sse-chip", "{meta.method} {meta.url}" }
                        }
                    } else {
                        span { class: "sse-chip sse-chip-ok",
                            if sending {
                                "● Connected · HTTP {meta.status} {meta.status_text}"
                            } else {
                                "✓ Connected · HTTP {meta.status} {meta.status_text}"
                            }
                        }
                        if let Some(cms) = meta.connect_ms {
                            span { class: "sse-chip", "Handshake {cms} ms" }
                        }
                        span { class: "sse-chip", "{meta.count} events" }
                        if let Some(ttfb) = meta.ttfb_ms {
                            span { class: "sse-chip", "First event {ttfb} ms" }
                        }
                        if !sending {
                            span { class: "sse-chip", "Total {meta.elapsed_ms} ms" }
                        }
                        if has_done {
                            span { class: "sse-chip sse-chip-done", "✓ [DONE]" }
                        }
                        if let Some(ref w) = meta.warning {
                            span { class: "sse-chip sse-chip-warn", "⚠ {w}" }
                        }
                    }
                }
                if err_opt.is_none() && events.is_empty() {
                    if meta.state == "connecting" || meta.status == 0 {
                        div { class: "sse-connected-card connecting",
                            div { class: "sse-connected-head", "◌ Connecting to SSE Endpoint…" }
                            p { class: "sse-connected-sub",
                                "Waiting for HTTP response headers from {meta.url}…"
                            }
                        }
                    } else {
                        div { class: "sse-connected-card",
                            div { class: "sse-connected-head",
                                if sending {
                                    "✓ Connection Successful (HTTP {meta.status} {meta.status_text}) — Listening for Events…"
                                } else {
                                    "✓ Connection Successful (HTTP {meta.status} {meta.status_text})"
                                }
                            }
                            p { class: "sse-connected-sub",
                                if sending {
                                    "Connected to {meta.url}. Stream is open and incoming Server-Sent Events will appear live below."
                                } else if let Some(ref w) = meta.warning {
                                    "{w}"
                                } else {
                                    "Connected to {meta.url}; stream closed cleanly with 0 events."
                                }
                            }
                        }
                    }
                }
            }

            if !assembled_ai_text.is_empty() {
                div { class: "sse-ai-preview-card",
                    div { class: "sse-ai-preview-head",
                        span { class: "sse-ai-preview-title", "✨ Assembled AI Stream Output" }
                        button {
                            class: "console-btn-text",
                            r#type: "button",
                            onclick: {
                                let txt = assembled_ai_text.clone();
                                move |_| {
                                    crate::ui::copy_to_clipboard(&txt);
                                    copied_assembled.set(true);
                                    spawn(async move {
                                        tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
                                        copied_assembled.set(false);
                                    });
                                }
                            },
                            if copied_assembled() { "✓ Copied" } else { "Copy Text" }
                        }
                    }
                    pre { class: "sse-ai-preview-body", "{assembled_ai_text}" }
                }
            }

            if !events.is_empty() {
                div { class: "sse-events-toolbar",
                    span { class: "sse-section-title", "Events ({filtered_events.len()} / {events.len()})" }
                    div { class: "sse-events-tools-right",
                        input {
                            class: "sse-filter-input",
                            r#type: "text",
                            placeholder: "Filter event type or payload…",
                            value: "{event_filter()}",
                            oninput: move |evt| event_filter.set(evt.value()),
                        }
                        button {
                            class: if !raw_view() { "console-btn-text active" } else { "console-btn-text" },
                            r#type: "button",
                            onclick: move |_| raw_view.set(false),
                            "Cards"
                        }
                        button {
                            class: if raw_view() { "console-btn-text active" } else { "console-btn-text" },
                            r#type: "button",
                            onclick: move |_| raw_view.set(true),
                            "Raw"
                        }
                    }
                }
                if raw_view() {
                    pre { class: "sse-raw-stream",
                        for ev in &filtered_events {
                            if !ev.id.is_empty() {
                                "id: {ev.id}\n"
                            }
                            "event: {ev.event}\ndata: {ev.data}\n\n"
                        }
                    }
                } else {
                    div { class: "sse-event-list",
                        for (ev_i, ev) in filtered_events.iter().enumerate() {
                            {
                                let (formatted, is_json) = format_sse_data_display(&ev.data);
                                let payload_copy = ev.data.clone();
                                rsx! {
                                    div { key: "sse-ev-{ev.index}-{ev_i}", class: "sse-event-card",
                                        div { class: "sse-event-card-head",
                                            span { class: "sse-ev-idx", "#{ev.index}" }
                                            span { class: "sse-ev-type", "{ev.event}" }
                                            if !ev.id.is_empty() {
                                                span { class: "sse-ev-id", "id: {ev.id}" }
                                            }
                                            span { class: "sse-ev-time", "+{ev.elapsed_ms} ms" }
                                            if is_json {
                                                span { class: "sse-ev-json-tag", "JSON" }
                                            }
                                            button {
                                                class: "console-btn-text sse-copy-ev-btn",
                                                r#type: "button",
                                                title: "Copy event payload",
                                                onclick: move |_| {
                                                    crate::ui::copy_to_clipboard(&payload_copy);
                                                },
                                                "Copy"
                                            }
                                        }
                                        pre { class: "sse-event-card-data", "{formatted}" }
                                    }
                                }
                            }
                        }
                    }
                }
            } else if err_opt.is_none() && meta_opt.is_none() && !sending {
                super::EmptyState {
                    class: "sse-empty-state".to_string(),
                    title: "Ready to stream Server-Sent Events".to_string(),
                    description: "Set URL & Headers above (e.g. Authorization: Bearer {{token}}), pick GET or POST (JSON body for AI endpoints), then click Stream / Connect & Stream.".to_string(),
                }
            }
        }
    }
}

fn key_values_to_raw(rows: &[KeyValue]) -> String {
    let mut out = String::new();
    for r in rows {
        if r.key.is_empty() && r.value.is_empty() {
            continue;
        }
        if !r.enabled {
            out.push_str("// ");
        }
        out.push_str(&r.key);
        out.push_str(": ");
        out.push_str(&r.value);
        out.push('\n');
    }
    out
}

fn raw_to_key_values(raw: &str) -> Vec<KeyValue> {
    let mut rows = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let (enabled, text) = if let Some(stripped) = t.strip_prefix("//") {
            (false, stripped.trim_start())
        } else {
            (true, t)
        };
        let (k, v) = if let Some((k, v)) = text.split_once(':') {
            (k.trim(), v.trim())
        } else if let Some((k, v)) = text.split_once('=') {
            (k.trim(), v.trim())
        } else {
            (text.trim(), "")
        };
        let mut kv = KeyValue::new(k, v);
        kv.enabled = enabled;
        rows.push(kv);
    }
    ensure_trailing_empty(&mut rows);
    rows
}

const HEADER_NAME_SUGGESTIONS: &[&str] = &[
    "Accept",
    "Accept-Encoding",
    "Accept-Language",
    "Authorization",
    "Cache-Control",
    "Connection",
    "Content-Type",
    "Cookie",
    "If-Modified-Since",
    "If-None-Match",
    "Last-Event-ID",
    "OpenAI-Beta",
    "OpenAI-Organization",
    "Origin",
    "Pragma",
    "Referer",
    "User-Agent",
    "X-Api-Key",
    "X-Correlation-ID",
    "X-Forwarded-For",
    "X-Request-ID",
    "anthropic-version",
];

fn header_name_suggestions(query: &str) -> Vec<&'static str> {
    let q = query.trim().to_ascii_lowercase();
    let mut matches: Vec<&'static str> = HEADER_NAME_SUGGESTIONS
        .iter()
        .copied()
        .filter(|h| q.is_empty() || h.to_ascii_lowercase().contains(&q))
        .collect();
    matches.truncate(8);
    matches
}

fn header_value_suggestions(key: &str, query: &str) -> Vec<&'static str> {
    let candidates: &[&str] = match key.trim().to_ascii_lowercase().as_str() {
        "accept" => &[
            "text/event-stream",
            "application/json",
            "*/*",
            "text/plain",
            "application/xml",
        ],
        "content-type" => &[
            "application/json",
            "application/json; charset=utf-8",
            "application/x-www-form-urlencoded",
            "multipart/form-data",
            "text/plain",
            "application/grpc",
            "text/event-stream",
        ],
        "authorization" => &[
            "Bearer {{token}}",
            "Bearer {{api_key}}",
            "Basic {{credentials}}",
            "ApiKey {{api_key}}",
        ],
        "accept-encoding" => &["identity", "gzip, deflate, br", "gzip"],
        "cache-control" => &["no-cache", "no-store", "max-age=0"],
        "connection" => &["keep-alive", "Upgrade", "close"],
        "user-agent" => &[crate::core::APP_USER_AGENT, "curl/8.6.0", "Mozilla/5.0"],
        "anthropic-version" => &["2023-06-01", "2023-01-01"],
        "openai-beta" => &["assistants=v2", "realtime=v1"],
        "x-api-key" => &["{{api_key}}", "{{token}}"],
        _ => &[],
    };
    let q = query.trim().to_ascii_lowercase();
    candidates
        .iter()
        .copied()
        .filter(|v| q.is_empty() || v.to_ascii_lowercase().contains(&q))
        .take(7)
        .collect()
}

fn effective_auto_headers(
    proto: RequestProtocol,
    body_mode: Option<BodyMode>,
    raw_language: RawLanguage,
) -> Vec<(&'static str, &'static str)> {
    let mut out = proto.auto_generated_headers().to_vec();
    if proto == RequestProtocol::Http {
        if let Some(bm) = body_mode {
            let ct = match bm {
                BodyMode::Raw => Some(raw_language.content_type()),
                BodyMode::Graphql => Some("application/json"),
                BodyMode::Urlencoded => Some("application/x-www-form-urlencoded"),
                BodyMode::FormData => Some("multipart/form-data"),
                BodyMode::Binary => Some("application/octet-stream"),
                BodyMode::None => None,
            };
            if let Some(ct_val) = ct {
                if !out.iter().any(|(k, _)| k.eq_ignore_ascii_case("Content-Type")) {
                    out.push(("Content-Type", ct_val));
                }
            }
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HdrAcTarget {
    Key(usize),
    Value(usize),
}

#[component]
pub(crate) fn KvEditor(
    rows: Vec<KeyValue>,
    vars: VariableContext,
    /// Heading above the table; empty for no heading.
    #[props(default)] title: &'static str,
    #[props(default)] is_headers: bool,
    #[props(default)] protocol: Option<RequestProtocol>,
    #[props(default)] body_mode: Option<BodyMode>,
    #[props(default)] raw_language: RawLanguage,
    on_var_edit: EventHandler<VarEditEvent>,
    on_change: EventHandler<Vec<KeyValue>>,
    #[props(default)] has_menu: bool,
    /// Extra items for the table's ⋯ menu; set `has_menu` with them.
    children: Element,
) -> Element {
    // There is always an empty row to type into.
    let mut rows = rows;
    ensure_trailing_empty(&mut rows);
    let mut menu_open = use_signal(|| false);
    let mut bulk_base = use_signal(Vec::<KeyValue>::new);
    let mut bulk_mode = use_signal(|| false);
    let mut bulk_text = use_signal(String::new);
    let mut show_system_headers = use_signal(|| false);
    let mut ac_target = use_signal(|| None::<HdrAcTarget>);
    let mut ac_selected = use_signal(|| 0usize);
    let mut live_rows = use_signal(|| rows.clone());
    if *live_rows.peek() != rows {
        live_rows.set(rows.clone());
    }

    let proto = protocol.unwrap_or(RequestProtocol::Http);
    let auto_headers = if is_headers {
        effective_auto_headers(proto, body_mode, raw_language)
    } else {
        Vec::new()
    };
    let auto_count = auto_headers.len();
    let mut toggle_bulk = move || {
        menu_open.set(false);
        if bulk_mode() {
            bulk_mode.set(false);
        } else {
            let base = live_rows.peek().clone();
            bulk_text.set(key_values_to_raw(&base));
            bulk_base.set(base);
            bulk_mode.set(true);
        }
    };

    rsx! {
        if !title.is_empty() || auto_count > 0 || bulk_mode() {
            div { class: "kv-toolbar",
                span { class: "kv-title", "{title}" }
                if auto_count > 0 && !bulk_mode() {
                    button {
                        class: "system-headers-toggle",
                        r#type: "button",
                        aria_pressed: if show_system_headers() { "true" } else { "false" },
                        title: "Headers added automatically when the request is sent",
                        onclick: move |_| show_system_headers.set(!show_system_headers()),
                        super::icons::ActionIcon { name: "eye", size: 13 }
                        if show_system_headers() { "Hide auto-generated headers" } else { "{auto_count} hidden" }
                    }
                }
                if bulk_mode() {
                    button {
                        class: "link-btn kv-bulk-exit",
                        r#type: "button",
                        onclick: move |_| toggle_bulk(),
                        "Key-Value Edit"
                    }
                }
            }
        }
        if bulk_mode() {
            textarea {
                class: "bulk-edit-textarea",
                rows: 8,
                placeholder: "key: value\n// disabled_key: value",
                value: "{bulk_text()}",
                oninput: move |evt: Event<FormData>| {
                    let val = evt.value();
                    bulk_text.set(val.clone());
                    let mut next = raw_to_key_values(&val);
                    crate::core::carry_descriptions(&mut next, &bulk_base.peek());
                    on_change.call(next);
                }
            }
        } else {
            table { class: "kv-table",
                thead {
                    tr {
                        th { class: "kv-col-check", "" }
                        th { "Key" }
                        th { "Value" }
                        th { "Description" }
                        th { class: "kv-col-action",
                            div { class: "kv-head-tools picker-wrap",
                                button {
                                    r#type: "button",
                                    class: "kv-bulk-btn",
                                    onclick: move |_| toggle_bulk(),
                                    "Bulk Edit"
                                }
                                if has_menu {
                                    button {
                                        r#type: "button",
                                        class: "btn-icon",
                                        title: "More table options",
                                        aria_label: "More table options",
                                        onclick: move |_| menu_open.set(!menu_open()),
                                        super::icons::ActionIcon { name: "more", size: 14 }
                                    }
                                }
                                if menu_open() {
                                    DismissBackdrop { z_index: 900, on_dismiss: move |_| menu_open.set(false) }
                                    div {
                                        class: "picker-menu req-menu",
                                        onclick: move |_| menu_open.set(false),
                                        {children}
                                    }
                                }
                            }
                        }
                    }
                }
                tbody {
                    if is_headers && show_system_headers() {
                        for (ai, (k, v)) in auto_headers.iter().copied().enumerate() {
                            {
                                let overridden = rows.iter().any(|r| {
                                    r.enabled && !r.key.trim().is_empty() && r.key.trim().eq_ignore_ascii_case(k)
                                });
                                rsx! {
                                    tr {
                                        key: "auto-{ai}-{k}",
                                        class: if overridden { "system-header-row overridden" } else { "system-header-row" },
                                        td { class: "kv-col-check",
                                            span {
                                                class: if overridden { "kv-auto-badge overridden" } else { "kv-auto-badge" },
                                                title: if overridden { "Overridden by custom header row below" } else { "Default header automatically applied for {proto}" },
                                                if overridden { "OVER" } else { "AUTO" }
                                            }
                                        }
                                        td {
                                            input {
                                                r#type: "text",
                                                readonly: true,
                                                value: "{k}",
                                                title: "Default header for {proto}",
                                            }
                                        }
                                        td {
                                            input {
                                                r#type: "text",
                                                readonly: true,
                                                value: "{v}",
                                                title: "Default value for {proto}",
                                            }
                                        }
                                        td {
                                            span { class: "kv-auto-note", "Added automatically" }
                                        }
                                        td { class: "kv-col-action",
                                            button {
                                                class: "kv-override-btn",
                                                r#type: "button",
                                                title: "Copy default header into editable table to customize",
                                                disabled: overridden,
                                                onclick: move |_| {
                                                    let mut next = live_rows.peek().clone();
                                                    if !next.iter().any(|r| r.key.trim().eq_ignore_ascii_case(k)) {
                                                        let pos = if next.last().map(|r| r.key.is_empty() && r.value.is_empty()).unwrap_or(false) {
                                                            next.len() - 1
                                                        } else {
                                                            next.len()
                                                        };
                                                        next.insert(pos, KeyValue::new(k, v));
                                                        ensure_trailing_empty(&mut next);
                                                        live_rows.set(next.clone());
                                                        on_change.call(next);
                                                    }
                                                },
                                                if overridden { "Active" } else { "Override" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    for (i, row) in rows.iter().enumerate() {
                        {
                            let is_trailing_empty = i + 1 == rows.len();
                            let key_suggestions = if is_headers && ac_target() == Some(HdrAcTarget::Key(i)) {
                                header_name_suggestions(&row.key)
                            } else {
                                Vec::new()
                            };
                            let val_suggestions = if is_headers
                                && ac_target() == Some(HdrAcTarget::Value(i))
                                && !row.value.contains("{{")
                            {
                                header_value_suggestions(&row.key, &row.value)
                            } else {
                                Vec::new()
                            };
                            let cur_ac_sel = ac_selected();
                            rsx! {
                                tr {
                                    key: "kv-{i}",
                                    class: if !row.enabled { "kv-row-disabled" } else { "" },
                                    td { class: "kv-col-check",
                                        if !is_trailing_empty {
                                            input {
                                                r#type: "checkbox",
                                                checked: row.enabled,
                                                title: if row.enabled { "Disable row" } else { "Enable row" },
                                                onchange: move |evt: Event<FormData>| {
                                                    let mut next = live_rows.peek().clone();
                                                    if let Some(r) = next.get_mut(i) {
                                                        r.enabled = evt.checked();
                                                    }
                                                    live_rows.set(next.clone());
                                                    on_change.call(next);
                                                }
                                            }
                                        }
                                    }
                                    td {
                                        div { class: "kv-cell-ac-wrap",
                                            input {
                                                r#type: "text",
                                                placeholder: "Key",
                                                value: "{row.key}",
                                                onfocus: move |_| {
                                                    if is_headers {
                                                        ac_target.set(Some(HdrAcTarget::Key(i)));
                                                        ac_selected.set(0);
                                                    }
                                                },
                                                onblur: move |_| {
                                                    if ac_target() == Some(HdrAcTarget::Key(i)) {
                                                        ac_target.set(None);
                                                    }
                                                },
                                                onkeydown: {
                                                    let suggestions = key_suggestions.clone();
                                                    move |evt: Event<KeyboardData>| {
                                                        if suggestions.is_empty() {
                                                            return;
                                                        }
                                                        match evt.key() {
                                                            Key::ArrowDown => {
                                                                evt.prevent_default();
                                                                ac_selected.set((ac_selected() + 1) % suggestions.len());
                                                            }
                                                            Key::ArrowUp => {
                                                                evt.prevent_default();
                                                                let n = suggestions.len();
                                                                ac_selected.set((ac_selected() + n - 1) % n);
                                                            }
                                                            Key::Enter | Key::Tab => {
                                                                if let Some(&picked) = suggestions.get(ac_selected()) {
                                                                    if evt.key() == Key::Enter {
                                                                        evt.prevent_default();
                                                                    }
                                                                    let mut next = live_rows.peek().clone();
                                                                    if let Some(r) = next.get_mut(i) {
                                                                        r.key = picked.to_string();
                                                                    }
                                                                    ensure_trailing_empty(&mut next);
                                                                    live_rows.set(next.clone());
                                                                    on_change.call(next);
                                                                    ac_target.set(None);
                                                                }
                                                            }
                                                            Key::Escape => {
                                                                ac_target.set(None);
                                                            }
                                                            _ => {}
                                                        }
                                                    }
                                                },
                                                oninput: move |evt: Event<FormData>| {
                                                    let mut next = live_rows.peek().clone();
                                                    if let Some(r) = next.get_mut(i) {
                                                        r.key = evt.value();
                                                    }
                                                    ensure_trailing_empty(&mut next);
                                                    live_rows.set(next.clone());
                                                    on_change.call(next);
                                                    if is_headers {
                                                        ac_target.set(Some(HdrAcTarget::Key(i)));
                                                        ac_selected.set(0);
                                                    }
                                                }
                                            }
                                            if !key_suggestions.is_empty() {
                                                div {
                                                    class: "hdr-ac-menu",
                                                    onmousedown: move |evt| evt.prevent_default(),
                                                    for (s_idx, sug) in key_suggestions.iter().enumerate() {
                                                        button {
                                                            key: "hk-{i}-{sug}",
                                                            class: if s_idx == cur_ac_sel { "hdr-ac-item active" } else { "hdr-ac-item" },
                                                            r#type: "button",
                                                            onmousedown: {
                                                                let picked = (*sug).to_string();
                                                                move |evt| {
                                                                    evt.prevent_default();
                                                                    let mut next = live_rows.peek().clone();
                                                                    if let Some(r) = next.get_mut(i) {
                                                                        r.key = picked.clone();
                                                                    }
                                                                    ensure_trailing_empty(&mut next);
                                                                    live_rows.set(next.clone());
                                                                    on_change.call(next);
                                                                    ac_target.set(None);
                                                                }
                                                            },
                                                            span { "{sug}" }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    td {
                                        div { class: "kv-cell-ac-wrap kv-val-cell",
                                            div {
                                                style: "flex: 1 1 auto; min-width: 0;",
                                                onfocusin: move |_| {
                                                    if is_headers {
                                                        ac_target.set(Some(HdrAcTarget::Value(i)));
                                                        ac_selected.set(0);
                                                    }
                                                },
                                                onfocusout: move |_| {
                                                    if ac_target() == Some(HdrAcTarget::Value(i)) {
                                                        ac_target.set(None);
                                                    }
                                                },
                                                VarHoverInput {
                                                    class: "kv-var-input".to_string(),
                                                    value: row.value.clone(),
                                                    placeholder: "Value".to_string(),
                                                    input_id: format!("np-kv-val-{i}"),
                                                    vars: vars.clone(),
                                                    on_input: move |val: String| {
                                                        let mut next = live_rows.peek().clone();
                                                        if let Some(r) = next.get_mut(i) {
                                                            r.value = val;
                                                        }
                                                        ensure_trailing_empty(&mut next);
                                                        live_rows.set(next.clone());
                                                        on_change.call(next);
                                                        if is_headers {
                                                            ac_target.set(Some(HdrAcTarget::Value(i)));
                                                            ac_selected.set(0);
                                                        }
                                                    },
                                                    on_var_edit,
                                                }
                                            }
                                            if is_headers && !header_value_suggestions(&row.key, "").is_empty() {
                                                button {
                                                    class: "kv-ac-trigger-btn",
                                                    r#type: "button",
                                                    title: "Show suggested values for {row.key}",
                                                    onmousedown: move |evt| {
                                                        evt.prevent_default();
                                                        if ac_target() == Some(HdrAcTarget::Value(i)) {
                                                            ac_target.set(None);
                                                        } else {
                                                            ac_target.set(Some(HdrAcTarget::Value(i)));
                                                            ac_selected.set(0);
                                                        }
                                                    },
                                                    super::icons::ActionIcon { name: "chevron-down", size: 14 }
                                                }
                                            }
                                            if !val_suggestions.is_empty() {
                                                div {
                                                    class: "hdr-ac-menu",
                                                    onmousedown: move |evt| evt.prevent_default(),
                                                    for (s_idx, sug) in val_suggestions.iter().enumerate() {
                                                        button {
                                                            key: "hv-{i}-{sug}",
                                                            class: if s_idx == cur_ac_sel { "hdr-ac-item active" } else { "hdr-ac-item" },
                                                            r#type: "button",
                                                            onmousedown: {
                                                                let picked = (*sug).to_string();
                                                                move |evt| {
                                                                    evt.prevent_default();
                                                                    let mut next = live_rows.peek().clone();
                                                                    if let Some(r) = next.get_mut(i) {
                                                                        r.value = picked.clone();
                                                                    }
                                                                    ensure_trailing_empty(&mut next);
                                                                    live_rows.set(next.clone());
                                                                    on_change.call(next);
                                                                    ac_target.set(None);
                                                                }
                                                            },
                                                            span { "{sug}" }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    td {
                                        input {
                                            r#type: "text",
                                            class: "kv-desc-input",
                                            placeholder: "Description",
                                            value: "{row.description}",
                                            oninput: move |evt: Event<FormData>| {
                                                let mut next = live_rows.peek().clone();
                                                if let Some(r) = next.get_mut(i) {
                                                    r.description = evt.value();
                                                }
                                                ensure_trailing_empty(&mut next);
                                                live_rows.set(next.clone());
                                                on_change.call(next);
                                            }
                                        }
                                    }
                                    td { class: "kv-col-action",
                                        if !is_trailing_empty {
                                            button {
                                                class: "kv-delete-btn",
                                                r#type: "button",
                                                title: "Delete row",
                                                onclick: move |_| {
                                                    let mut next = live_rows.peek().clone();
                                                    if i < next.len() {
                                                        next.remove(i);
                                                    }
                                                    ensure_trailing_empty(&mut next);
                                                    live_rows.set(next.clone());
                                                    on_change.call(next);
                                                    ac_target.set(None);
                                                },
                                                super::icons::ActionIcon { name: "close", size: 13 }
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
    }
}

fn ensure_trailing_empty(rows: &mut Vec<KeyValue>) {
    let needs = rows
        .last()
        .map(|r| !r.key.is_empty() || !r.value.is_empty() || !r.description.is_empty())
        .unwrap_or(true);
    if needs {
        rows.push(KeyValue::new("", ""));
    }
}

type BodyChangePayload = (
    BodyMode,
    String,
    String,
    Vec<KeyValue>,
    Vec<FormDataField>,
    String,
    String,
);

#[component]
pub(crate) fn BodyEditor(
    mode: BodyMode,
    body: String,
    binary_path: String,
    urlencoded: Vec<KeyValue>,
    formdata: Vec<FormDataField>,
    graphql_query: String,
    graphql_variables: String,
    #[props(default)] endpoint_url: String,
    #[props(default)] request_headers: Vec<(String, String)>,
    vars: VariableContext,
    #[props(default)] data_root: String,
    on_var_edit: EventHandler<VarEditEvent>,
    #[props(default)] on_beautify_error: Option<EventHandler<String>>,
    #[props(default)] raw_language: RawLanguage,
    #[props(default)] on_language: Option<EventHandler<RawLanguage>>,
    #[props(default)] graphql_operation: String,
    #[props(default)] on_operation: Option<EventHandler<String>>,
    on_change: EventHandler<BodyChangePayload>,
) -> Element {
    let mut live_body = use_signal(|| (
        mode,
        body.clone(),
        binary_path.clone(),
        urlencoded.clone(),
        formdata.clone(),
        graphql_query.clone(),
        graphql_variables.clone(),
    ));
    let incoming_body = (
        mode,
        body.clone(),
        binary_path.clone(),
        urlencoded.clone(),
        formdata.clone(),
        graphql_query.clone(),
        graphql_variables.clone(),
    );
    if *live_body.peek() != incoming_body {
        live_body.set(incoming_body);
    }

    rsx! {
        div { class: "body-head",
            div { class: "body-kinds", role: "radiogroup", aria_label: "Body type",
                for (kind, label) in [
                    (BodyMode::None, "none"),
                    (BodyMode::FormData, "form-data"),
                    (BodyMode::Urlencoded, "x-www-form-urlencoded"),
                    (BodyMode::Raw, "raw"),
                    (BodyMode::Binary, "binary"),
                    (BodyMode::Graphql, "GraphQL"),
                ] {
                    label { key: "{label}", class: "body-kind",
                        input {
                            r#type: "radio",
                            name: "body-kind",
                            checked: mode == kind,
                            onchange: move |_| {
                                let mut cur = live_body.peek().clone();
                                cur.0 = kind;
                                live_body.set(cur.clone());
                                on_change.call(cur);
                            },
                        }
                        "{label}"
                    }
                }
            }
            if mode == BodyMode::Raw {
                if let Some(on_language) = on_language {
                    SelectMenu {
                        class: "body-language".to_string(),
                        aria_label: "Raw format".to_string(),
                        value: raw_language.key().to_string(),
                        on_change: move |v: String| on_language.call(RawLanguage::from_key(&v).unwrap_or_default()),
                        options: RawLanguage::ALL.iter().map(|l| SelectOption::new(l.key(), l.label())).collect::<Vec<_>>(),
                    }
                }
                if raw_language == RawLanguage::Json {
                div { class: "body-editor-toolbar",
                    div { class: "body-editor-tools-left",
                        button {
                            class: "link-btn",
                            r#type: "button",
                            title: "Format and indent JSON body",
                            onclick: move |_| {
                                let mut cur = live_body.peek().clone();
                                let raw = cur.1.clone();
                                try_beautify_with_feedback(
                                    &raw,
                                    |pretty| {
                                        cur.1 = pretty;
                                        live_body.set(cur.clone());
                                        on_change.call(cur);
                                    },
                                    &on_beautify_error,
                                );
                            },
                                "Beautify"
                        }
                    }
                    div { class: "body-editor-tools-right",
                        match crate::core::lint_json_body(&body) {
                            Ok(()) if !body.trim().is_empty() => rsx! {
                                span { class: "json-lint-badge json-lint-ok", "✓ Valid JSON" }
                            },
                            Err((line, col, msg)) => rsx! {
                                span {
                                    class: "json-lint-badge json-lint-err",
                                    title: "Line {line}, Column {col}: {msg}",
                                    "⚠ Ln {line}, Col {col}: {msg}"
                                }
                            },
                            _ => rsx! {}
                        }
                    }
                }
                }
            }
        }
        if mode == BodyMode::Raw {
            MultilineCodeField {
                class: "body-editor".to_string(),
                value: body.clone(),
                placeholder: if raw_language == RawLanguage::Json { "{\"hello\": \"world\"}".to_string() } else { String::new() },
                vars: Some(vars.clone()),
                on_var_edit: Some(on_var_edit),
                syntax: match raw_language {
                    RawLanguage::Json => EditorSyntax::Json,
                    RawLanguage::JavaScript => EditorSyntax::JavaScript,
                    _ => EditorSyntax::Plain,
                },
                numbered: true,
                on_change: move |text: String| {
                    let mut cur = live_body.peek().clone();
                    cur.1 = text;
                    live_body.set(cur.clone());
                    on_change.call(cur);
                },
            }
        } else if mode == BodyMode::Binary {
            label { class: "hint", "Local file path (raw bytes on send) or workspace assets path" }
            input {
                class: "url-input",
                value: "{binary_path}",
                placeholder: "assets/payloads/file.bin or /path/to/file.bin",
                oninput: move |evt| {
                    let mut cur = live_body.peek().clone();
                    cur.0 = BodyMode::Binary;
                    cur.2 = evt.value();
                    live_body.set(cur.clone());
                    on_change.call(cur);
                }
            }
            div { class: "btn-group", style: "display: flex; gap: 8px; margin-top: 6px;",
                button {
                    class: "btn btn-ghost",
                    onclick: move |_| {
                        if let Some(p) = rfd::FileDialog::new().pick_file() {
                            let mut cur = live_body.peek().clone();
                            cur.0 = BodyMode::Binary;
                            cur.2 = p.display().to_string();
                            live_body.set(cur.clone());
                            on_change.call(cur);
                        }
                    },
                    "Browse…"
                }
                button {
                    class: "btn btn-ghost",
                    title: "Select file and save copy to workspace assets/ directory for git sync",
                    onclick: {
                        let data_root = data_root.clone();
                        move |_| {
                            if let Some(p) = rfd::FileDialog::new().pick_file() {
                                let path_str = if !data_root.is_empty() {
                                    crate::core::copy_file_to_assets(
                                        std::path::Path::new(&data_root),
                                        &p,
                                        Some("payloads"),
                                    ).unwrap_or_else(|_| p.display().to_string())
                                } else {
                                    p.display().to_string()
                                };
                                let mut cur = live_body.peek().clone();
                                cur.0 = BodyMode::Binary;
                                cur.2 = path_str;
                                live_body.set(cur.clone());
                                on_change.call(cur);
                            }
                        }
                    },
                    "↑ Upload to Assets…"
                }
            }
        } else if mode == BodyMode::Urlencoded {
            KvEditor {
                rows: urlencoded.clone(),
                vars: vars.clone(),
                on_var_edit,
                on_change: move |rows| {
                    let mut cur = live_body.peek().clone();
                    cur.0 = BodyMode::Urlencoded;
                    cur.3 = rows;
                    live_body.set(cur.clone());
                    on_change.call(cur);
                }
            }
        } else if mode == BodyMode::FormData {
            p { class: "hint", "Check File? and click Upload or put a path in Value to attach files." }
            FormDataEditor {
                rows: formdata.clone(),
                vars: vars.clone(),
                data_root: data_root.clone(),
                on_var_edit,
                on_change: move |rows| {
                    let mut cur = live_body.peek().clone();
                    cur.0 = BodyMode::FormData;
                    cur.4 = rows;
                    live_body.set(cur.clone());
                    on_change.call(cur);
                }
            }
        } else if mode == BodyMode::Graphql {
            super::graphql_editor::GraphqlEditor {
                query: graphql_query.clone(),
                variables: graphql_variables.clone(),
                operation: graphql_operation.clone(),
                url: endpoint_url.clone(),
                headers: request_headers.clone(),
                vars: vars.clone(),
                on_change: move |(query, variables): (String, String)| {
                    let mut cur = live_body.peek().clone();
                    cur.0 = BodyMode::Graphql;
                    cur.5 = query;
                    cur.6 = variables;
                    live_body.set(cur.clone());
                    on_change.call(cur);
                },
                on_operation,
            }
        } else {
            p { class: "builder-empty", "This request does not have a body" }
        }
    }
}

#[component]
fn FormDataEditor(
    rows: Vec<FormDataField>,
    vars: VariableContext,
    #[props(default)] data_root: String,
    on_var_edit: EventHandler<VarEditEvent>,
    on_change: EventHandler<Vec<FormDataField>>,
) -> Element {
    let mut live_rows = use_signal(|| rows.clone());
    if *live_rows.peek() != rows {
        live_rows.set(rows.clone());
    }
    rsx! {
        table { class: "kv-table",
            thead {
                tr {
                    th { "Key" }
                    th { "Value / File path" }
                    th { "File?" }
                    th { "Upload / Select" }
                }
            }
            tbody {
                for (i, row) in rows.iter().enumerate() {
                    tr { key: "fd-{i}",
                        td {
                            input {
                                r#type: "text",
                                value: "{row.key}",
                                oninput: move |evt: Event<FormData>| {
                                    let mut next = live_rows.peek().clone();
                                    if let Some(r) = next.get_mut(i) {
                                        r.key = evt.value();
                                    }
                                    ensure_trailing_form(&mut next);
                                    live_rows.set(next.clone());
                                    on_change.call(next);
                                }
                            }
                        }
                        td {
                            VarHoverInput {
                                class: "kv-var-input".to_string(),
                                value: row.value.clone(),
                                placeholder: if row.is_file {
                                    String::from("assets/payloads/... or /path/to/file")
                                } else {
                                    String::from("value")
                                },
                                input_id: format!("np-form-val-{i}"),
                                vars: vars.clone(),
                                on_input: move |val: String| {
                                    let mut next = live_rows.peek().clone();
                                    if let Some(r) = next.get_mut(i) {
                                        r.value = val;
                                    }
                                    ensure_trailing_form(&mut next);
                                    live_rows.set(next.clone());
                                    on_change.call(next);
                                },
                                on_var_edit,
                            }
                        }
                        td {
                            input {
                                r#type: "checkbox",
                                checked: row.is_file,
                                onchange: move |evt: Event<FormData>| {
                                    let mut next = live_rows.peek().clone();
                                    if let Some(r) = next.get_mut(i) {
                                        r.is_file = evt.checked();
                                    }
                                    live_rows.set(next.clone());
                                    on_change.call(next);
                                }
                            }
                        }
                        td {
                            if row.is_file {
                                div { class: "kv-upload-actions", style: "display: flex; gap: 4px;",
                                    button {
                                        class: "btn btn-ghost",
                                        title: "Browse local file",
                                        onclick: move |_| {
                                            if let Some(p) = rfd::FileDialog::new().pick_file() {
                                                let mut next = live_rows.peek().clone();
                                                if let Some(r) = next.get_mut(i) {
                                                    r.value = p.display().to_string();
                                                }
                                                ensure_trailing_form(&mut next);
                                                live_rows.set(next.clone());
                                                on_change.call(next);
                                            }
                                        },
                                        "Browse…"
                                    }
                                    button {
                                        class: "btn btn-ghost",
                                        title: "Upload & copy file to workspace assets/payloads/ directory for git sync",
                                        onclick: {
                                            let data_root = data_root.clone();
                                            move |_| {
                                                if let Some(p) = rfd::FileDialog::new().pick_file() {
                                                    let path_str = if !data_root.is_empty() {
                                                        crate::core::copy_file_to_assets(
                                                            std::path::Path::new(&data_root),
                                                            &p,
                                                            Some("payloads"),
                                                        ).unwrap_or_else(|_| p.display().to_string())
                                                    } else {
                                                        p.display().to_string()
                                                    };
                                                    let mut next = live_rows.peek().clone();
                                                    if let Some(r) = next.get_mut(i) {
                                                        r.value = path_str;
                                                    }
                                                    ensure_trailing_form(&mut next);
                                                    live_rows.set(next.clone());
                                                    on_change.call(next);
                                                }
                                            }
                                        },
                                        "↑ Upload"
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

fn ensure_trailing_form(rows: &mut Vec<FormDataField>) {
    let needs = rows
        .last()
        .map(|r| !r.key.is_empty() || !r.value.is_empty())
        .unwrap_or(true);
    if needs {
        rows.push(FormDataField::default());
    }
}

fn append_script_snippet(existing: &str, snippet: &str) -> String {
    let mut next = existing.to_string();
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(snippet);
    if !next.ends_with('\n') {
        next.push('\n');
    }
    next
}

#[component]
pub(crate) fn ScriptsEditor(
    pre: String,
    test: String,
    vars: VariableContext,
    on_change: EventHandler<(String, String)>,
) -> Element {
    let mut live_scripts = use_signal(|| (pre.clone(), test.clone()));
    let incoming = (pre.clone(), test.clone());
    if *live_scripts.peek() != incoming {
        live_scripts.set(incoming);
    }
    // Open on the script that exists; a request with none starts at Pre-request.
    let mut post = use_signal(|| pre.trim().is_empty() && !test.trim().is_empty());
    rsx! {
        div { class: "scripts-layout",
            div { class: "scripts-side", role: "tablist", aria_label: "Script type",
                for (is_post, label, filled) in [
                    (false, "Pre-request", !pre.trim().is_empty()),
                    (true, "Post-response", !test.trim().is_empty()),
                ] {
                    button {
                        key: "{label}",
                        r#type: "button",
                        role: "tab",
                        aria_selected: if post() == is_post { "true" } else { "false" },
                        class: if post() == is_post { "scripts-side-tab active" } else { "scripts-side-tab" },
                        onclick: move |_| post.set(is_post),
                        "{label}"
                        if filled {
                            span { class: "builder-tab-dot", title: "Has a script" }
                        }
                    }
                }
            }
            div { class: "scripts-main",
                if post() {
                    ScriptCodeEditor {
                        key: "script-{true}",
                        class: "body-editor".to_string(),
                        value: test.clone(),
                        placeholder: "pm.test(\"status ok\", function () {{\n  pm.expect(pm.response.code).to.equal(200);\n}});".to_string(),
                        vars: vars.clone(),
                        on_change: move |text: String| {
                            let normalized = crate::core::normalize_script_to_pm(&text);
                            let (cur_pre, _) = live_scripts.peek().clone();
                            live_scripts.set((cur_pre.clone(), normalized.clone()));
                            on_change.call((cur_pre, normalized));
                        }
                    }
                    div { class: "script-snippets",
                        span { "Snippets" }
                        crate::ui::workbench::package_page::PackageMenu {
                            script: test.clone(),
                            on_insert: move |next: String| {
                                let (cur_pre, _) = live_scripts.peek().clone();
                                live_scripts.set((cur_pre.clone(), next.clone()));
                                on_change.call((cur_pre, next));
                            },
                        }
                        button {
                            class: "btn btn-ghost",
                            r#type: "button",
                            onclick: move |_| {
                                let (cur_pre, cur_test) = live_scripts.peek().clone();
                                let next_test = append_script_snippet(
                                    &cur_test,
                                    "pm.test(\"Status 200\", function () {\n  pm.response.to.have.status(200);\n});\n",
                                );
                                live_scripts.set((cur_pre.clone(), next_test.clone()));
                                on_change.call((cur_pre, next_test));
                            },
                            "Status 200"
                        }
                        button {
                            class: "btn btn-ghost",
                            r#type: "button",
                            onclick: move |_| {
                                let (cur_pre, cur_test) = live_scripts.peek().clone();
                                let next_test = append_script_snippet(
                                    &cur_test,
                                    "pm.test(\"Save token\", function () {\n  var t = pm.response.json().data.token;\n  pm.environment.set(\"token\", t);\n  pm.collectionVariables.set(\"token\", t);\n});\n",
                                );
                                live_scripts.set((cur_pre.clone(), next_test.clone()));
                                on_change.call((cur_pre, next_test));
                            },
                            "Save token"
                        }
                        button {
                            class: "btn btn-ghost",
                            r#type: "button",
                            onclick: move |_| {
                                let (cur_pre, cur_test) = live_scripts.peek().clone();
                                let next_test = append_script_snippet(
                                    &cur_test,
                                    "pm.test(\"JSON ok\", function () {\n  pm.response.to.have.jsonBody();\n  pm.expect(pm.response.json()).to.be.ok;\n});\n",
                                );
                                live_scripts.set((cur_pre.clone(), next_test.clone()));
                                on_change.call((cur_pre, next_test));
                            },
                            "JSON ok"
                        }
                        button {
                            class: "btn btn-ghost",
                            r#type: "button",
                            onclick: move |_| {
                                let (cur_pre, cur_test) = live_scripts.peek().clone();
                                let next_test = append_script_snippet(
                                    &cur_test,
                                    "pm.test(\"Response time < 200ms\", function () {\n  pm.expect(pm.response.responseTime).to.be.below(200);\n});\n",
                                );
                                live_scripts.set((cur_pre.clone(), next_test.clone()));
                                on_change.call((cur_pre, next_test));
                            },
                            "< 200ms"
                        }
                    }
                } else {
                    ScriptCodeEditor {
                        key: "script-{false}",
                        class: "body-editor".to_string(),
                        value: pre.clone(),
                        placeholder: "pm.environment.set(\"baseUrl\", \"https://httpbin.org\");\nconsole.log(\"pre\");".to_string(),
                        vars: vars.clone(),
                        on_change: move |text: String| {
                            let normalized = crate::core::normalize_script_to_pm(&text);
                            let (_, cur_test) = live_scripts.peek().clone();
                            live_scripts.set((normalized.clone(), cur_test.clone()));
                            on_change.call((normalized, cur_test));
                        }
                    }
                    div { class: "script-snippets",
                        span { "Snippets" }
                        crate::ui::workbench::package_page::PackageMenu {
                            script: pre.clone(),
                            on_insert: move |next: String| {
                                let (_, cur_test) = live_scripts.peek().clone();
                                live_scripts.set((next.clone(), cur_test.clone()));
                                on_change.call((next, cur_test));
                            },
                        }
                        button {
                            class: "btn btn-ghost",
                            r#type: "button",
                            title: "Wait 5 seconds before sending the request",
                            onclick: move |_| {
                                let (cur_pre, cur_test) = live_scripts.peek().clone();
                                let next_pre = append_script_snippet(
                                    &cur_pre,
                                    "// Wait 5 seconds before sending\nsetTimeout(function () {}, 5000);\n",
                                );
                                live_scripts.set((next_pre.clone(), cur_test.clone()));
                                on_change.call((next_pre, cur_test));
                            },
                            "Wait 5s"
                        }
                    }
                }
                details { class: "script-help",
                    summary { "Available script API" }
                    p {
                    "Supported: pm.variables|environment|collectionVariables|globals (.get/set/unset/has/toObject/clear, replaceIn), vault, cookies, request (url.update/addQueryParams/getPath, method, headers.upsert/remove/has, body.update), response (code/status/responseTime/json/text/headers, to.be.ok/json/error, to.have.status/header/body/jsonBody), test/expect (Chai BDD + .and/.not/.deep/.nested), sendRequest, execution, info, visualizer, console.*, CryptoJS (MD5/SHA1/SHA256/SHA512/Hmac/Utf8/Base64/Hex), btoa/atob, URLSearchParams, setTimeout/clearTimeout, require('crypto-js'|'lodash'). pm./bru./bruno./insomnia. auto-convert to putman."
                }
                }
            }
        }
    }
}

#[component]
fn RequestSettingsEditor(
    settings: RequestSettings,
    on_change: EventHandler<RequestSettings>,
) -> Element {
    let mut live_settings = use_signal(|| settings.clone());
    if *live_settings.peek() != settings {
        live_settings.set(settings.clone());
    }
    rsx! {
        div { class: "request-settings",
            label { class: "request-setting",
                span { class: "request-setting-text",
                    strong { "SSL certificate verification" }
                    span { "Check the server certificate. The request fails when it is not valid." }
                }
                input {
                    r#type: "checkbox",
                    checked: settings.ssl_verify,
                    onchange: move |evt: Event<FormData>| {
                        let mut s = live_settings.peek().clone();
                        s.ssl_verify = evt.checked();
                        live_settings.set(s.clone());
                        on_change.call(s);
                    }
                }
            }
            label { class: "request-setting",
                span { class: "request-setting-text",
                    strong { "Automatically follow redirects" }
                    span { "Follow HTTP 3xx responses to their new address." }
                }
                input {
                    r#type: "checkbox",
                    checked: settings.follow_redirects,
                    onchange: move |evt: Event<FormData>| {
                        let mut s = live_settings.peek().clone();
                        s.follow_redirects = evt.checked();
                        live_settings.set(s.clone());
                        on_change.call(s);
                    }
                }
            }
            label { class: "request-setting",
                span { class: "request-setting-text",
                    strong { "Request timeout" }
                    span { "Milliseconds to wait for a response. 0 means no limit." }
                }
                input {
                    r#type: "number",
                    value: "{settings.timeout_ms}",
                    oninput: move |evt: Event<FormData>| {
                        let mut s = live_settings.peek().clone();
                        s.timeout_ms = evt.value().parse().unwrap_or(30_000);
                        live_settings.set(s.clone());
                        on_change.call(s);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_sse_log;

    #[test]
    fn parse_sse_log_handles_connecting_connected_streaming_and_stopped_states() {
        let connecting = vec![
            r#"SSE_META:{"state":"connecting","status":0,"status_text":"Connecting…","elapsed_ms":0,"count":0,"method":"GET","url":"http://127.0.0.1:9999/sse"}"#.to_string(),
        ];
        let (m, evs, err) = parse_sse_log(&connecting);
        let m = m.unwrap();
        assert_eq!(m.state, "connecting");
        assert_eq!(m.status, 0);
        assert!(evs.is_empty());
        assert!(err.is_none());

        let connected = vec![
            r#"SSE_META:{"state":"connected","status":200,"status_text":"OK","connect_ms":14,"elapsed_ms":14,"count":0,"method":"GET","url":"http://127.0.0.1:9999/sse"}"#.to_string(),
        ];
        let (m, evs, err) = parse_sse_log(&connected);
        let m = m.unwrap();
        assert_eq!(m.state, "connected");
        assert_eq!(m.status, 200);
        assert_eq!(m.connect_ms, Some(14));
        assert!(evs.is_empty());
        assert!(err.is_none());

        let streaming = vec![
            r#"SSE_META:{"state":"streaming","status":200,"status_text":"OK","connect_ms":14,"elapsed_ms":52,"ttfb_ms":52,"count":1,"method":"POST","url":"http://127.0.0.1:9999/chat"}"#.to_string(),
            r#"SSE_EVENT:{"index":1,"event":"delta","id":"1","elapsed_ms":52,"data":"hello"}"#.to_string(),
        ];
        let (m, evs, _) = parse_sse_log(&streaming);
        let m = m.unwrap();
        assert_eq!(m.state, "streaming");
        assert_eq!(m.ttfb_ms, Some(52));
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].event, "delta");
    }
}
