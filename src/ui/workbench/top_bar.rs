use dioxus::prelude::*;

use crate::core::{
    bundled_postman_collections, check_for_updates, export_collection_v21,
    export_environment_json, generate_static_doc_html, generate_swagger_ui_html,
        routes_from_collections,
    start_mock,     UiSettings, WorkbenchLayout, default_zoom_percent,
    };
use crate::ui::workbench::cloud::{
    cloud_open_folder, cloud_pull, cloud_push,
    cloud_sync_status, open_team_activity, request_git_switch,
};
use crate::ui::workbench::server_sync::{active_workspace, open_local_workspace, open_workspace, sync_now, ServerStatus};
use crate::ui::workbench::state::{
    ImpexModal, PendingWorkspaceSwitch, WorkbenchState, MOCK_HANDLE,
};

#[component]
pub fn TopBar(
    st: WorkbenchState,
    can_back: bool,
    can_forward: bool,
    /// -1 = back, 1 = forward.
    on_nav: EventHandler<isize>,
    on_home: EventHandler<()>,
) -> Element {
    let mut file_menu_open = st.file_menu_open;
    let mut tools_menu_open = st.tools_menu_open;
    let mut view_menu_open = st.view_menu_open;
    let mut cloud_menu_open = st.cloud_menu_open;
    let mut is_loading = st.is_loading;
    let mut collections = st.collections;
    let environments = st.environments;
    let mut active_collection_id = st.active_collection_id;
    let active_env_id = st.active_env_id;
    let mut active_request_id = st.active_request_id;
    let mut editing_collection_id = st.editing_collection_id;
    let mut vars = st.vars;
    let mut fold_epoch = st.fold_epoch;
    let mut status_msg = st.status_msg;
    let mut impex_modal = st.impex_modal;
    let mut show_runner = st.show_runner;
    let mut show_lint = st.show_lint;
    let mut show_perf = st.show_perf;
    let mut mock_port = st.mock_port;
    let proxy_port = st.proxy_port;
    let mut show_cookies = st.show_cookies;
    let mut col_vars_all = st.col_vars_all;
    let mut col_vars_open_id = st.col_vars_open_id;
    let mut show_col_vars = st.show_col_vars;
    let mut show_trash = st.show_trash;
    let mut checking_update = st.checking_update;
    let mut available_update = st.available_update;
    let mut show_settings = st.show_settings;
    let mut avatar_open = use_signal(|| false);
    let mut app_settings = st.app_settings;
    let mut show_vars = st.show_vars;
    let conflict_state = st.conflict_state;
    let cloud_busy = st.cloud_busy;

    let mut workspace_menu_open = st.workspace_menu_open;
    let top_nav_menus_open = workspace_menu_open();
    let mut show_server = st.show_server;
    let server_ws = active_workspace(st);
    let server_open = server_ws.is_some();
    let (avatar, avatar_title) = match &*st.server_account.read() {
        Some(a) => (
            a.name.chars().next().map(|c| c.to_uppercase().to_string()),
            format!("Account: {}", a.name),
        ),
        None => (None, "Sign in to a server".to_string()),
    };
    let active_session_label = crate::storage::JsonStore::active_session_name();
    let (workspace_name, workspace_icon) = {
        let cs = app_settings().cloud_sync;
        let linked = cs.enabled
            && (!cs.remote_url.trim().is_empty() || !cs.clone_path.trim().is_empty());
        if let Some(ws) = &server_ws {
            (ws.name.clone(), "users")
        } else if linked {
            let repo = crate::core::RecentGitRepo {
                remote_url: cs.remote_url,
                clone_path: cs.clone_path,
                last_branch: cs.last_branch,
            };
            (repo.short_name(), "users")
        } else {
            ("My Workspace".to_string(), "layers")
        }
    };
    let top_bar_class = if top_nav_menus_open {
        "top-bar top-bar-elevated"
    } else {
        "top-bar"
    };

    rsx! {
        header {
            class: "{top_bar_class}",
            nav { class: "top-nav",
                button {
                    class: "top-icon top-icon-only",
                    title: "Go back",
                    aria_label: "Go back",
                    disabled: !can_back,
                    onclick: move |_| on_nav.call(-1),
                    crate::ui::icons::ActionIcon { name: "arrow-left", size: 15 }
                }
                button {
                    class: "top-icon top-icon-only",
                    title: "Go forward",
                    aria_label: "Go forward",
                    disabled: !can_forward,
                    onclick: move |_| on_nav.call(1),
                    crate::ui::icons::ActionIcon { name: "arrow-right", size: 15 }
                }
                button {
                    class: if (st.show_home)() { "top-icon top-icon-only top-icon-on" } else { "top-icon top-icon-only" },
                    title: "Home",
                    aria_label: "Home",
                    onclick: move |_| on_home.call(()),
                    crate::ui::icons::ActionIcon { name: "home", size: 15 }
                }
                div { class: "menu-file",
                    button {
                        class: if workspace_menu_open() { "top-link top-link-active ws-name" } else { "top-link ws-name" },
                        title: "Workspace: {workspace_name}",
                        aria_expanded: if workspace_menu_open() { "true" } else { "false" },
                        onmousedown: move |evt| evt.stop_propagation(),
                        onclick: move |_| {
                            let open = workspace_menu_open();
                            let mut st = st;
                            st.close_header_menus();
                            workspace_menu_open.set(!open);
                        },
                        crate::ui::icons::ActionIcon { name: workspace_icon, size: 14 }
                        span { class: "ws-name-text", "{workspace_name}" }
                        crate::ui::icons::ActionIcon { name: "chevron-down", size: 13, class: "top-caret".to_string() }
                    }
                    if workspace_menu_open() {
                        div { class: "menu-dropdown ws-menu",
                            onmousedown: move |evt| evt.stop_propagation(),
                            // A flyout item closes its own menu first; with none left open, close this one too.
                            onclick: move |_| {
                                if !(file_menu_open() || tools_menu_open() || view_menu_open() || cloud_menu_open()) {
                                    workspace_menu_open.set(false);
                                }
                            },
                div { class: "menu-category-header", "Workspaces" }
                button {
                    class: "menu-item",
                    onclick: move |_| {
                        if server_open {
                            open_local_workspace(st);
                        }
                    },
                    if server_open { "My Workspace" } else { "✓ {workspace_name}" }
                }
                if let Some(account) = (st.server_account)() {
                    for ws in account.workspaces.clone() {
                        {
                            let is_open = server_ws.as_ref().is_some_and(|w| w.id == ws.id);
                            let account = account.clone();
                            let name = ws.name.clone();
                            rsx! {
                                button {
                                    key: "{ws.id}",
                                    class: "menu-item",
                                    onclick: move |_| open_workspace(st, &account, &ws, false),
                                    if is_open { "✓ {name}" } else { "{name}" }
                                }
                            }
                        }
                    }
                }
                button {
                    class: "menu-item",
                    onclick: move |_| {
                        workspace_menu_open.set(false);
                        st.server_account_first.clone().set(false);
                        show_server.set(true);
                    },
                    if (st.server_account)().is_some() { "Manage workspaces…" } else { "Sign in to a server…" }
                }
                div { class: "menu-category-header", "Menu" }
                div { class: "menu-file ws-menu-group",
                    button {
                        class: if file_menu_open() { "menu-item ws-menu-row active" } else { "menu-item ws-menu-row" },
                        aria_haspopup: "menu",
                        aria_expanded: if file_menu_open() { "true" } else { "false" },
                        onmouseenter: move |_| {
                            tools_menu_open.set(false);
                            view_menu_open.set(false);
                            cloud_menu_open.set(false);
                            file_menu_open.set(true);
                        },
                        onclick: move |_| {
                            tools_menu_open.set(false);
                            view_menu_open.set(false);
                            cloud_menu_open.set(false);
                            file_menu_open.set(true);
                        },
                        "File"
                        crate::ui::icons::ActionIcon { name: "chevron-right", size: 13 }
                    }
                    if file_menu_open() {
                        div { class: "menu-dropdown menu-dropdown-wide",
                            onmousedown: move |evt| evt.stop_propagation(),
                            div { class: "menu-category-header", "Window & Session" }
                            button {
                                class: "menu-item",
                                title: "Open a new PutMan window with isolated auth tokens, cookies, and WebSocket sessions",
                                onclick: move |_| {
                                    file_menu_open.set(false);
                                    match spawn_new_putman_window(true) {
                                        Ok(label) => status_msg.set(format!("opened isolated window: {label}")),
                                        Err(e) => status_msg.set(format!("new window error: {e}")),
                                    }
                                },
                                "New Session Window (Isolated Auth)"
                            }
                            button {
                                class: "menu-item",
                                title: "Open another PutMan window sharing the same workspace",
                                onclick: move |_| {
                                    file_menu_open.set(false);
                                    match spawn_new_putman_window(false) {
                                        Ok(_) => status_msg.set("opened new PutMan window".into()),
                                        Err(e) => status_msg.set(format!("new window error: {e}")),
                                    }
                                },
                                "New Window (Shared Workspace)"
                            }
                            div { class: "menu-category-header", "Import" }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    file_menu_open.set(false);
                                    impex_modal.set(Some(ImpexModal::Import {
                                        text: String::new(),
                                    }));
                                },
                                "Import…"
                                span { class: "menu-kbd", "⌘O" }
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    file_menu_open.set(false);
                                    let mut st = st;
                                    let mut cols = collections();
                                    let bundled = bundled_postman_collections();
                                    let n = bundled.len();
                                    let last_id = bundled.last().map(|c| c.id);
                                    cols.extend(bundled);
                                    collections.set(cols.clone());
                                    if let Some(id) = last_id {
                                        active_collection_id.set(Some(id));
                                        if let Some(col) = cols.iter().find(|c| c.id == id) {
                                            let mut v = vars();
                                            v.collection = col.variables_map();
                                            vars.set(v);
                                        }
                                    }
                                    fold_epoch.set(fold_epoch() + 1);
                                    st.persist();
                                    status_msg.set(format!(
                                        "loaded {n} bundled Postman export(s) — open Initiate Envs → Local/SNB and Send (with an active environment) to seed endpoint_* vars"
                                    ));
                                },
                                "Load bundled sample exports"
                            }
                            div { class: "menu-category-header", "Export & Docs" }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    file_menu_open.set(false);
                                    let cols = collections();
                                    let col = active_collection_id()
                                        .and_then(|id| cols.iter().find(|c| c.id == id))
                                        .or_else(|| cols.first());
                                    match col {
                                        Some(c) => match export_collection_v21(c) {
                                            Ok(text) => impex_modal.set(Some(ImpexModal::Export {
                                                name: c.name.clone(),
                                                text,
                                            })),
                                            Err(e) => {
                                                status_msg.set(format!("export error: {e}"))
                                            }
                                        },
                                        None => status_msg.set("no collection to export".into()),
                                    }
                                },
                                "Export Active Collection (JSON)…"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    file_menu_open.set(false);
                                    is_loading.set(true);
                                    spawn(async move {
                                        let envs = environments();
                                        let env = active_env_id()
                                            .and_then(|id| envs.iter().find(|e| e.id == id))
                                            .or_else(|| envs.first());
                                        match env {
                                            Some(e) => match export_environment_json(e) {
                                                Ok(text) => {
                                                    if let Some(path) = rfd::FileDialog::new()
                                                        .set_title("Export environment")
                                                        .set_file_name(format!("{}.postman_environment.json", e.name))
                                                        .save_file()
                                                    {
                                                        match std::fs::write(&path, text) {
                                                            Ok(()) => status_msg.set(format!(
                                                                "exported env to {}",
                                                                path.display()
                                                            )),
                                                            Err(err) => {
                                                                status_msg.set(format!("write: {err}"))
                                                            }
                                                        }
                                                    }
                                                }
                                                Err(e) => status_msg.set(format!("env export: {e}")),
                                            },
                                            None => status_msg.set("no environment to export".into()),
                                        }
                                        is_loading.set(false);
                                    });
                                },
                                "Export Active Environment…"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    file_menu_open.set(false);
                                    let cols = collections();
                                    let col = active_collection_id()
                                        .and_then(|id| cols.iter().find(|c| c.id == id))
                                        .or_else(|| cols.first());
                                    match col {
                                        Some(c) => {
                                            let html = generate_static_doc_html(c);
                                            impex_modal.set(Some(ImpexModal::Export {
                                                name: format!("{}_docs.html", c.name.to_lowercase().replace(' ', "_")),
                                                text: html,
                                            }));
                                        }
                                        None => status_msg.set("no collection to export docs".into()),
                                    }
                                },
                                "Export Static HTML Docs…"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    file_menu_open.set(false);
                                    let cols = collections();
                                    let col = active_collection_id()
                                        .and_then(|id| cols.iter().find(|c| c.id == id))
                                        .or_else(|| cols.first());
                                    match col {
                                        Some(c) => match generate_swagger_ui_html(c) {
                                            Ok(html) => {
                                                impex_modal.set(Some(ImpexModal::Export {
                                                    name: format!("{}_swagger.html", c.name.to_lowercase().replace(' ', "_")),
                                                    text: html,
                                                }));
                                            }
                                            Err(err) => status_msg.set(format!("failed to export swagger: {}", err)),
                                        },
                                        None => status_msg.set("no collection to export swagger".into()),
                                    }
                                },
                                "Export Swagger UI Docs…"
                            }
                        }
                    }
                }

                div { class: "menu-file ws-menu-group",
                    button {
                        class: if tools_menu_open() { "menu-item ws-menu-row active" } else { "menu-item ws-menu-row" },
                        aria_haspopup: "menu",
                        aria_expanded: if tools_menu_open() { "true" } else { "false" },
                        onmouseenter: move |_| {
                            file_menu_open.set(false);
                            view_menu_open.set(false);
                            cloud_menu_open.set(false);
                            tools_menu_open.set(true);
                        },
                        onclick: move |_| {
                            file_menu_open.set(false);
                            view_menu_open.set(false);
                            cloud_menu_open.set(false);
                            tools_menu_open.set(true);
                        },
                        "Tools"
                        crate::ui::icons::ActionIcon { name: "chevron-right", size: 13 }
                    }
                    if tools_menu_open() {
                        div { class: "menu-dropdown menu-dropdown-wide",
                            onmousedown: move |evt| evt.stop_propagation(),
                            div { class: "menu-category-header", "Run & Quality" }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    tools_menu_open.set(false);
                                    let mut st = st;
                                    st.hide_stage_pages();
                                    st.runner_tab_open.set(true);
                                    show_runner.set(true);
                                },
                                "Collection Runner"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    tools_menu_open.set(false);
                                    let mut st = st;
                                    st.hide_stage_pages();
                                    st.lint_tab_open.set(true);
                                    show_lint.set(true);
                                },
                                "Collection Lint"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    tools_menu_open.set(false);
                                    let mut st = st;
                                    st.hide_stage_pages();
                                    st.whats_new_tab_open.set(true);
                                    st.show_whats_new.set(true);
                                },
                                "What's New"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    tools_menu_open.set(false);
                                    let mut st = st;
                                    st.hide_stage_pages();
                                    st.perf_tab_open.set(true);
                                    show_perf.set(true);
                                },
                                "Performance"
                            }
                            div { class: "menu-category-header", "Local Servers" }
                            button {
                                class: "menu-item",
                                title: if let Some(p) = mock_port() {
                                    format!("Local mock on http://127.0.0.1:{p}")
                                } else {
                                    "Start local mock from saved examples".into()
                                },
                                onclick: move |_| {
                                    tools_menu_open.set(false);
                                    if mock_port().is_some() {
                                        if let Ok(mut g) = MOCK_HANDLE.lock() {
                                            if let Some(h) = g.take() {
                                                h.stop();
                                            }
                                        }
                                        mock_port.set(None);
                                        status_msg.set("mock stopped".into());
                                    } else {
                                        let routes = routes_from_collections(&collections());
                                        let n_routes = routes.len();
                                        match start_mock(routes, 0) {
                                            Ok(h) => {
                                                let p = h.port;
                                                if let Ok(mut g) = MOCK_HANDLE.lock() {
                                                    *g = Some(h);
                                                }
                                                mock_port.set(Some(p));
                                                status_msg.set(format!(
                                                    "mock http://127.0.0.1:{p} · {n_routes} route(s)"
                                                ));
                                            }
                                            Err(e) => status_msg.set(format!("mock error: {e}")),
                                        }
                                    }
                                },
                                if let Some(p) = mock_port() {
                                    {format!("Stop mock :{p}")}
                                } else {
                                    "Start mock"
                                }
                            }
                            for (part, label) in [("browser", "Open the built-in browser"), ("proxy", "Capture proxy"), ("interceptor", "Interceptor")] {
                                button {
                                    key: "{part}",
                                    class: "menu-item",
                                    onclick: move |_| {
                                        tools_menu_open.set(false);
                                        let mut st = st;
                                        st.capture_part.set(part.to_string());
                                        super::items::open_tool(st, super::items::Tool::Browser);
                                    },
                                    "{label}"
                                }
                            }
                            div { class: "menu-category-header", "Workspace & Data" }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    tools_menu_open.set(false);
                                    show_cookies.set(true);
                                },
                                "Cookies"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    tools_menu_open.set(false);
                                    col_vars_all.set(false);
                                    col_vars_open_id.set(active_collection_id());
                                    show_col_vars.set(true);
                                },
                                "Collection Variables"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    tools_menu_open.set(false);
                                    show_trash.set(true);
                                },
                                "Trash"
                            }
                        }
                    }
                }

                div { class: "menu-file ws-menu-group",
                    button {
                        class: if view_menu_open() { "menu-item ws-menu-row active" } else { "menu-item ws-menu-row" },
                        aria_haspopup: "menu",
                        aria_expanded: if view_menu_open() { "true" } else { "false" },
                        onmouseenter: move |_| {
                            file_menu_open.set(false);
                            tools_menu_open.set(false);
                            cloud_menu_open.set(false);
                            view_menu_open.set(true);
                        },
                        onclick: move |_| {
                            file_menu_open.set(false);
                            tools_menu_open.set(false);
                            cloud_menu_open.set(false);
                            view_menu_open.set(true);
                        },
                        "View"
                        crate::ui::icons::ActionIcon { name: "chevron-right", size: 13 }
                    }
                    if view_menu_open() {
                        div { class: "menu-dropdown menu-dropdown-wide",
                            onmousedown: move |evt| evt.stop_propagation(),
                            div { class: "menu-category-header", "Zoom & Display" }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    view_menu_open.set(false);
                                    let mut s = app_settings();
                                    let old_z = s.ui.zoom_percent;
                                    let new_z = UiSettings::clamp_zoom_percent(old_z.saturating_add(UiSettings::ZOOM_STEP_PERCENT));
                                    if new_z != old_z {
                                        s.ui.zoom_percent = new_z;
                                        app_settings.set(s);
                                        st.persist_local();
                                    }
                                    status_msg.set(format!("Zoom: {new_z}%"));
                                },
                                "Zoom In (⌘+)"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    view_menu_open.set(false);
                                    let mut s = app_settings();
                                    let old_z = s.ui.zoom_percent;
                                    let new_z = UiSettings::clamp_zoom_percent(old_z.saturating_sub(UiSettings::ZOOM_STEP_PERCENT));
                                    if new_z != old_z {
                                        s.ui.zoom_percent = new_z;
                                        app_settings.set(s);
                                        st.persist_local();
                                    }
                                    status_msg.set(format!("Zoom: {new_z}%"));
                                },
                                "Zoom Out (⌘-)"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    view_menu_open.set(false);
                                    let mut s = app_settings();
                                    let new_z = default_zoom_percent();
                                    if s.ui.zoom_percent != new_z {
                                        s.ui.zoom_percent = new_z;
                                        app_settings.set(s);
                                        st.persist_local();
                                    }
                                    status_msg.set(format!("Zoom reset: {new_z}%"));
                                },
                                "Reset Zoom (⌘0 · {app_settings().ui.zoom_percent}%)"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    view_menu_open.set(false);
                                    let mut settings_tab = st.settings_tab;
                                    settings_tab.set(crate::ui::settings_panel::SettingsTab::Appearance);
                                    st.settings_tab_open.set(true);
                                    show_vars.set(false);
                                    show_settings.set(true);
                                },
                                "Theme & Appearance…"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    view_menu_open.set(false);
                                    let mut z = st.zen_mode;
                                    z.set(!z());
                                },
                                if (st.zen_mode)() {
                                    "Exit Zen Mode (⌘⇧\\)"
                                } else {
                                    "Enter Zen Mode (⌘⇧\\)"
                                }
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    view_menu_open.set(false);
                                    let mut s = app_settings();
                                    s.ui.layout = s.ui.layout.toggle();
                                    let msg = match s.ui.layout {
                                        WorkbenchLayout::Row => "Layout: Side-by-Side",
                                        WorkbenchLayout::Column => "Layout: Top / Bottom",
                                    };
                                    app_settings.set(s);
                                    st.persist_local();
                                    status_msg.set(msg.into());
                                },
                                if app_settings().ui.layout == WorkbenchLayout::Row {
                                    "Layout: Switch to Top / Bottom (⌘⇧L)"
                                } else {
                                    "Layout: Switch to Side-by-Side (⌘⇧L)"
                                }
                            }
                            div { class: "menu-category-header", "Windows" }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    view_menu_open.set(false);
                                    match spawn_new_putman_window(true) {
                                        Ok(label) => status_msg.set(format!("opened isolated window: {label}")),
                                        Err(e) => status_msg.set(format!("new window error: {e}")),
                                    }
                                },
                                "New Isolated Session Window"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    view_menu_open.set(false);
                                    match spawn_new_putman_window(false) {
                                        Ok(_) => status_msg.set("opened new PutMan window".into()),
                                        Err(e) => status_msg.set(format!("new window error: {e}")),
                                    }
                                },
                                "New Shared Window"
                            }
                            div { class: "menu-category-header", "Help & Updates" }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    view_menu_open.set(false);
                                    if crate::core::updater::UPDATE_REPO.is_none() {
                                        status_msg.set("updates are turned off in this build".into());
                                        return;
                                    }
                                    checking_update.set(true);
                                    status_msg.set("checking for updates…".into());
                                    spawn(async move {
                                        let res = tokio::task::spawn_blocking(check_for_updates).await.ok().flatten();
                                        checking_update.set(false);
                                        match res {
                                            Some(info) if info.has_update => {
                                                status_msg.set(format!("New version v{} available!", info.latest_version));
                                                available_update.set(Some(info));
                                                let mut show_upd = st.show_update_modal;
                                                show_upd.set(true);
                                            }
                                            Some(info) => {
                                                status_msg.set(format!("PutMan v{} is up to date", info.current_version));
                                            }
                                            None => {
                                                status_msg.set("could not check for updates (offline or rate-limited)".into());
                                            }
                                        }
                                    });
                                },
                                "Check for updates…"
                            }
                        }
                    }
                }

                div { class: "menu-file ws-menu-group",
                    button {
                        class: if cloud_menu_open() { "menu-item ws-menu-row active" } else { "menu-item ws-menu-row" },
                        aria_haspopup: "menu",
                        aria_expanded: if cloud_menu_open() { "true" } else { "false" },
                        onmouseenter: move |_| {
                            file_menu_open.set(false);
                            tools_menu_open.set(false);
                            view_menu_open.set(false);
                            cloud_menu_open.set(true);
                        },
                        onclick: move |_| {
                            file_menu_open.set(false);
                            tools_menu_open.set(false);
                            view_menu_open.set(false);
                            cloud_menu_open.set(true);
                        },
                        "Git & Cloud"
                        crate::ui::icons::ActionIcon { name: "chevron-right", size: 13 }
                    }
                    if cloud_menu_open() {
                        div { class: "menu-dropdown menu-dropdown-wide",
                            onmousedown: move |evt| evt.stop_propagation(),
                            div { class: "menu-category-header", "Git Repository" }
                            button {
                                class: "menu-item",
                                disabled: cloud_busy(),
                                onclick: move |_| {
                                    cloud_menu_open.set(false);
                                    let mut st = st;
                                    st.request_workspace_switch(PendingWorkspaceSwitch::CloneOrLink);
                                },
                                "Clone / Link Remote…"
                            }
                            button {
                                class: "menu-item",
                                disabled: cloud_busy(),
                                onclick: move |_| {
                                    cloud_menu_open.set(false);
                                    let mut st = st;
                                    st.request_workspace_switch(PendingWorkspaceSwitch::LinkFolder);
                                },
                                "Link Local Folder…"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    cloud_menu_open.set(false);
                                    cloud_open_folder(st);
                                },
                                "Open Cloud Folder"
                            }
                            {
                                let cs = app_settings().cloud_sync;
                                let recents = cs.recent_repos.clone();
                                let cur_rem = cs.remote_url.clone();
                                let cur_cl = cs.clone_path.clone();
                                rsx! {
                                    if !recents.is_empty() {
                                        div { class: "menu-category-header", "Recent Git Repositories" }
                                        for (ri, entry) in recents.iter().enumerate() {
                                            {
                                                let short = entry.short_name();
                                                let target = entry.display_target();
                                                let is_active = entry.matches(&cur_rem, &cur_cl);
                                                let rem_sw = entry.remote_url.clone();
                                                let cl_sw = entry.clone_path.clone();
                                                rsx! {
                                                    button {
                                                        key: "top-recent-git-{ri}-{target}",
                                                        class: "menu-item",
                                                        disabled: cloud_busy() || is_active,
                                                        title: if is_active { format!("Active: {target}") } else { format!("Switch to {target}") },
                                                        onclick: move |_| {
                                                            cloud_menu_open.set(false);
                                                            let mut s = app_settings();
                                                            s.cloud_sync.enabled = true;
                                                            s.cloud_sync.remote_url = rem_sw.clone();
                                                            s.cloud_sync.clone_path = cl_sw.clone();
                                                            s.cloud_sync.last_status.clear();
                                                            s.cloud_sync.last_branch.clear();
                                                            s.cloud_sync.record_recent_repo();
                                                            request_git_switch(st, s);
                                                        },
                                                        if is_active {
                                                            "✓ {short}"
                                                        } else {
                                                            "{short}"
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            div { class: "menu-category-header", "Sync & Changes" }
                            button {
                                class: "menu-item",
                                disabled: cloud_busy(),
                                onclick: move |_| {
                                    cloud_menu_open.set(false);
                                    cloud_sync_status(st);
                                },
                                "Sync Status"
                            }
                            button {
                                class: "menu-item",
                                disabled: cloud_busy(),
                                onclick: move |_| {
                                    cloud_menu_open.set(false);
                                    cloud_pull(st);
                                },
                                "Pull from Remote"
                            }
                            button {
                                class: "menu-item",
                                disabled: cloud_busy(),
                                onclick: move |_| {
                                    cloud_menu_open.set(false);
                                    cloud_push(st);
                                },
                                "Push to Remote"
                            }
                            div { class: "menu-category-header", "Team & Configuration" }
                            button {
                                class: "menu-item",
                                disabled: cloud_busy(),
                                onclick: move |_| {
                                    cloud_menu_open.set(false);
                                    open_team_activity(st, false);
                                },
                                "Team Activity…"
                            }
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    cloud_menu_open.set(false);
                                    let mut settings_tab = st.settings_tab;
                                    settings_tab.set(crate::ui::settings_panel::SettingsTab::CloudSync);
                                    st.settings_tab_open.set(true);
                                    show_vars.set(false);
                                    show_settings.set(true);
                                },
                                "Cloud Settings…"
                            }
                        }
                    }
                }
                        }
                    }
                }
            } // top-nav

            {if is_loading() || (cloud_busy() && !server_open) {
                rsx! {
                    div { class: "loading-indicator",
                        span { class: "loading-spinner" }
                        span { if cloud_busy() { "Syncing…" } else { "Loading..." } }
                    }
                }
            } else {
                rsx! {}
            }}


            button {
                class: "top-search-pill",
                r#type: "button",
                title: "Search (⌘K), or commands with >",
                onclick: move |_| {
                    let mut p = st.show_palette;
                    p.set(true);
                },
                crate::ui::icons::ActionIcon { name: "search", size: 13 }
                span { class: "top-search-label", "Search" }
                kbd { class: "top-search-kbd", "⌘K" }
            }

            div { class: "top-end",
                if mock_port().is_some() || proxy_port().is_some() {
                    span { class: "top-live",
                        if let Some(p) = mock_port() {
                            span { class: "live-chip live-mock", title: "Mock running", "Mock :{p}" }
                        }
                        if let Some(p) = proxy_port() {
                            span { class: "live-chip live-proxy", title: "Capture proxy running", "Proxy :{p}" }
                        }
                    }
                }
                if let Some(conf) = conflict_state().filter(|_| !server_open) {
                    button {
                        class: "status-chip status-err",
                        style: "cursor: pointer; margin-right: 4px; font-weight: 700;",
                        title: "Click to resolve git merge conflicts in main section",
                        onclick: move |_| {
                            active_request_id.set(None);
                            editing_collection_id.set(None);
                            show_settings.set(false);
                        },
                        crate::ui::icons::ActionIcon { name: "git-merge", size: 15, style: "margin-right: 4px;".to_string() }
                        "{conf.files.len()} Conflicts"
                    }
                }
                if let Some(ref sess_name) = active_session_label {
                    span {
                        class: "live-chip live-mock",
                        title: "Isolated window session (separate auth tokens, cookies, and WS connections)",
                        "{sess_name}"
                    }
                }
                if server_open {
                    {
                        let status = (st.server_status)();
                        let (label, icon, help) = status.describe();
                        let class = match status {
                            ServerStatus::Syncing => "server-chip busy",
                            ServerStatus::SignedOut | ServerStatus::NoAccess | ServerStatus::Conflict | ServerStatus::Failed(_) => "server-chip problem",
                            _ => "server-chip",
                        };
                        let needs_sign_in = status == ServerStatus::SignedOut;
                        rsx! {
                            button {
                                class,
                                r#type: "button",
                                title: "{help}",
                                onclick: move |_| {
                                    if needs_sign_in {
                                        show_server.set(true);
                                    } else if conflict_state().is_some() {
                                        active_request_id.set(None);
                                        editing_collection_id.set(None);
                                        show_settings.set(false);
                                    } else {
                                        sync_now(st);
                                    }
                                },
                                crate::ui::icons::ActionIcon { name: icon, size: 13 }
                                span { "{label}" }
                            }
                        }
                    }
                }
                {
                    let cs = app_settings().cloud_sync;
                    if !server_open && cs.enabled && (!cs.remote_url.trim().is_empty() || !cs.clone_path.trim().is_empty()) {
                        let repo_entry = crate::core::RecentGitRepo {
                            remote_url: cs.remote_url.clone(),
                            clone_path: cs.clone_path.clone(),
                            last_branch: cs.last_branch.clone(),
                        };
                        let target_desc = repo_entry.display_target();
                        let branch = if cs.last_branch.trim().is_empty() {
                            "git".to_string()
                        } else {
                            cs.last_branch.trim().to_string()
                        };
                        rsx! {
                            button {
                                class: "cloud-branch-chip",
                                style: "cursor: pointer; border: 1px solid var(--info-border);",
                                title: "Active Git repo: {target_desc} · {branch} — click for Team Activity",
                                onclick: move |_| open_team_activity(st, false),
                                crate::ui::icons::ActionIcon { name: "branch", size: 13 }
                                span { "{branch}" }
                            }
                        }
                    } else {
                        rsx! {}
                    }
                }
                div { class: "top-nav-cluster",
                if let Some(upd) = available_update() {
                    div { class: "update-pill-group",
                        button {
                            class: "top-link update-pill-pulse",
                            title: format!("View update & install PutMan v{}", upd.latest_version),
                            onclick: move |_| {
                                let mut show_upd = st.show_update_modal;
                                show_upd.set(true);
                            },
                            span { class: "update-badge-dot" }
                            span {
                                if (st.installing_update)() {
                                    "Updating & Restarting…"
                                } else {
                                    "Update to v{upd.latest_version}"
                                }
                            }
                        }
                    }
                }
                button {
                    class: if show_settings() {
                        "top-icon top-icon-only top-icon-on"
                    } else {
                        "top-icon top-icon-only"
                    },
                    title: "Settings & preferences",
                    aria_label: "Settings",
                    onclick: move |_| {
                        if show_settings() {
                            show_settings.set(false);
                        } else {
                            st.settings_tab_open.set(true);
                            show_vars.set(false);
                            show_settings.set(true);
                        }
                    },
                    crate::ui::icons::ActionIcon { name: "settings", size: 15 }
                }
                button {
                    class: if avatar.is_some() { "top-avatar" } else { "top-icon top-icon-only" },
                    r#type: "button",
                    title: "{avatar_title}",
                    aria_label: "{avatar_title}",
                    aria_haspopup: "menu",
                    aria_expanded: if avatar_open() { "true" } else { "false" },
                    onclick: move |_| avatar_open.toggle(),
                    if let Some(letter) = &avatar {
                        "{letter}"
                    } else {
                        crate::ui::icons::ActionIcon { name: "users", size: 15 }
                    }
                    if super::team_pages::unread(st) > 0 { span { class: "avatar-dot", aria_label: "New notifications" } }
                }
                if avatar_open() { super::server_team::AvatarMenu { st, on_close: move |()| avatar_open.set(false) } }
                }
            }
        }
    }
}

fn spawn_new_putman_window(isolated_session: bool) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(exe);
    if isolated_session {
        let base_sessions = crate::storage::JsonStore::base_data_root().join("sessions");
        let mut n = 2usize;
        while base_sessions.join(format!("Session-{n}")).exists() && n < 99 {
            n += 1;
        }
        let label = format!("Session {n}");
        cmd.arg("--session").arg(&label);
        cmd.spawn().map_err(|e| e.to_string())?;
        Ok(label)
    } else {
        cmd.arg("--new-window");
        cmd.spawn().map_err(|e| e.to_string())?;
        Ok("Shared Window".to_string())
    }
}
