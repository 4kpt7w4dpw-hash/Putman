pub mod agent;
pub mod ai_request_page;
pub mod ai_settings;
pub mod settings_panes;
pub mod changelog_panel;
pub mod comments;
pub mod docs_page;
pub mod home;
pub mod governance_page;
pub mod insights;
pub mod integrations;
pub mod monitors;
pub mod network_page;
pub mod server_team;
pub mod team_pages;
pub mod cloud;
pub mod footer;
pub mod item_pages;
pub mod items;
pub mod mock_page;
pub mod perf_page;
pub mod browse_page;
pub mod kafka_page;
pub mod package_page;
pub mod flow_page;
pub mod source_menu;
pub mod spec_page;
pub mod data_page;
pub mod import_dialog;
pub mod modals;
pub mod nav_history;
pub mod live_actions;
pub mod protocol_actions;
pub mod right_sidebar;
pub mod cookie_manager;
pub mod save_dialog;
pub mod server_dialog;
pub mod server_sync;
pub mod vault_page;
pub mod state;
pub mod set_variable;
pub mod env_page;
pub mod runs;
pub mod var_edit;
pub mod vars_panel;
pub mod top_bar;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

use dioxus::prelude::*;

use crate::core::{
    find_example_across, TreeUndo,
    add_folder_under, add_request_under, apply_collection_map, apply_collection_var_edit,
    apply_env_var_edit, apply_environment_map, batch_duplicate_across, batch_move_items,
    check_for_updates, delete_needs_confirmation, detect_git_conflicts, duplicate_across,
    export_collection_v21, find_environment, find_request_across, flatten_collections, import_curl,
    lint_collections, lint_error_count, random_update_check_delay,
    generate_static_doc_html, generate_swagger_ui_html, insert_item_under,
    is_draft_dirty, is_git_repo, is_rebase_in_progress, load_synced_tree_with_secrets,
    move_item_to, push_console, push_history, remint_pasted_item, remove_across,
    rename_across, reorder_before, request_path_names, request_tab_display_name, resolve_ancestor_auth,
    save_example_to_request, save_request_to_collections, snapshot_tree_item, favorites_first,
    sort_collections_by, sort_parent_node_by, Collection, CollectionItem, ConsoleLine, Folder, NetRecord,
    HistoryEntry, HttpMethod, RequestDraft,
    RequestProtocol, ResponseView, SavedExample, UiSettings, VarResolveScope, HISTORY_MAX,
    default_zoom_percent,
};
use crate::runtime::{send_request_with_options, SendError, SendOptions, SentRequest};
use crate::storage::json_store::WindowGeometry;
use crate::storage::JsonStore;
use crate::core::shortcuts::Action;
use crate::ui::console_panel::ConsolePanel;
use crate::ui::loading::Spinner;
use crate::ui::request_builder::RequestBuilder;
use crate::ui::response_viewer::{PastCall, PastNote, ResponseViewer};
use crate::ui::settings_panel::{SettingsEvent, SettingsPanel};
use crate::ui::sidebar::{Sidebar, SidebarAction, SidebarEvent};
use crate::ui::env_selector::{EnvMenuAction, EnvSelector};
use crate::ui::workbench::footer::FooterBar;
use crate::ui::workbench::item_pages::{CollectionPage, ExamplePage, PageTabs};
use crate::ui::workbench::nav_history::{current_page, NavEntry};
use crate::ui::workbench::right_sidebar::RightSidebar;
use crate::ui::workbench::save_dialog::{SaveDialog, SaveRequestDialog, SaveTarget};
use crate::ui::workbench::modals::{StageToolPages, VarsPage, WorkbenchModals};
use crate::ui::workbench::protocol_actions::run_protocol_action;
use crate::ui::workbench::state::{
    apply_collection_env_pin, compute_split_pct, execute_tree_delete, sync_env_vars, ImpexModal,
    PageKind, PaneDrag, PendingCloseTab, PendingDelete, PendingWorkspaceSwitch, TreeClipboard, WorkbenchState,
};
use crate::ui::workbench::top_bar::TopBar;
use crate::ui::{
    ConflictResolver, ConflictState, DismissBackdrop, ToastContainer,
    ToastLevel,
};

fn open_environment(mut st: WorkbenchState, id: Uuid) {
    st.hide_stage_pages();
    st.editing_collection_id.set(Some(id));
}

/// `ids` from top to bottom as the tree shows them.
fn in_tree_order(collections: &[Collection], ids: &[Uuid]) -> Vec<Uuid> {
    flatten_collections(collections).into_iter().map(|r| r.id).filter(|id| ids.contains(id)).collect()
}

fn tree_item_label(collections: &[Collection], id: Uuid) -> String {
    flatten_collections(collections)
        .into_iter()
        .find(|r| r.id == id)
        .map(|r| r.name)
        .unwrap_or_else(|| "item".into())
}

fn apply_auto_update_info(
    info: crate::core::UpdateInfo,
    last_notified_ver: &std::rc::Rc<std::cell::RefCell<Option<String>>>,
    st: state::WorkbenchState,
    mut available_update: Signal<Option<crate::core::UpdateInfo>>,
    mut status_msg: Signal<String>,
) {
    if !info.has_update {
        return;
    }
    let is_new = last_notified_ver.borrow().as_deref() != Some(info.latest_version.as_str());
    if is_new {
        *last_notified_ver.borrow_mut() = Some(info.latest_version.clone());
        let msg = format!(
            "New version v{} available (current v{})",
            info.latest_version, info.current_version
        );
        status_msg.set(msg.clone());
        st.log_info(msg);
        available_update.set(Some(info));
        let mut show_upd = st.show_update_modal;
        show_upd.set(true);
    } else {
        available_update.set(Some(info));
    }
}

#[component]
pub fn Workbench() -> Element {
    let mut st = WorkbenchState::use_new();
    let capturing = crate::ui::capture_window::job().is_some();
    let mut draft = st.draft;
    let mut response = st.response;
    let mut responses = st.responses;
    let mut prev_responses = st.prev_responses;
    let mut collections = st.collections;
    let mut environments = st.environments;
    let mut active_env_id = st.active_env_id;
    let mut active_collection_id = st.active_collection_id;
    let mut active_request_id = st.active_request_id;
    let mut vars = st.vars;
    let mut history = st.history;
    let mut cookies = st.cookies;
    let mut console_lines = st.console_lines;
    let mut console_open = st.console_open;
    let mut status_msg = st.status_msg;
    let mut impex_modal = st.impex_modal;
    let mut loaded = st.loaded;
    let mut splash_visible = st.splash_visible;
    let mut splash_leaving = st.splash_leaving;
    let env_switch_overlay = st.env_switch_overlay;
    let mut fold_epoch = st.fold_epoch;
    let mut app_settings = st.app_settings;
    let mut data_root = st.data_root;
    let mut show_settings = st.show_settings;
    let mut settings_tab_open = st.settings_tab_open;
    let mut show_vars = st.show_vars;
    let mut vars_tab_open = st.vars_tab_open;
    let mut trash = st.trash;
    let mut open_tabs = st.open_tabs;
    let mut show_palette = st.show_palette;
    let mut preview_tab = st.preview_tab;
    let mut show_col_vars = st.show_col_vars;
    let mut col_vars_all = st.col_vars_all;
    let mut col_vars_open_id = st.col_vars_open_id;
    let mut editing_collection_id = st.editing_collection_id;
    let mut past_call = st.past_call;
    let mut conflict_state = st.conflict_state;
    let mut sidebar_drag = st.sidebar_drag;
    let mut sidebar_w = st.sidebar_w;
    let mut pane_drag = st.pane_drag;
    let mut pane_h = st.pane_h;
    let mut split_pct = st.split_pct;
    let mut console_h = st.console_h;
    let split_drag_pending =
        use_hook(|| std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
    let mut pending_delete = st.pending_delete;
    let mut pending_batch_move = st.pending_batch_move;
    let mut pending_close_tab = st.pending_close_tab;

    let active_draft_id = use_memo(move || draft().id);
    let request_env_memo = use_memo(move || st.compute_request_env_cache(active_draft_id()));
    let mut tree_clipboard = st.tree_clipboard;
    let mut available_update = st.available_update;
    let mut show_runner = st.show_runner;
    let _show_lint = st.show_lint;
    let mut show_tab_menu = st.show_tab_menu;
    let mut drag_tab_idx = st.drag_tab_idx;
    let mut tab_groups_enabled = st.tab_groups_enabled;
    let mut collapsed_tab_groups = st.collapsed_tab_groups;
    let custom_tab_groups = st.custom_tab_groups;
    let mut selected_menu_tabs = use_signal(std::collections::HashSet::<Uuid>::new);
    let mut renaming_tab_id = use_signal(|| None::<Uuid>);
    let mut rename_tab_draft = use_signal(String::new);
    let mut tab_ctx_menu = use_signal(|| None::<(Uuid, f64, f64)>);

    use_effect(move || {
        if let Some((_tid, x, y)) = tab_ctx_menu() {
            let script = crate::ui::floating_menu_place_script("tab-ctx-menu", x, y);
            spawn(async move {
                let _ = document::eval(&script).await;
            });
        }
    });
    let mut zoom_overlay = use_signal(|| None::<(u32, u64)>);

    use_context_provider(|| st);
    runs::use_scheduler(st);
    // Sync or a deletion elsewhere can take away the item whose page is open.
    use_effect(move || {
        let _ = (collections.read(), environments.read(), st.schedules.read(), st.runs.read());
        let mut st = st;
        st.close_missing_page();
    });

    let page = use_memo(move || current_page(st));
    use_effect(move || {
        let entry = page();
        if loaded() {
            let mut nav = st.nav;
            nav.write().visit(entry);
            if let NavEntry::Collection(id) = entry {
                let mut pages = st.page_tabs;
                let mut list = pages.peek().clone();
                if !list.iter().any(|(p, _)| *p == id) {
                    // One preview at a time, like request tabs.
                    match list.iter_mut().find(|(_, preview)| *preview) {
                        Some(slot) => slot.0 = id,
                        None => list.push((id, true)),
                    }
                    pages.set(list);
                }
            }
        }
    });
    // Keep the open tab in sight: a new tab lands past the edge once the strip is full.
    use_effect(move || {
        let _ = page();
        document::eval(
            "requestAnimationFrame(() => document.querySelector('.tab-strip .tab.active')?.scrollIntoView({ block: 'nearest', inline: 'nearest' }));",
        );
    });
    let can_open_page = move |entry: NavEntry| match entry {
        NavEntry::Request(id) => {
            open_tabs.read().iter().any(|t| t.id == id)
                || find_request_across(&collections.read(), id).is_some()
        }
        NavEntry::Collection(id) => {
            // page_kind only peeks: subscribe to what it looks at.
            let _ = (collections.read(), environments.read(), st.schedules.read(), st.runs.read());
            st.page_kind(id).is_some()
        }
        _ => true,
    };

    // Randomized background + wake-from-sleep update check state (wall-clock aware).
    let next_auto_update_at = use_hook(|| {
        std::rc::Rc::new(std::cell::RefCell::new(
            std::time::SystemTime::now() + random_update_check_delay(),
        ))
    });
    let update_check_busy = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(false)));
    let last_notified_update_ver =
        use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(None::<String>)));

    // Track & persist window position, size, and maximized state across launches.
    {
        let desktop = dioxus::desktop::use_window();
        let initial_geom = JsonStore::open_default()
            .ok()
            .and_then(|s| s.load_window_geometry());
        let last_geom = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(initial_geom)));
        let last_saved_at = use_hook(|| {
            std::rc::Rc::new(std::cell::RefCell::new(None::<std::time::Instant>))
        });

        // If restored position is off-screen (e.g. disconnected monitor), recenter on primary.
        use_hook(|| {
            let w = &desktop.window;
            if let Ok(pos) = w.outer_position() {
                let monitors: Vec<_> = w.available_monitors().collect();
                if !monitors.is_empty() {
                    let px = pos.x + 40;
                    let py = pos.y + 40;
                    let visible = monitors.iter().any(|m| {
                        let mp = m.position();
                        let ms = m.size();
                        px >= mp.x
                            && py >= mp.y
                            && px < mp.x + ms.width as i32
                            && py < mp.y + ms.height as i32
                    });
                    if !visible {
                        w.set_outer_position(dioxus::desktop::tao::dpi::PhysicalPosition::new(
                            80, 80,
                        ));
                    }
                }
            }
        });

        let desktop_ev = desktop.clone();
        let next_upd_ev = next_auto_update_at.clone();
        let upd_busy_ev = update_check_busy.clone();
        let last_ver_ev = last_notified_update_ver.clone();
        dioxus::desktop::use_wry_event_handler(move |event, _| {
            use dioxus::desktop::tao::event::{Event, WindowEvent};

            let capture = |prev: Option<WindowGeometry>| -> Option<WindowGeometry> {
                let w = &desktop_ev.window;
                if w.is_minimized() {
                    return None;
                }
                let maximized = w.is_maximized();
                if maximized {
                    return prev.map(|mut g| {
                        g.maximized = true;
                        g
                    });
                }
                let pos = w.outer_position().ok()?;
                #[cfg(target_os = "macos")]
                let geom = {
                    let scale = w.scale_factor();
                    let lpos = pos.to_logical::<i32>(scale);
                    let lsize = w.outer_size().to_logical::<u32>(scale);
                    let titlebar_adj = if w.is_decorated() { 28 } else { 0 };
                    WindowGeometry {
                        x: lpos.x,
                        y: lpos.y,
                        width: lsize.width,
                        height: lsize.height.saturating_sub(titlebar_adj),
                        maximized: false,
                        logical: true,
                    }
                };
                #[cfg(not(target_os = "macos"))]
                let geom = {
                    let psize = w.inner_size();
                    WindowGeometry {
                        x: pos.x,
                        y: pos.y,
                        width: psize.width,
                        height: psize.height,
                        maximized: false,
                        logical: false,
                    }
                };
                geom.is_sane().then_some(geom)
            };

            let persist = |geom: &WindowGeometry| {
                if let Ok(store) = JsonStore::open_default() {
                    let _ = store.save_window_geometry(geom);
                }
            };

            match event {
                Event::WindowEvent {
                    event: WindowEvent::Moved(_) | WindowEvent::Resized(_),
                    ..
                } => {
                    let prev = *last_geom.borrow();
                    if let Some(g) = capture(prev) {
                        *last_geom.borrow_mut() = Some(g);
                        let now = std::time::Instant::now();
                        let should_write = last_saved_at
                            .borrow()
                            .map(|t| now.duration_since(t) >= Duration::from_millis(500))
                            .unwrap_or(true);
                        if should_write {
                            persist(&g);
                            *last_saved_at.borrow_mut() = Some(now);
                        }
                    }
                }
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested | WindowEvent::Focused(false),
                    ..
                } => {
                    let prev = *last_geom.borrow();
                    if let Some(g) = capture(prev) {
                        *last_geom.borrow_mut() = Some(g);
                        persist(&g);
                        *last_saved_at.borrow_mut() = Some(std::time::Instant::now());
                    }
                }
                Event::WindowEvent {
                    event: WindowEvent::Focused(true),
                    ..
                } => {
                    let now = std::time::SystemTime::now();
                    if now >= *next_upd_ev.borrow() && !upd_busy_ev.get() {
                        *next_upd_ev.borrow_mut() = now + random_update_check_delay();
                        upd_busy_ev.set(true);
                        let upd_busy_task = upd_busy_ev.clone();
                        let last_ver_task = last_ver_ev.clone();
                        let st_upd = st;
                        let avail_upd = available_update;
                        let status_upd = status_msg;
                        spawn(async move {
                            let tel_enabled = st_upd.app_settings.peek().telemetry_enabled;
                            let (info, _) = tokio::join!(
                                tokio::task::spawn_blocking(check_for_updates),
                                tokio::task::spawn_blocking(move || {
                                    crate::core::telemetry::maybe_ping_daily(tel_enabled)
                                }),
                            );
                            let info = info.ok().flatten();
                            upd_busy_task.set(false);
                            if let Some(info) = info {
                                apply_auto_update_info(
                                    info,
                                    &last_ver_task,
                                    st_upd,
                                    avail_upd,
                                    status_upd,
                                );
                            }
                        });
                    }
                }
                Event::LoopDestroyed => {
                    if let Some(g) = *last_geom.borrow() {
                        persist(&g);
                    }
                }
                _ => {}
            }
        });
    }

    use_future(move || server_sync::watch(st));

    use_effect(move || {
        if loaded() {
            return;
        }
        let mut st = st;
        if let Ok(store) = JsonStore::open_default() {
            match store.load() {
                Ok(snap) => {
                    let active_store = JsonStore::open_for_settings(&snap.settings).unwrap_or(store);
                    let snap = active_store.load().unwrap_or(snap);
                    data_root.set(active_store.root().display().to_string());
                    st.apply_snapshot(snap, active_store.root());
                }
                Err(e) => status_msg.set(format!("load error: {e}")),
            }
        }
        fold_epoch.set(fold_epoch() + 1);
        loaded.set(true);

        // Startup recovery: detect any abandoned rebase or unresolved conflicts in the cloud clone.
        {
            let s_now = app_settings();
            let root_now = data_root();
            if s_now.cloud_sync.enabled && !root_now.trim().is_empty() {
                let clone_path = s_now
                    .cloud_sync
                    .resolved_clone_path(std::path::Path::new(&root_now));
                let st_boot = st;
                spawn(async move {
                    let res = tokio::task::spawn_blocking(move || {
                        if !is_git_repo(&clone_path) {
                            return None;
                        }
                        let conflicts = detect_git_conflicts(&clone_path).unwrap_or_default();
                        let rebasing = is_rebase_in_progress(&clone_path);
                        if !conflicts.is_empty() || rebasing {
                            Some((clone_path, conflicts, rebasing))
                        } else {
                            None
                        }
                    })
                    .await;
                    if let Ok(Some((cp, conflicts, rebasing))) = res {
                        crate::ui::workbench::cloud::open_conflicts_if_any(
                            st_boot, cp, conflicts, rebasing,
                        );
                    }
                });
            }
        }
        if sidebar_drag().is_none() {
            sidebar_w.set(app_settings().ui.sidebar_width_px as f64);
        }
        if pane_drag().is_none() {
            pane_h.set(app_settings().ui.request_pane_height_px as f64);
            split_pct.set(app_settings().ui.request_split_pct as f64);
            console_h.set(app_settings().ui.console_height_px as f64);
        }
            let splash_hold = app_settings().ui.clamped().splash_min_ms as u64;
        // One-time migration: switch upgraded users to side-by-side (`Row`) default once,
        // and open "What's New" stage tab once per updated app version.
        {
            let mut cur_settings = app_settings();
            let mut dirty = cur_settings.ui.migrate_default_layout();
            if !capturing && crate::core::should_open_whats_new(
                &cur_settings.last_seen_version,
                crate::core::CURRENT_VERSION,
            ) {
                let prev = cur_settings.last_seen_version.clone();
                let mut st_wn = st;
                st_wn.upgraded_from_version.set(if prev.is_empty() { None } else { Some(prev) });
                st_wn.hide_stage_pages();
                st_wn.whats_new_tab_open.set(true);
                st_wn.show_whats_new.set(true);
                cur_settings.last_seen_version = crate::core::CURRENT_VERSION.to_string();
                dirty = true;
            }
            if !capturing {
                let current_tools = crate::core::mcp_server::mcp_tool_names();
                let added_tools =
                    crate::core::mcp_server::new_mcp_tools(&cur_settings.last_seen_mcp_tools, &current_tools);
                if !added_tools.is_empty() {
                    let mut st_mcp = st;
                    st_mcp.mcp_install_status.set(None);
                    st_mcp.new_mcp_tools_modal.set(added_tools);
                }
                if cur_settings.last_seen_mcp_tools != current_tools {
                    cur_settings.last_seen_mcp_tools = current_tools;
                    dirty = true;
                }
            }
            if dirty {
                let mut st_wn = st;
                let mut app_settings_sig = app_settings;
                app_settings_sig.set(cur_settings);
                st_wn.persist_now();
            }
        }
        let next_upd_boot = next_auto_update_at.clone();
        let upd_busy_boot = update_check_busy.clone();
        let last_ver_boot = last_notified_update_ver.clone();
        spawn(async move {
            tokio::time::sleep(Duration::from_millis(splash_hold)).await;
            splash_leaving.set(true);
            tokio::time::sleep(Duration::from_millis(320)).await;
            splash_visible.set(false);
            if let Some(job) = crate::ui::capture_window::job() {
                // Screenshot window: show the recorded run on the Runner results
                // screen once boot has restored tabs; no telemetry or update checks.
                st.hide_stage_pages();
                if let Some(col) = &job.collection {
                    if !st.collections.peek().iter().any(|c| c.id == col.id) {
                        st.collections.write().push(col.clone());
                    }
                }
                if job.collection_id.is_some() {
                    st.active_collection_id.set(job.collection_id);
                }
                if let Some(shot) = &job.request {
                    let d = shot.draft.clone();
                    let view = std::sync::Arc::new(shot.response.clone());
                    let mut tabs = st.open_tabs.peek().clone();
                    tabs.retain(|t| t.id != d.id);
                    tabs.push(d.clone());
                    st.open_tabs.set(tabs);
                    st.draft.set(d.clone());
                    st.active_request_id.set(Some(d.id));
                    st.responses.write().insert(d.id, view.clone());
                    st.response.set(Some(view));
                } else {
                    let env = job.setup.environment.as_ref();
                    if let Some(env) = env {
                        if !st.environments.peek().iter().any(|e| e.id == env.id) {
                            st.environments.write().push(env.clone());
                        }
                    }
                    st.active_env_id.set(env.map(|e| e.id));
                    st.runner_report.set(Some(job.report()));
                    st.runner_tab_open.set(true);
                    st.show_runner.set(true);
                }
                return;
            }

            let tel_boot = st.app_settings.peek().telemetry_enabled;
            tokio::task::spawn_blocking(move || {
                crate::core::telemetry::maybe_ping_daily(tel_boot);
            });

            upd_busy_boot.set(true);
            let mut info = tokio::task::spawn_blocking(check_for_updates)
                .await
                .ok()
                .flatten();
            if info.is_none() {
                tokio::time::sleep(Duration::from_secs(3)).await;
                info = tokio::task::spawn_blocking(check_for_updates)
                    .await
                    .ok()
                    .flatten();
            }
            upd_busy_boot.set(false);
            *next_upd_boot.borrow_mut() =
                std::time::SystemTime::now() + random_update_check_delay();

            if let Some(info) = info {
                if info.has_update {
                    *last_ver_boot.borrow_mut() = Some(info.latest_version.clone());
                    let msg = format!(
                        "New version v{} available (current v{})",
                        info.latest_version, info.current_version
                    );
                    status_msg.set(msg.clone());
                    st.log_info(msg);
                    available_update.set(Some(info));
                    let mut show_upd = st.show_update_modal;
                    show_upd.set(true);
                } else {
                    st.log_info(format!("PutMan v{} is up to date", info.current_version));
                }
            }

            // Periodic randomized background check for long-running / never-closed sessions.
            loop {
                tokio::time::sleep(random_update_check_delay()).await;
                let now = std::time::SystemTime::now();
                if now < *next_upd_boot.borrow() || upd_busy_boot.get() {
                    continue;
                }
                *next_upd_boot.borrow_mut() = now + random_update_check_delay();
                upd_busy_boot.set(true);
                let tel_loop = st.app_settings.peek().telemetry_enabled;
                let (info, _) = tokio::join!(
                    tokio::task::spawn_blocking(check_for_updates),
                    tokio::task::spawn_blocking(move || {
                        crate::core::telemetry::maybe_ping_daily(tel_loop)
                    }),
                );
                let info = info.ok().flatten();
                upd_busy_boot.set(false);
                if let Some(info) = info {
                    apply_auto_update_info(info, &last_ver_boot, st, available_update, status_msg);
                }
            }
        });

        // Watch collections.json for external MCP / CLI writes so running GUI adopts them instead of reverting.
        let mut watch_st = st;
        spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(3000)).await;
                if *watch_st.cloud_busy.peek() {
                    continue;
                }
                let root = watch_st.data_root.peek().clone();
                let store = if !root.trim().is_empty() {
                    JsonStore::open_path(&root)
                } else {
                    JsonStore::open_for_settings(&watch_st.app_settings.peek())
                };
                let Ok(store) = store else {
                    continue;
                };
                if !crate::ui::workbench::state::external_collections_mtime_changed(store.root()) {
                    continue;
                }
                if let Ok(Some(disk_cols)) = store.load_collections_from_disk() {
                    crate::ui::workbench::state::record_gui_collections_mtime(store.root());
                    let old_cols = (watch_st.collections)();
                    if disk_cols != old_cols {
                        let cur_draft = (watch_st.draft)();
                        if !is_draft_dirty(&cur_draft, &old_cols) {
                            if let Some((_, updated)) = find_request_across(&disk_cols, cur_draft.id) {
                                watch_st.draft.set(updated.clone());
                            }
                        }
                        let mut tabs = (watch_st.open_tabs)();
                        let mut tabs_changed = false;
                        for tab in tabs.iter_mut() {
                            if !is_draft_dirty(tab, &old_cols) {
                                if let Some((_, updated)) = find_request_across(&disk_cols, tab.id) {
                                    if *tab != *updated {
                                        *tab = updated.clone();
                                        tabs_changed = true;
                                    }
                                }
                            }
                        }
                        if tabs_changed {
                            watch_st.open_tabs.set(tabs);
                        }
                        watch_st.collections.set(disk_cols);
                        watch_st.status_msg.set("synced external collection update".into());
                    }
                }
            }
        });
    });

    use_effect(move || {
        let _ = app_settings();
        if sidebar_drag().is_none() {
            sidebar_w.set(app_settings().ui.sidebar_width_px as f64);
        }
        if pane_drag().is_none() {
            pane_h.set(app_settings().ui.request_pane_height_px as f64);
            split_pct.set(app_settings().ui.request_split_pct as f64);
            console_h.set(app_settings().ui.console_height_px as f64);
        }
    });

    // Auto-close floating dropdown menus & toggle DOM `.inert` ONLY when a priority modal opens.
    // (Setting `inert` via JS property removes the HTML attribute cleanly when false, avoiding `inert="false"`.)
    use_effect(move || {
        let modal_active = st.has_active_modal();
        if modal_active {
            let mut st = st;
            st.close_header_menus();
            show_tab_menu.set(false);
            tab_ctx_menu.set(None);
        }
        let flag = if modal_active { "true" } else { "false" };
        spawn(async move {
            let script = format!(
                r#"
                document.querySelectorAll('.app-shell > .top-bar, .app-shell > .sidebar-slot, .app-shell > .workbench')
                    .forEach((el) => {{ el.inert = {flag}; }});
                "#
            );
            let _ = document::eval(&script).await;
        });
    });

    use_effect(move || {
        let zoom_pct = app_settings().ui.zoom_percent;
        let factor = (zoom_pct as f64) / 100.0;
        let script = format!(
            r#"
            (function() {{
                const factor = {factor:.2};
                if (document.documentElement) {{
                    document.documentElement.style.zoom = factor;
                }}
                if (!window.__putman_input_hygiene_installed) {{
                    window.__putman_input_hygiene_installed = true;
                    const disableSmartText = (el) => {{
                        if (!el || !el.matches) return;
                        if (el.matches('input, textarea, [contenteditable]')) {{
                            if (!el.hasAttribute('autocapitalize')) el.setAttribute('autocapitalize', 'off');
                            if (!el.hasAttribute('autocorrect')) el.setAttribute('autocorrect', 'off');
                            if (!el.hasAttribute('spellcheck')) el.setAttribute('spellcheck', 'false');
                        }}
                    }};
                    document.querySelectorAll('input, textarea, [contenteditable]').forEach(disableSmartText);
                    document.addEventListener('focusin', (e) => disableSmartText(e.target), true);
                }}
                if (!window.__putman_zoom_listener_installed) {{
                    window.__putman_zoom_listener_installed = true;
                    window.addEventListener('keydown', function(e) {{
                        const isMeta = e.metaKey || e.ctrlKey;

                        if (e.key === 'Escape') {{
                            const pal = document.querySelector('.palette-search-input');
                            if (pal && (document.activeElement === pal || pal.contains(document.activeElement))) {{
                                setTimeout(function() {{
                                    let target = window.__putman_last_focused;
                                    if (!target || !document.contains(target) || target.classList.contains('palette-search-input')) {{
                                        target = document.getElementById('np-url-input') || document.querySelector('.url-input');
                                    }}
                                    if (target && typeof target.focus === 'function') {{
                                        target.focus();
                                        if (target.id === 'np-url-input' && typeof target.select === 'function') {{
                                            target.select();
                                        }}
                                    }}
                                }}, 10);
                            }}
                        }}

                        if (!isMeta && !(e.ctrlKey && e.key === 'Tab')) return;
                        if (document.querySelector('.app-shell.modal-open, .modal-backdrop')) return;

                        if (e.ctrlKey && !e.metaKey && e.key === 'Tab') {{
                            e.preventDefault();
                            e.stopPropagation();
                            const btn = document.getElementById(e.shiftKey ? 'putman-btn-prev-tab' : 'putman-btn-next-tab');
                            if (btn) btn.click();
                            return;
                        }}

                        if (isMeta && (e.key === 'k' || e.key === 'K' || e.key === 'p' || e.key === 'P')) {{
                            const cur = document.activeElement;
                            if (cur && cur !== document.body && !cur.classList.contains('palette-search-input')) {{
                                window.__putman_last_focused = cur;
                            }}
                        }}

                        if (e.code === 'Equal' || e.code === 'NumpadAdd' || e.key === '=' || e.key === '+') {{
                            e.preventDefault();
                            e.stopPropagation();
                            const btn = document.getElementById('putman-btn-zoom-in');
                            if (btn) btn.click();
                            return;
                        }}

                        if (e.code === 'Minus' || e.code === 'NumpadSubtract' || e.key === '-' || e.key === '_') {{
                            e.preventDefault();
                            e.stopPropagation();
                            const btn = document.getElementById('putman-btn-zoom-out');
                            if (btn) btn.click();
                            return;
                        }}

                        if (e.code === 'Digit0' || e.code === 'Numpad0' || e.key === '0') {{
                            e.preventDefault();
                            e.stopPropagation();
                            const btn = document.getElementById('putman-btn-zoom-reset');
                            if (btn) btn.click();
                            return;
                        }}

                        if (!e.shiftKey && !e.altKey) {{
                            const k = (e.key || '').toLowerCase();
                            if (k === 'w') {{
                                e.preventDefault();
                                e.stopPropagation();
                                const btn = document.getElementById('putman-btn-close-tab');
                                if (btn) btn.click();
                                return;
                            }}
                            if (k === 't') {{
                                e.preventDefault();
                                e.stopPropagation();
                                const btn = document.getElementById('putman-btn-new-tab');
                                if (btn) btn.click();
                                return;
                            }}
                            if (k === 'l') {{
                                e.preventDefault();
                                e.stopPropagation();
                                const urlEl = document.getElementById('np-url-input') || document.querySelector('.url-input');
                                if (urlEl && typeof urlEl.focus === 'function') {{
                                    urlEl.focus();
                                    if (typeof urlEl.select === 'function') urlEl.select();
                                }}
                                return;
                            }}
                            if (k === 's') {{
                                e.preventDefault();
                                e.stopPropagation();
                                const btn = document.getElementById('putman-btn-save');
                                if (btn) btn.click();
                                return;
                            }}
                            if (k === 'r') {{
                                e.preventDefault();
                                e.stopPropagation();
                                const btn = document.getElementById('putman-btn-send');
                                if (btn) btn.click();
                                return;
                            }}
                            if (e.key === 'Enter') {{
                                e.preventDefault();
                                e.stopPropagation();
                                const btn = document.getElementById('putman-btn-send');
                                if (btn) btn.click();
                                return;
                            }}
                            if (k >= '1' && k <= '9') {{
                                e.preventDefault();
                                e.stopPropagation();
                                const btn = document.getElementById('putman-btn-tab-' + k);
                                if (btn) btn.click();
                                return;
                            }}
                        }}

                        if ((e.shiftKey && !e.altKey && (e.code === 'BracketRight' || e.key === '}}' || e.key === ']'))
                            || (e.altKey && !e.shiftKey && e.key === 'ArrowRight')) {{
                            e.preventDefault();
                            e.stopPropagation();
                            const btn = document.getElementById('putman-btn-next-tab');
                            if (btn) btn.click();
                            return;
                        }}

                        if ((e.shiftKey && !e.altKey && (e.code === 'BracketLeft' || e.key === '{{' || e.key === '['))
                            || (e.altKey && !e.shiftKey && e.key === 'ArrowLeft')) {{
                            e.preventDefault();
                            e.stopPropagation();
                            const btn = document.getElementById('putman-btn-prev-tab');
                            if (btn) btn.click();
                            return;
                        }}
                    }}, {{ capture: true }});
                }}
            }})();
            "#
        );
        spawn(async move {
            let _ = document::eval(&script).await;
        });
    });

    let do_zoom_in = use_callback(move |_| {
        let st = st;
        let mut s = app_settings();
        let old_z = s.ui.zoom_percent;
        let new_z = UiSettings::clamp_zoom_percent(old_z.saturating_add(UiSettings::ZOOM_STEP_PERCENT));
        if new_z != old_z {
            s.ui.zoom_percent = new_z;
            app_settings.set(s);
            st.persist_local();
        }
        status_msg.set(format!("Zoom: {new_z}%"));
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        zoom_overlay.set(Some((new_z, epoch)));
        spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            if let Some((_, ep)) = zoom_overlay() {
                if ep == epoch {
                    zoom_overlay.set(None);
                }
            }
        });
    });

    let do_zoom_out = use_callback(move |_| {
        let st = st;
        let mut s = app_settings();
        let old_z = s.ui.zoom_percent;
        let new_z = UiSettings::clamp_zoom_percent(old_z.saturating_sub(UiSettings::ZOOM_STEP_PERCENT));
        if new_z != old_z {
            s.ui.zoom_percent = new_z;
            app_settings.set(s);
            st.persist_local();
        }
        status_msg.set(format!("Zoom: {new_z}%"));
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        zoom_overlay.set(Some((new_z, epoch)));
        spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            if let Some((_, ep)) = zoom_overlay() {
                if ep == epoch {
                    zoom_overlay.set(None);
                }
            }
        });
    });

    let do_zoom_reset = use_callback(move |_| {
        let st = st;
        let mut s = app_settings();
        let new_z = default_zoom_percent();
        if s.ui.zoom_percent != new_z {
            s.ui.zoom_percent = new_z;
            app_settings.set(s);
            st.persist_local();
        }
        status_msg.set(format!("Zoom reset: {new_z}%"));
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        zoom_overlay.set(Some((new_z, epoch)));
        spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            if let Some((_, ep)) = zoom_overlay() {
                if ep == epoch {
                    zoom_overlay.set(None);
                }
            }
        });
    });

    let do_save = use_callback(move |_| {
        let mut st = st;
        let cur = draft();
        // Nothing open to save (home, or all tabs closed).
        if !open_tabs.peek().iter().any(|t| t.id == cur.id) {
            return;
        }
        let mut cols = collections();
        if find_request_across(&cols, cur.id).is_none() {
            st.save_dialog.set(Some(SaveDialog {
                draft: cur,
                save_as: false,
                close_tab: false,
            }));
            return;
        }
        let owner = save_request_to_collections(&mut cols, active_collection_id(), cur.clone());
        let req_id = cur.id;
        collections.set(cols);
        active_collection_id.set(Some(owner));
        active_request_id.set(Some(req_id));
        if preview_tab() == Some(req_id) {
            preview_tab.set(None);
        }
        let mut tabs = open_tabs();
        if let Some(slot) = tabs.iter_mut().find(|t| t.id == req_id) {
            *slot = cur.clone();
            open_tabs.set(tabs);
        }
        st.persist_now();
        status_msg.set(format!("saved '{}'", cur.name));
        st.notify(format!("Saved '{}'", cur.name), ToastLevel::Success);
    });

    let do_new_tab = use_callback(move |_| {
        let req = RequestDraft {
            name: "Untitled Request".into(),
            ..Default::default()
        };
        let mut tabs = open_tabs();
        let cur = draft();
        if tabs.iter().any(|t| t.id == cur.id) {
            if let Some(t) = tabs.iter_mut().find(|t| t.id == cur.id) {
                *t = cur.clone();
            }
        }
        tabs.push(req.clone());
        open_tabs.set(tabs);
        draft.set(req);
        active_request_id.set(None);
        editing_collection_id.set(None);
        st.hide_stage_pages();
        response.set(None);
        status_msg.set("new tab (unsaved)".into());
    });

    let do_force_close_tab = use_callback(move |tab_id: Uuid| {
        let mut tabs = open_tabs();
        let cur = draft();
        let Some(idx) = tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };
        let closing_active = cur.id == tab_id;
        tabs.remove(idx);

        if tabs.is_empty() {
            active_request_id.set(None);
            response.set(None);
            draft.set(RequestDraft::default());
            open_tabs.set(tabs.clone());
            let mut st = st;
            st.cleanup_closed_tabs(&tabs, None);
            st.persist_now();
            status_msg.set("tab closed".into());
            return;
        }

        let mut next_active = Some(cur.id);
        if closing_active {
            let next_idx = if idx < tabs.len() {
                idx
            } else {
                tabs.len() - 1
            };
            let next = tabs[next_idx].clone();
            next_active = Some(next.id);
            draft.set(next.clone());
            active_request_id.set(Some(next.id));
            let resp_map = responses();
            if let Some(cached) = resp_map.get(&next.id).cloned() {
                response.set(Some(cached));
            } else {
                response.set(None);
            }
        }
        open_tabs.set(tabs.clone());
        let mut st = st;
        st.cleanup_closed_tabs(&tabs, next_active);
        st.persist_now();
        status_msg.set("tab closed".into());
    });

    let do_save_to = use_callback(move |target: SaveTarget| {
        let mut st = st;
        let SaveDialog {
            draft: mut saved,
            save_as,
            close_tab,
        } = target.dialog;
        if save_as {
            saved.id = Uuid::new_v4();
        }
        let mut cols = collections();
        if !add_request_under(&mut cols, target.parent_id, saved.clone()) {
            st.notify("That collection or folder no longer exists", ToastLevel::Error);
            return;
        }
        let owner = find_request_across(&cols, saved.id).map(|(id, _)| id);
        collections.set(cols);
        let mut tabs = open_tabs();
        let cur = draft();
        if let Some(slot) = tabs.iter_mut().find(|t| t.id == cur.id) {
            *slot = cur.clone();
        }
        match tabs.iter_mut().find(|t| t.id == saved.id) {
            Some(slot) => *slot = saved.clone(),
            None => tabs.push(saved.clone()),
        }
        open_tabs.set(tabs);
        if save_as || cur.id == saved.id {
            draft.set(saved.clone());
            active_request_id.set(Some(saved.id));
            active_collection_id.set(owner);
            if save_as {
                response.set(None);
            }
        }
        st.persist_now();
        status_msg.set(format!("saved '{}'", saved.name));
        st.notify(format!("Saved '{}'", saved.name), ToastLevel::Success);
        if close_tab {
            do_force_close_tab(saved.id);
        }
    });

    let do_close_tab = use_callback(move |tab_id: Uuid| {
        let tabs = open_tabs();
        let cur = draft();
        let target_draft = if cur.id == tab_id {
            cur
        } else if let Some(t) = tabs.iter().find(|t| t.id == tab_id) {
            t.clone()
        } else {
            return;
        };

        if is_draft_dirty(&target_draft, &collections()) {
            pending_close_tab.set(Some(PendingCloseTab {
                tab_id,
                draft: target_draft,
            }));
        } else {
            do_force_close_tab(tab_id);
        }
    });

    let do_switch_tab = use_callback(move |tid: Uuid| {
        let mut tabs = open_tabs();
        let cur = draft();
        if let Some(slot) = tabs.iter_mut().find(|x| x.id == cur.id) {
            *slot = cur;
        }
        if let Some(found) = tabs.iter().find(|x| x.id == tid).cloned() {
            draft.set(found.clone());
            active_request_id.set(Some(tid));
            editing_collection_id.set(None);
            st.hide_stage_pages();
            if let Some((col_id, _)) = find_request_across(&collections(), tid) {
                active_collection_id.set(Some(col_id));
                if let Some(col) = collections().iter().find(|c| c.id == col_id) {
                    let mut v = vars();
                    v.collection = col.variables_map();
                    vars.set(v);
                }
            }
            let mut resp_map = responses();
            let mut prev_map = prev_responses();
            state::prune_response_cache(&mut resp_map, &mut prev_map, &tabs, Some(tid));
            if let Some(cached) = resp_map.get(&tid).cloned() {
                response.set(Some(cached));
            } else {
                response.set(None);
            }
            responses.set(resp_map);
            prev_responses.set(prev_map);
        }
        open_tabs.set(tabs);
    });

    let do_close_active_tab = use_callback(move |_| {
        if let NavEntry::Collection(id) = page() {
            let mut st = st;
            st.close_page(id);
        } else if show_settings() {
            settings_tab_open.set(false);
            show_settings.set(false);
        } else if show_vars() {
            let mut st = st;
            vars_tab_open.set(false);
            show_vars.set(false);
            st.persist();
        } else if show_runner() {
            let mut st = st;
            st.runner_tab_open.set(false);
            show_runner.set(false);
        } else if (st.show_perf)() {
            let mut st = st;
            st.perf_tab_open.set(false);
            st.show_perf.set(false);
        } else if (st.show_team)() {
            let mut st = st;
            st.team_tab_open.set(false);
            st.show_team.set(false);
        } else if (st.show_lint)() {
            let mut st = st;
            st.lint_tab_open.set(false);
            st.show_lint.set(false);
        } else if (st.show_whats_new)() {
            let mut st = st;
            st.whats_new_tab_open.set(false);
            st.show_whats_new.set(false);
        } else {
            do_close_tab(draft().id);
        }
    });

    let do_step_tab = use_callback(move |delta: isize| {
        let tabs = open_tabs();
        if tabs.len() <= 1 {
            return;
        }
        let cur_id = draft().id;
        let cur_idx = tabs.iter().position(|t| t.id == cur_id).unwrap_or(0) as isize;
        let len = tabs.len() as isize;
        let next_idx = ((cur_idx + delta).rem_euclid(len)) as usize;
        if let Some(target) = tabs.get(next_idx) {
            do_switch_tab(target.id);
        }
    });

    let do_switch_tab_num = use_callback(move |digit: usize| {
        let tabs = open_tabs();
        if tabs.is_empty() || digit == 0 {
            return;
        }
        let target = if digit == 9 && tabs.len() > 9 {
            tabs.last()
        } else {
            tabs.get(digit - 1)
        };
        if let Some(t) = target {
            do_switch_tab(t.id);
        }
    });

    let do_reorder_tab = use_callback(move |(from_idx, to_idx): (usize, usize)| {
        if from_idx == to_idx {
            return;
        }
        let mut tabs = open_tabs();
        if from_idx < tabs.len() && to_idx < tabs.len() {
            let item = tabs.remove(from_idx);
            tabs.insert(to_idx, item);
            open_tabs.set(tabs);
            st.persist();
        }
    });

    let do_close_other_tabs = use_callback(move |keep_id: Uuid| {
        let mut tabs = open_tabs();
        let cur = draft();
        tabs.retain(|t| t.id == keep_id);
        if cur.id != keep_id {
            if let Some(target) = tabs.first().cloned() {
                draft.set(target.clone());
                active_request_id.set(Some(target.id));
                let resp_map = responses();
                response.set(resp_map.get(&target.id).cloned());
            }
        }
        open_tabs.set(tabs.clone());
        let mut st = st;
        st.cleanup_closed_tabs(&tabs, active_request_id());
        st.persist();
        status_msg.set("other tabs closed".into());
    });

    let do_close_tabs_to_right = use_callback(move |target_id: Uuid| {
        let mut tabs = open_tabs();
        if let Some(pos) = tabs.iter().position(|t| t.id == target_id) {
            let cur = draft();
            let cur_pos = tabs.iter().position(|t| t.id == cur.id);
            tabs.truncate(pos + 1);
            if let Some(cp) = cur_pos {
                if cp > pos {
                    if let Some(target) = tabs.last().cloned() {
                        draft.set(target.clone());
                        active_request_id.set(Some(target.id));
                        let resp_map = responses();
                        response.set(resp_map.get(&target.id).cloned());
                    }
                }
            }
            open_tabs.set(tabs.clone());
            let mut st = st;
            st.cleanup_closed_tabs(&tabs, active_request_id());
            st.persist();
            status_msg.set("tabs to right closed".into());
        }
    });

    let do_close_all_tabs = use_callback(move |_| {
        open_tabs.set(Vec::new());
        active_request_id.set(None);
        response.set(None);
        draft.set(RequestDraft::default());
        let mut st = st;
        st.cleanup_closed_tabs(&[], None);
        st.persist();
        status_msg.set("all tabs closed".into());
    });

    let mut apply_retained_tabs = move |mut tabs: Vec<RequestDraft>, msg: &str| {
        let mut st = st;
        let cur = draft();
        if tabs.is_empty() {
            open_tabs.set(Vec::new());
            active_request_id.set(None);
            response.set(None);
            draft.set(RequestDraft::default());
            st.cleanup_closed_tabs(&[], None);
        } else {
            let next_active = if tabs.iter().any(|t| t.id == cur.id) {
                cur.id
            } else {
                let target = tabs.last().cloned().unwrap();
                let tid = target.id;
                draft.set(target);
                active_request_id.set(Some(tid));
                let resp_map = responses();
                response.set(resp_map.get(&tid).cloned());
                tid
            };
            if let Some(slot) = tabs.iter_mut().find(|t| t.id == cur.id) {
                *slot = cur;
            }
            open_tabs.set(tabs.clone());
            st.cleanup_closed_tabs(&tabs, Some(next_active));
        }
        st.persist();
        status_msg.set(msg.into());
    };

    let do_close_tabs_to_left = use_callback(move |target_id: Uuid| {
        let mut tabs = open_tabs();
        if let Some(pos) = tabs.iter().position(|t| t.id == target_id) {
            if pos > 0 {
                tabs.drain(0..pos);
                apply_retained_tabs(tabs, "tabs to left closed");
            }
        }
    });

    let do_close_clean_tabs = use_callback(move |_| {
        let cols = collections();
        let cur = draft();
        let mut tabs = open_tabs();
        tabs.retain(|t| {
            let check = if t.id == cur.id { &cur } else { t };
            is_draft_dirty(check, &cols)
        });
        apply_retained_tabs(tabs, "unmodified tabs closed");
    });

    let do_close_group_tabs = use_callback(move |group_key: String| {
        let cols = collections();
        let custom = custom_tab_groups();
        let mut tabs = open_tabs();
        tabs.retain(|t| tab_group_key_and_label(&cols, &custom, t.id).0 != group_key);
        apply_retained_tabs(tabs, "tab group closed");
    });

    let do_close_selected_tabs = use_callback(move |ids: std::collections::HashSet<Uuid>| {
        if ids.is_empty() {
            return;
        }
        let mut tabs = open_tabs();
        let count = tabs.iter().filter(|t| ids.contains(&t.id)).count();
        tabs.retain(|t| !ids.contains(&t.id));
        apply_retained_tabs(tabs, &format!("closed {count} tab(s)"));
    });

    let do_duplicate_tab = use_callback(move |target_id: Uuid| {
        let mut tabs = open_tabs();
        if let Some(pos) = tabs.iter().position(|t| t.id == target_id) {
            let mut cloned = tabs[pos].clone();
            cloned.id = Uuid::new_v4();
            cloned.name = format!("{} (Copy)", cloned.name);
            tabs.insert(pos + 1, cloned.clone());
            open_tabs.set(tabs);
            draft.set(cloned.clone());
            active_request_id.set(None);
            response.set(None);
            status_msg.set(format!("duplicated '{}'", cloned.name));
        }
    });

    let do_send = use_callback(move |_| {
        let mut st = st;
        let cur_draft = draft();
        if cur_draft.protocol == RequestProtocol::Sse {
            run_protocol_action(st, "sse_listen".into());
            return;
        }
        if live_actions::is_live(cur_draft.protocol) {
            live_actions::main_action(st, &cur_draft);
            return;
        }
        let cur_id = cur_draft.id;
        if st.is_request_sending(cur_id) {
            st.cancel_request_send(cur_id);
            status_msg.set("cancelled".into());
            let cancel_view = Arc::new(ResponseView {
                status: 0,
                status_text: "CANCELLED".into(),
                headers: vec![],
                body: String::new(),
                elapsed_ms: 0,
                error: Some("cancelled".into()),
                pipeline_log: vec!["cancelled".into()],
                console_messages: vec!["cancelled".into()],
                test_results: vec![],
                resolved_url: String::new(),
                timing: Default::default(),
                visualizer_html: String::new(),
                sent_headers: vec![],
                sent_body: None,
                script_error: None,
            });
            let mut resp_map = responses();
            resp_map.insert(cur_id, cancel_view.clone());
            responses.set(resp_map);
            response.set(Some(cancel_view));
            return;
        }

        let mut req = cur_draft;

        if let Some(col_id) = active_collection_id() {
            if let Some(col) = collections().iter().find(|c| c.id == col_id) {
                let lint_errs = lint_error_count(&lint_collections(std::slice::from_ref(col), &vars()));
                if lint_errs > 0 {
                    status_msg.set(format!(
                        "lint: {lint_errs} error(s) — Tools → Collection lint"
                    ));
                }
            }
        }

        // Snapshot previous response for diffing before sending new one
        let cur_resp = response();
        if let Some(prev) = responses().get(&req.id).cloned().or(cur_resp) {
            if prev.status != 0 {
                let mut prev_map = prev_responses();
                prev_map.insert(req.id, prev);
                prev_responses.set(prev_map);
            }
        }

        let mut override_vars = Vec::new();
        if let Some(col_id) = active_collection_id() {
            if let Some(col) = collections().iter().find(|c| c.id == col_id) {
                if let Some(_env) = find_environment(&environments(), active_env_id()) {
                    if let Some(override_) = col.environment_overrides.requests.get(&req.id) {
                        req = req.apply_env_override(override_);
                        override_vars = override_.variables.clone();
                    }
                    for kv in &col.environment_overrides.variables {
                        if kv.enabled && !kv.key.is_empty() {
                            override_vars.push(kv.clone());
                        }
                    }
                }
            }
        }

        if req.protocol == RequestProtocol::Grpc {
            let grpc_req_id = req.id;
            let cancel_flag = st.start_request_send(grpc_req_id);
            response.set(None);
            let target = match live_actions::grpc_target(st, &req) {
                Ok(t) => t,
                Err(e) => {
                    st.log_error(e.clone());
                    st.notify(e, ToastLevel::Error);
                    st.finish_request_send(grpc_req_id, &cancel_flag);
                    return;
                }
            };
            let body = st.effective_vars_for_request(&req).resolve_string(&req.body);
            let resolved = format!("{}/{}", target.endpoint, target.method);
            let cancel_grpc = cancel_flag.clone();
            let headers_to_send = target.metadata.clone();
            let secrets = secret_values(&st.effective_vars_for_request(&req), &req.auth);
            spawn(async move {
                let mut st = st;
                let body_for_view = body.clone();
                let headers_for_view = headers_to_send.clone();
                let messages = body.clone();
                // Which kind of call it is decides where the answer goes.
                let work = crate::core::live::runtime().spawn(async move {
                    let schema = crate::core::protocols::grpc::schema_of(&target, false).await;
                    let kind = schema.ok().and_then(|s| s.method(&target.method).map(|m| (m.1.client_stream, m.1.server_stream)));
                    match kind {
                        Some((client, server)) if client || server => Err((target, client)),
                        _ => Ok(crate::core::protocols::grpc::unary(&target, &messages).await),
                    }
                });
                let stop = work.abort_handle();
                let watch = cancel_grpc.clone();
                let guard = spawn(async move {
                    // Cancel ends the call itself, not only the waiting.
                    while !watch.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                    }
                    stop.abort();
                });
                let result = match work.await {
                    Ok(Err((target, client))) => {
                        guard.cancel();
                        if !cancel_grpc.load(Ordering::SeqCst) {
                            let messages = if client { crate::core::live::opening(&body_for_view) } else { vec![body_for_view] };
                            crate::core::live::open(grpc_req_id, crate::core::live::LiveTarget::Grpc { target, messages, more: client });
                            st.finish_request_send(grpc_req_id, &cancel_grpc);
                        }
                        return;
                    }
                    Ok(Ok(r)) => Ok(r),
                    Err(e) => Err(e),
                };
                guard.cancel();
                if cancel_grpc.load(Ordering::SeqCst) {
                    return;
                }
                let view = match result {
                    Ok(r) => {
                        let mut log = r.log;
                        if !r.grpc_message.is_empty() {
                            log.push(format!("grpc-message: {}", r.grpc_message));
                        }
                        ResponseView {
                            status: if r.grpc_status == 0 { 200 } else { 0 },
                            status_text: r.status,
                            headers: r.headers.into_iter().chain(r.trailers.into_iter().map(|(k, v)| (format!("{k} (trailer)"), v))).chain([("grpc-status".into(), r.grpc_status.to_string())]).collect(),
                            body: r.body_json,
                            elapsed_ms: r.elapsed_ms,
                            error: r.error,
                            pipeline_log: log.clone(),
                            console_messages: log,
                            test_results: vec![],
                            resolved_url: resolved.clone(),
                            timing: crate::core::TimingBreakdown {
                                total_ms: r.elapsed_ms,
                                ttfb_ms: r.elapsed_ms,
                                ..Default::default()
                            },
                            visualizer_html: String::new(),
                            sent_headers: headers_for_view.clone(),
                            sent_body: if body_for_view.trim().is_empty() {
                                None
                            } else {
                                Some(body_for_view.clone())
                            },
                            script_error: None,
                        }
                    }
                    Err(e) => ResponseView::error(format!("join: {e}"), vec![]),
                };
                if cancel_grpc.load(Ordering::SeqCst) {
                    return;
                }
                let mut lines = console_lines();
                for msg in &view.console_messages {
                    push_console(&mut lines, ConsoleLine::info(msg.clone()));
                }
                let keep = app_settings().ui.console_log_error_payloads;
                let record = Arc::new(NetRecord::new(grpc_req_id, "gRPC", &resolved, &view, keep, secrets));
                let line = match &view.error {
                    Some(e) => ConsoleLine::error(format!("✕ [gRPC] {resolved} failed: {e}")),
                    None => ConsoleLine::network(format!("← [gRPC] {resolved} → {} ({} ms)", view.status_text, view.elapsed_ms)),
                };
                push_console(&mut lines, line.about(record));
                console_lines.set(lines);
                st.set_request_protocol_log(grpc_req_id, view.pipeline_log.clone());
                let shared = Arc::new(view);
                let mut resp_map = responses();
                resp_map.insert(grpc_req_id, shared.clone());
                responses.set(resp_map);
                if draft().id == grpc_req_id {
                    response.set(Some(shared));
                }
                st.finish_request_send(grpc_req_id, &cancel_grpc);
            });
            return;
        }

        let sent_req_id = req.id;
        let cancel_flag = st.start_request_send(sent_req_id);
        let cancel_check = cancel_flag.clone();
        response.set(None);
        status_msg.set(String::new());

        let mut ctx = vars();
        if let Some(col_id) = active_collection_id() {
            if let Some(col) = collections().iter().find(|c| c.id == col_id) {
                ctx.collection = col.variables_map();
                if let Some(_env) = find_environment(&environments(), active_env_id()) {
                    for kv in &col.environment_overrides.variables {
                        if kv.enabled && !kv.key.is_empty() {
                            ctx.collection.insert(kv.key.clone(), kv.value.clone());
                        }
                    }
                }
            }
        } else {
            ctx.collection.clear();
        }
        for kv in override_vars {
            if kv.enabled && !kv.key.is_empty() {
                ctx.collection.insert(kv.key, kv.value);
            }
        }
        if let Some(env) = find_environment(&environments(), active_env_id()) {
            ctx.environment = env.to_map();
            ctx.local.insert("environment".into(), env.name.clone());
        } else {
            ctx.environment.clear();
            ctx.local.remove("environment");
        }

        // `{{$guid}}` and friends change on every read, so a preview would show the wrong value.
        let shown_url = if req.url.contains("{{$") {
            req.url.clone()
        } else {
            ctx.resolve_string(&req.url)
        };
        let mut lines = console_lines();
        push_console(&mut lines, ConsoleLine::network(format!("→ [{}] {}", req.method, shown_url)));
        console_lines.set(lines);

        let cols_snapshot = collections();
        let ancestor_resolved = resolve_ancestor_auth(&cols_snapshot, req.id);
        let col_auth = active_collection_id().and_then(|id| {
            cols_snapshot.iter().find(|c| c.id == id).map(|c| {
                if let Some(_env) = find_environment(&environments(), active_env_id()) {
                    if let Some(override_) = c.environment_overrides.auth.as_ref() {
                        return override_.clone();
                    }
                }
                c.auth.clone()
            })
        });
        let mut jar = cookies();
        let settings = app_settings();

        let had_active_env = active_env_id().is_some();
        let active_col_id = active_collection_id();
        let data_root_clone = data_root();
        let req_method = req.method;
        let req_url = req.url.clone();
        let req_for_logging = req.clone();
        let log_payloads_on_error = settings.ui.console_log_error_payloads;

        spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                let ancestor_ref = ancestor_resolved.as_ref().map(|(auth, origin)| {
                    let label = if origin.is_collection {
                        format!("collection '{}'", origin.name)
                    } else {
                        format!("folder '{}'", origin.name)
                    };
                    (auth, label)
                });
                let ws_path = if !data_root_clone.is_empty() {
                    Some(std::path::Path::new(&data_root_clone))
                } else {
                    None
                };
                let mut sent = SentRequest::default();
                let mut opts = SendOptions {
                    secrets_store: None,
                    collection_auth: col_auth.as_ref(),
                    cookie_jar: Some(&mut jar),
                    app_settings: Some(&settings),
                    cancel: Some(cancel_flag),
                    workspace_root: ws_path,
                    sent: Some(&mut sent),
                    ..Default::default()
                };
                if let Some((auth, ref label)) = ancestor_ref {
                    opts.ancestor_auth = Some((auth, label.as_str()));
                }
                let send = send_request_with_options(&req, &mut ctx, opts);
                (send, jar, ctx, sent)
            })
            .await;

            if cancel_check.load(Ordering::SeqCst) {
                return;
            }

            let (view, new_jar, new_ctx, cancelled) = match result {
                Ok((Ok(view), jar, ctx, _)) => (view, jar, ctx, false),
                Ok((Err(SendError::Cancelled), jar, ctx, _)) => (
                    ResponseView {
                        status: 0,
                        status_text: "CANCELLED".into(),
                        headers: vec![],
                        body: String::new(),
                        elapsed_ms: 0,
                        error: Some("cancelled".into()),
                        pipeline_log: vec!["cancelled".into()],
                        console_messages: vec!["cancelled".into()],
                        test_results: vec![],
                        resolved_url: String::new(),
                        timing: Default::default(),
                        visualizer_html: String::new(),
                        sent_headers: vec![],
                        sent_body: None,
                        script_error: None,
                    },
                    jar,
                    ctx,
                    true,
                ),
                Ok((Err(e), jar, ctx, sent)) => (
                    ResponseView {
                        resolved_url: sent.url,
                        sent_headers: sent.headers,
                        sent_body: sent.body,
                        ..ResponseView::error(e.to_string(), vec!["pipeline failed".into()])
                    },
                    jar,
                    ctx,
                    false,
                ),
                Err(e) => (
                    ResponseView::error(format!("join: {e}"), vec![]),
                    cookies(),
                    vars(),
                    false,
                ),
            };

            if cancel_check.load(Ordering::SeqCst) {
                return;
            }

            cookies.set(new_jar);

            if !cancelled {
                let mut hist = history();
                let hist_url = if view.resolved_url.is_empty() {
                    req_for_logging.url.clone()
                } else {
                    view.resolved_url.clone()
                };
                let keep = app_settings.peek().ui.history_save_responses;
                let captured = if keep && view.error.is_none() && view.status > 0 {
                    Some(SavedExample::from_response("History capture", &view))
                } else {
                    None
                };
                let mut entry = HistoryEntry::from_send(
                    &req_for_logging,
                    &hist_url,
                    if view.error.is_some() {
                        None
                    } else {
                        Some(view.status)
                    },
                    if view.error.is_some() {
                        None
                    } else {
                        Some(view.elapsed_ms)
                    },
                    captured,
                );
                entry.error = view.error.clone();
                push_history(&mut hist, entry, HISTORY_MAX);
                history.set(hist);
                if past_call.peek().is_some_and(|(tab, _)| tab == sent_req_id) {
                    past_call.set(None);
                }
            }

            let mut lines = console_lines();
            let display_url = if view.resolved_url.is_empty() {
                &req_url
            } else {
                &view.resolved_url
            };
            let secrets = secret_values(&new_ctx, &req_for_logging.auth);
            let record = Arc::new(NetRecord::new(sent_req_id, req_method.as_str(), display_url, &view, log_payloads_on_error, secrets));
            if cancelled {
                push_console(
                    &mut lines,
                    ConsoleLine::warn(format!("⚠ [{req_method}] Request cancelled: {req_url}")),
                );
            } else if let Some(err) = &view.error {
                push_console(
                    &mut lines,
                    ConsoleLine::error(format!("✕ [{req_method}] {display_url} failed: {err}")).about(record),
                );
            } else {
                let line_fn = if view.status >= 400 {
                    ConsoleLine::error
                } else {
                    ConsoleLine::network
                };
                push_console(
                    &mut lines,
                    line_fn(format!(
                        "← [{req_method}] {display_url} → {} {} ({} ms, {} B)",
                        view.status,
                        view.status_text,
                        view.elapsed_ms,
                        view.body.len()
                    ))
                    .about(record),
                );
            }
            for msg in &view.console_messages {
                push_console(&mut lines, ConsoleLine::script(msg.clone()));
            }
            for test in &view.test_results {
                if test.passed {
                    push_console(&mut lines, ConsoleLine::script(format!("✓ PASS: {}", test.name)));
                } else {
                    let detail = if test.message.is_empty() {
                        "Assertion failed"
                    } else {
                        test.message.as_str()
                    };
                    push_console(&mut lines, ConsoleLine::error(format!("✗ FAIL: {} — {detail}", test.name)));
                }
            }
            console_lines.set(lines);

            let env_keys = new_ctx.environment.len();
            let mut v = new_ctx;
            if let Ok(store) = JsonStore::open_path(&data_root()) {
                let _ = v.vault.save(store.root());
            }

            if let Some(id) = active_env_id() {
                let mut envs = environments();
                if let Some(env) = envs.iter_mut().find(|e| e.id == id) {
                    apply_environment_map(env, &v.environment);
                }
                environments.set(envs);
            } else if env_keys > 0 {
                let mut lines = console_lines();
                push_console(
                    &mut lines,
                    ConsoleLine::error(
                        "no active environment — pm.environment.set ignored (select Local/Development/Production first)",
                    ),
                );
                console_lines.set(lines);
                status_msg.set("no active environment — pm.environment.set ignored".into());
                v.environment.clear();
            }

            if let Some(col_id) = active_col_id {
                let mut cols = collections();
                if let Some(col) = cols.iter_mut().find(|c| c.id == col_id) {
                    apply_collection_map(col, &v.collection);
                }
                collections.set(cols);
            }

            vars.set(v);

            if cancelled {
                status_msg.set("cancelled".into());
            } else if had_active_env && env_keys > 0 && status_msg().is_empty() {
                status_msg.set(format!("scripts updated {env_keys} env var(s)"));
            }

            let shared = Arc::new(view);
            if draft().id == sent_req_id {
                response.set(Some(shared.clone()));
            }
            let mut download_after = st.download_after;
            if *download_after.peek() == Some(sent_req_id) {
                download_after.set(None);
                if shared.error.is_none() {
                    spawn(crate::ui::response_viewer::save_body_to_file(shared.clone()));
                }
            }
            let mut resp_map = responses();
            let mut prev_map = prev_responses();
            resp_map.insert(sent_req_id, shared);
            state::prune_response_cache(&mut resp_map, &mut prev_map, &open_tabs(), Some(sent_req_id));
            responses.set(resp_map);
            prev_responses.set(prev_map);
            st.finish_request_send(sent_req_id, &cancel_check);
            st.persist();
        });
    });

    let open_history_tab = move |entry: HistoryEntry| items::open_history(st, entry);

    // shortcut: a fresh EventHandler fails Dioxus memo, URL keystrokes rebuild Sidebar and ResponseViewer; pass the collections signal if that PartialEq gets hot
    let on_sidebar = use_callback(move |evt: SidebarEvent| {
        let mut st = st;
        match evt.action {
            SidebarAction::SelectRequest => {
                if let Some(id) = evt.id {
                    let cols_snap = collections();
                    if let Some((col_id, req)) = find_request_across(&cols_snap, id) {
                        apply_collection_env_pin(
                            &cols_snap,
                            Some(col_id),
                            &environments(),
                            &mut active_env_id,
                            &mut vars,
                        );
                        let mut tabs = open_tabs();
                        let cur = draft();
                        let cur_id = cur.id;
                        if let Some(slot) = tabs.iter_mut().find(|t| t.id == cur_id) {
                            *slot = cur;
                        }
                        let mut evicted_tab = false;
                        let target_draft = if let Some(existing) = tabs.iter().find(|t| t.id == req.id) {
                            existing.clone()
                        } else {
                            // One preview tab at a time: a clean one is replaced instead of piling up tabs.
                            let reuse = preview_tab().and_then(|pid| {
                                tabs.iter().position(|t| {
                                    t.id == pid
                                        && !st.is_request_sending(pid)
                                        && !is_draft_dirty(t, &cols_snap)
                                })
                            });
                            preview_tab.set(Some(req.id));
                            if let Some(slot) = reuse {
                                tabs[slot] = req.clone();
                                evicted_tab = true;
                            } else {
                                const MAX_OPEN_TABS: usize = 36;
                                if tabs.len() >= MAX_OPEN_TABS {
                                    if let Some(evict_idx) = tabs.iter().position(|t| {
                                        t.id != cur_id
                                            && t.id != req.id
                                            && !st.is_request_sending(t.id)
                                            && !is_draft_dirty(t, &cols_snap)
                                    }) {
                                        tabs.remove(evict_idx);
                                        evicted_tab = true;
                                    }
                                }
                                tabs.push(req.clone());
                            }
                            req.clone()
                        };
                        open_tabs.set(tabs.clone());
                        draft.set(target_draft);
                        active_request_id.set(Some(id));
                        active_collection_id.set(Some(col_id));
                        editing_collection_id.set(None);
                        st.hide_stage_pages();
                        if let Some(col) = cols_snap.iter().find(|c| c.id == col_id) {
                            let mut v = vars();
                            v.collection = col.variables_map();
                            vars.set(v);
                        }
                        if evicted_tab {
                            st.cleanup_closed_tabs(&tabs, Some(req.id));
                        } else {
                            let mut resp_map = responses();
                            let mut prev_map = prev_responses();
                            state::prune_response_cache(&mut resp_map, &mut prev_map, &tabs, Some(req.id));
                            responses.set(resp_map);
                            prev_responses.set(prev_map);
                        }
                        let resp_map = responses();
                        if let Some(cached) = resp_map.get(&req.id).cloned() {
                            response.set(Some(cached));
                        } else {
                            response.set(None);
                        }
                        st.persist_local();
                    }
                }
            }
            SidebarAction::SelectCollection | SidebarAction::RunCollection => {
                let col_id = evt.collection_id.or(evt.id);
                apply_collection_env_pin(
                    &collections(),
                    col_id,
                    &environments(),
                    &mut active_env_id,
                    &mut vars,
                );
                active_collection_id.set(col_id);
                editing_collection_id.set(col_id);
                active_request_id.set(None);
                st.hide_stage_pages();
                if let Some(id) = col_id {
                    let cols = collections();
                    if let Some(col) = cols.iter().find(|c| c.id == id) {
                        let mut v = vars();
                        v.collection = col.variables_map();
                        vars.set(v);
                    }
                } else {
                    let mut v = vars();
                    v.collection.clear();
                    vars.set(v);
                }
                if evt.action == SidebarAction::RunCollection {
                    if !(st.runner_running)() {
                        st.runner_target.set(col_id.map(|id| crate::core::RunSettings {
                            environment_id: active_env_id(),
                            persist_vars: true,
                            ..crate::core::RunSettings::new(id)
                        }));
                    }
                    st.runner_tab_open.set(true);
                    st.show_runner.set(true);
                }
                st.persist();
            }
            SidebarAction::ToggleExpand => {}
            SidebarAction::NewCollection => {
                let mut cols = collections();
                let name = (1..)
                    .map(|n| if n == 1 { "New Collection".to_string() } else { format!("New Collection {n}") })
                    .find(|n| cols.iter().all(|c| c.name != *n))
                    .unwrap_or_default();
                let col = Collection::new(name);
                let id = col.id;
                st.focus_collection_name.set(Some(id));
                st.page_tabs.write().push((id, false));
                cols.push(col);
                collections.set(cols);
                active_collection_id.set(Some(id));
                editing_collection_id.set(Some(id));
                active_request_id.set(None);
                st.hide_stage_pages();
                st.persist();
            }
            SidebarAction::NewFolder => {
                if let Some(parent_id) = evt.id.or(evt.collection_id) {
                    let mut cols = collections();
                    let n = count_folders_under(&cols, parent_id) + 1;
                    let folder = Folder::new(format!("Folder {n}"));
                    if add_folder_under(&mut cols, parent_id, folder) {
                        collections.set(cols);
                        if let Some(col_id) = evt.collection_id {
                            active_collection_id.set(Some(col_id));
                        }
                        st.persist();
                    }
                }
            }
            SidebarAction::NewRequest => {
                if let Some(parent_id) = evt.id.or(evt.collection_id) {
                    let mut cols = collections();
                    let mut req = RequestDraft::default();
                    let req_id = req.id;
                    let n = count_requests_under(&cols, parent_id) + 1;
                    req.name = format!("Request {n}");
                    if add_request_under(&mut cols, parent_id, req.clone()) {
                        let col_id = evt.collection_id.unwrap_or(parent_id);
                        collections.set(cols);
                        let mut tabs = open_tabs();
                        let cur = draft();
                        if let Some(slot) = tabs.iter_mut().find(|t| t.id == cur.id) {
                            *slot = cur;
                        }
                        tabs.push(req.clone());
                        open_tabs.set(tabs);
                        draft.set(req);
                        active_collection_id.set(Some(col_id));
                        active_request_id.set(Some(req_id));
                        editing_collection_id.set(None);
                        st.hide_stage_pages();
                        response.set(None);
                        st.persist();
                    }
                }
            }
            SidebarAction::Rename => {
                if let (Some(id), Some(raw)) = (evt.id, evt.name.clone()) {
                    let next = sanitize_rename_name(&raw);
                    if !next.is_empty() {
                        let mut cols = collections();
                        if rename_across(&mut cols, id, next.clone()) {
                            if active_request_id() == Some(id) {
                                let mut d = draft();
                                d.name = next.clone();
                                draft.set(d);
                            }
                            let mut tabs = open_tabs();
                            if let Some(t) = tabs.iter_mut().find(|t| t.id == id) {
                                t.name = next.clone();
                            }
                            open_tabs.set(tabs);
                            collections.set(cols);
                            st.after_tree_change();
                            status_msg.set(format!("renamed → {next}"));
                            st.persist();
                        }
                    }
                }
            }
            SidebarAction::Delete => {
                if let Some(id) = evt.id {
                    let cols = collections();
                    if delete_needs_confirmation(&cols, id) {
                        pending_delete.set(Some(PendingDelete::single(
                            id,
                            tree_item_label(&cols, id),
                        )));
                    } else {
                        let undo = TreeUndo::before_delete(&cols, &[id], format!("Deleted “{}”", tree_item_label(&cols, id)));
                        let mut cols = cols;
                        let mut tr = trash();
                        let mut col_id = active_collection_id();
                        let mut req_id = active_request_id();
                        let mut d = draft();
                        let mut tabs = (st.open_tabs)();
                        if let Some(msg) = execute_tree_delete(
                            id,
                            &mut cols,
                            &mut tr,
                            &mut col_id,
                            &mut req_id,
                            &mut d,
                            &mut tabs,
                        ) {
                            status_msg.set(msg);
                        }
                        st.open_tabs.set(tabs);
                        trash.set(tr);
                        collections.set(cols);
                        active_collection_id.set(col_id);
                        active_request_id.set(req_id);
                        draft.set(d);
                        st.after_tree_change();
                        st.offer_tree_undo(undo);
                        st.persist();
                    }
                }
            }
            SidebarAction::BatchDelete => {
                let ids = if !evt.ids.is_empty() {
                    evt.ids
                } else if let Some(id) = evt.id {
                    vec![id]
                } else {
                    Vec::new()
                };
                if ids.len() == 1 {
                    let id = ids[0];
                    let cols = collections();
                    if delete_needs_confirmation(&cols, id) {
                        pending_delete.set(Some(PendingDelete::single(
                            id,
                            tree_item_label(&cols, id),
                        )));
                    } else {
                        let undo = TreeUndo::before_delete(&cols, &[id], format!("Deleted “{}”", tree_item_label(&cols, id)));
                        let mut cols = cols;
                        let mut tr = trash();
                        let mut col_id = active_collection_id();
                        let mut req_id = active_request_id();
                        let mut d = draft();
                        let mut tabs = (st.open_tabs)();
                        if let Some(msg) = execute_tree_delete(
                            id,
                            &mut cols,
                            &mut tr,
                            &mut col_id,
                            &mut req_id,
                            &mut d,
                            &mut tabs,
                        ) {
                            status_msg.set(msg);
                        }
                        st.open_tabs.set(tabs);
                        trash.set(tr);
                        collections.set(cols);
                        active_collection_id.set(col_id);
                        active_request_id.set(req_id);
                        draft.set(d);
                        st.after_tree_change();
                        st.offer_tree_undo(undo);
                        st.persist();
                    }
                } else if ids.len() > 1 {
                    let count = ids.len();
                    pending_delete.set(Some(PendingDelete::batch(
                        ids,
                        format!("{count} items"),
                    )));
                }
            }
            SidebarAction::Copy => {
                if let Some(id) = evt.id {
                    if let Some(item) = snapshot_tree_item(&collections(), id) {
                        tree_clipboard.set(Some(TreeClipboard {
                            item,
                            cut_from: None,
                        }));
                        status_msg.set("copied to collection clipboard".into());
                    } else {
                        status_msg.set("copy: select a folder or request".into());
                    }
                }
            }
            SidebarAction::Cut => {
                if let Some(id) = evt.id {
                    if let Some(item) = snapshot_tree_item(&collections(), id) {
                        tree_clipboard.set(Some(TreeClipboard {
                            item,
                            cut_from: Some(id),
                        }));
                        status_msg.set("cut — paste to move".into());
                    } else {
                        status_msg.set("cut: select a folder or request".into());
                    }
                }
            }
            SidebarAction::Paste => {
                if let Some(parent_id) = evt.id {
                    if let Some(clip) = tree_clipboard() {
                        let mut cols = collections();
                        if let Some(cut_id) = clip.cut_from {
                            remove_across(&mut cols, cut_id);
                            if active_request_id() == Some(cut_id) {
                                active_request_id.set(None);
                                draft.set(RequestDraft::default());
                            }
                        }
                        let mut item = clip.item.clone();
                        remint_pasted_item(&mut item);
                        if insert_item_under(&mut cols, parent_id, item) {
                            collections.set(cols);
                            if clip.cut_from.is_some() {
                                tree_clipboard.set(None);
                            }
                            status_msg.set("pasted".into());
                            st.persist();
                        } else {
                            status_msg.set("paste failed — invalid target".into());
                        }
                    } else {
                        status_msg.set("nothing to paste".into());
                    }
                }
            }
            SidebarAction::Duplicate => {
                if let Some(id) = evt.id {
                    let mut cols = collections();
                    if duplicate_across(&mut cols, id).is_some() {
                        collections.set(cols);
                        st.after_tree_change();
                        status_msg.set("duplicated".into());
                        st.persist();
                    }
                }
            }
            SidebarAction::BatchDuplicate => {
                let mut cols = collections();
                let new_ids = batch_duplicate_across(&mut cols, &evt.ids);
                if !new_ids.is_empty() {
                    collections.set(cols);
                    st.after_tree_change();
                    status_msg.set(format!("duplicated {} item{}", new_ids.len(), if new_ids.len() == 1 { "" } else { "s" }));
                    st.persist();
                }
            }
            SidebarAction::Favorite => {
                if let Some(id) = evt.id {
                    let mut cols = collections();
                    if let Some(col) = cols.iter_mut().find(|c| c.id == id) {
                        col.favorite = !col.favorite;
                    }
                    favorites_first(&mut cols);
                    collections.set(cols);
                    st.persist();
                }
            }
            SidebarAction::Sort => {
                let mode = evt.sort_mode.unwrap_or_default();
                let mut cols = collections();
                if let Some(parent_id) = evt.id {
                    if sort_parent_node_by(&mut cols, parent_id, mode) {
                        status_msg.set(format!("sorted: {}", mode.label()));
                    }
                } else {
                    sort_collections_by(&mut cols, mode);
                    status_msg.set(format!("sorted all collections & children: {}", mode.label()));
                }
                collections.set(cols);
                st.persist();
            }
            SidebarAction::MoveItem => {
                if let (Some(item_id), Some(target_id)) = (evt.id, evt.target_id) {
                    let mut cols = collections();
                    let undo = TreeUndo::before_move(&cols, &[item_id], format!("Moved “{}”", tree_item_label(&cols, item_id)));
                    if move_item_to(&mut cols, item_id, target_id) {
                        if cols == *collections.peek() {
                            return;
                        }
                        collections.set(cols);
                        status_msg.set("moved".into());
                        st.offer_tree_undo(undo);
                        st.persist();
                    } else {
                        status_msg.set("cannot move there".into());
                    }
                }
            }
            SidebarAction::MoveBefore => {
                if let Some(target_id) = evt.target_id {
                    let mut cols = collections();
                    let ids = in_tree_order(&cols, &evt.ids);
                    let label = match ids.as_slice() {
                        [id] => format!("Moved “{}”", tree_item_label(&cols, *id)),
                        _ => format!("Moved {} items", ids.len()),
                    };
                    let undo = TreeUndo::before_move(&cols, &ids, label);
                    let moved = ids.iter().filter(|id| reorder_before(&mut cols, **id, Some(target_id))).count();
                    if moved > 0 {
                        collections.set(cols);
                        status_msg.set("moved".into());
                        st.offer_tree_undo(undo);
                        st.persist();
                    } else {
                        status_msg.set("cannot move there".into());
                    }
                }
            }
            SidebarAction::UndoTree => st.undo_tree(),
            SidebarAction::OpenExample => {
                if let Some(id) = evt.id {
                    let mut st = st;
                    active_collection_id.set(evt.collection_id);
                    st.hide_stage_pages();
                    editing_collection_id.set(Some(id));
                }
            }
            SidebarAction::BatchMove => {
                if let Some(target_id) = evt.target_id {
                    let mut cols = collections();
                    let ids = in_tree_order(&cols, &evt.ids);
                    let undo = TreeUndo::before_move(&cols, &ids, format!("Moved {} items", ids.len()));
                    let count = batch_move_items(&mut cols, &ids, target_id);
                    if count > 0 {
                        collections.set(cols);
                        st.offer_tree_undo(undo);
                        status_msg.set(format!("moved {} item{}", count, if count == 1 { "" } else { "s" }));
                        st.persist();
                    } else {
                        status_msg.set("cannot move there".into());
                    }
                } else if !evt.ids.is_empty() {
                    pending_batch_move.set(Some(evt.ids.clone()));
                }
            }
            SidebarAction::CopyId => {
                if let Some(id) = evt.id {
                    status_msg.set(format!("id: {id}"));
                }
            }
            SidebarAction::OpenHistory => {
                if let Some(id) = evt.id {
                    if let Some(entry) = history().into_iter().find(|h| h.id == id) {
                        open_history_tab(entry);
                        status_msg.set("reopened from history".into());
                    }
                }
            }
            SidebarAction::ReplayHistory => {
                if let Some(id) = evt.id {
                    if let Some(entry) = history().into_iter().find(|h| h.id == id) {
                        open_history_tab(entry);
                        status_msg.set("replaying from history…".into());
                        do_send.call(());
                    }
                }
            }
            SidebarAction::DiffHistory => {
                if let Some(id) = evt.id {
                    match crate::core::previous_call(&history.peek(), id) {
                        Some(before) => st.compare_history.set(Some((before.id, id))),
                        None => status_msg.set("no earlier call to compare with".into()),
                    }
                }
            }
            SidebarAction::CompareHistory => {
                // Newest first in the list; the older one goes on the left.
                let mut pair: Vec<Uuid> = history.peek().iter().map(|h| h.id).filter(|id| evt.ids.contains(id)).collect();
                if let (Some(old), Some(new)) = (pair.pop(), pair.pop()) {
                    st.compare_history.set(Some((old, new)));
                }
            }
            SidebarAction::DeleteHistory => st.delete_history(&evt.ids),
            SidebarAction::ClearHistory => st.confirm_clear_history.set(true),
            SidebarAction::ToggleHistoryResponses => {
                let mut s = app_settings();
                s.ui.history_save_responses = !s.ui.history_save_responses;
                let on = s.ui.history_save_responses;
                app_settings.set(s);
                st.persist_view_now();
                status_msg.set(if on { "responses are saved in History" } else { "new responses are not saved in History" }.into());
            }
            SidebarAction::SaveHistoryAsExample => {
                if let Some(id) = evt.id {
                    if let Some(entry) = history().into_iter().find(|h| h.id == id) {
                        let Some(mut ex) = entry.response_example.clone() else {
                            status_msg.set("no response body in history entry".into());
                            return;
                        };
                        let req_id = entry.draft.id;
                        ex.name = format!("History {}", entry.at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M"));
                        if find_request_across(&collections(), req_id).is_some() {
                            let mut cols = collections();
                            let ex = ex.with_request(&entry.draft).with_readable_body();
                            let ex_id = ex.id;
                            let _ = save_example_to_request(&mut cols, req_id, ex);
                            collections.set(cols);
                            st.after_tree_change();
                            st.hide_stage_pages();
                            editing_collection_id.set(Some(ex_id));
                            st.persist();
                            status_msg.set("saved history response as example".into());
                        } else {
                            status_msg.set("history request not in a collection".into());
                        }
                    }
                }
            }
            SidebarAction::SaveHistoryToCollection => {
                if let Some(id) = evt.id {
                    if let Some(entry) = history().into_iter().find(|h| h.id == id) {
                        let mut cols = collections();
                        let mut d = entry.draft;
                        d.id = Uuid::new_v4();
                        d.name = format!("{} (from history)", d.name);
                        let owner =
                            save_request_to_collections(&mut cols, evt.collection_id, d.clone());
                        collections.set(cols);
                        draft.set(d.clone());
                        active_collection_id.set(Some(owner));
                        active_request_id.set(Some(d.id));
                        st.persist();
                        status_msg.set("saved history item to collection".into());
                    }
                }
            }
            SidebarAction::ImportCollection => {
                impex_modal.set(Some(ImpexModal::Import {
                    text: String::new(),
                }));
            }
            SidebarAction::ExportCollection => {
                let cols = collections();
                let col = evt
                    .collection_id
                    .and_then(|id| cols.iter().find(|c| c.id == id))
                    .or_else(|| cols.first());
                match col {
                    Some(c) => match export_collection_v21(c) {
                        Ok(text) => {
                            impex_modal.set(Some(ImpexModal::Export {
                                name: c.name.clone(),
                                text,
                            }));
                        }
                        Err(e) => status_msg.set(format!("export error: {e}")),
                    },
                    None => status_msg.set("no collection to export".into()),
                }
            }
            SidebarAction::Share => {
                if let Some(id) = evt.collection_id {
                    team_pages::share_collection(st, id);
                }
            }
            SidebarAction::Comment => {
                if let Some(id) = evt.id {
                    comments::show(st, id);
                }
            }
            SidebarAction::PinOverview => {
                if let Some(id) = evt.id {
                    home::toggle_pin(st, id);
                    st.notify("The Overview page changed", ToastLevel::Success);
                }
            }
            SidebarAction::ViewDocs => {
                if let Some(col) = evt.collection_id {
                    docs_page::open(st, col, evt.id);
                }
            }
            SidebarAction::ExportStaticDoc => {
                let cols = collections();
                let col = evt
                    .collection_id
                    .and_then(|id| cols.iter().find(|c| c.id == id))
                    .or_else(|| cols.first());
                if let Some(c) = col {
                    let html = generate_static_doc_html(c);
                    let safe_name: String = c
                        .name
                        .to_lowercase()
                        .chars()
                        .map(|ch| {
                            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                                ch
                            } else {
                                '-'
                            }
                        })
                        .collect();
                    let filename = format!("{safe_name}-docs.html");
                    let script = format!(
                        r#"
                        const blob = new Blob([{}], {{ type: 'text/html' }});
                        const url = URL.createObjectURL(blob);
                        const a = document.createElement('a');
                        a.href = url;
                        a.download = {};
                        document.body.appendChild(a);
                        a.click();
                        document.body.removeChild(a);
                        URL.revokeObjectURL(url);
                        "#,
                        serde_json::to_string(&html).unwrap_or_else(|_| "\"\"".into()),
                        serde_json::to_string(&filename).unwrap_or_else(|_| "\"docs.html\"".into())
                    );
                    spawn(async move {
                        let _ = document::eval(&script).await;
                    });
                    status_msg.set(format!("exported static docs for '{}'", c.name));
                }
            }
            SidebarAction::ExportSwaggerDoc => {
                let cols = collections();
                let col = evt
                    .collection_id
                    .and_then(|id| cols.iter().find(|c| c.id == id))
                    .or_else(|| cols.first());
                if let Some(c) = col {
                    match generate_swagger_ui_html(c) {
                        Ok(html) => {
                            let safe_name: String = c
                                .name
                                .to_lowercase()
                                .chars()
                                .map(|ch| {
                                    if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                                        ch
                                    } else {
                                        '-'
                                    }
                                })
                                .collect();
                            let filename = format!("{safe_name}-swagger.html");
                            let script = format!(
                                r#"
                                const blob = new Blob([{}], {{ type: 'text/html' }});
                                const url = URL.createObjectURL(blob);
                                const a = document.createElement('a');
                                a.href = url;
                                a.download = {};
                                document.body.appendChild(a);
                                a.click();
                                document.body.removeChild(a);
                                URL.revokeObjectURL(url);
                                "#,
                                serde_json::to_string(&html).unwrap_or_else(|_| "\"\"".into()),
                                serde_json::to_string(&filename)
                                    .unwrap_or_else(|_| "\"swagger.html\"".into())
                            );
                            spawn(async move {
                                let _ = document::eval(&script).await;
                            });
                            status_msg.set(format!("exported swagger ui docs for '{}'", c.name));
                        }
                        Err(err) => {
                            status_msg.set(format!("failed to export swagger docs: {}", err));
                        }
                    }
                }
            }
            SidebarAction::PinRequest => {
                st.pin_page(evt.id);
                if evt.id.is_some() && preview_tab() == evt.id {
                    preview_tab.set(None);
                }
            }
            SidebarAction::NewTab => do_new_tab(()),
            SidebarAction::NewEnvironment => {
                let id = var_edit::new_environment(st);
                st.page_tabs.write().push((id, false));
                open_environment(st, id);
            }
            SidebarAction::OpenEnvironment => {
                if let Some(id) = evt.id {
                    open_environment(st, id);
                }
            }
            SidebarAction::OpenGlobals => {
                st.hide_stage_pages();
                st.vars_active_tab.set(1);
                st.vars_tab_open.set(true);
                st.show_vars.set(true);
            }
            SidebarAction::ActivateEnvironment => cloud::switch_to_env(st, evt.id),
            SidebarAction::ToggleSection => {
                if let Some(key) = evt.name {
                    let mut s = app_settings();
                    let hidden = &mut s.ui.hidden_sidebar_sections;
                    if hidden.contains(&key) {
                        hidden.retain(|k| *k != key);
                    } else {
                        hidden.push(key);
                    }
                    app_settings.set(s);
                    st.persist_local();
                }
            }
            SidebarAction::LinkFolder => {
                st.request_workspace_switch(PendingWorkspaceSwitch::LinkFolder);
            }
        }
    });

    use_effect(move || package_page::publish(st));
    browse_page::use_interceptor(st);
    // Pages without this handler at hand leave their request in `st.ask`.
    use_effect(move || {
        let mut ask = st.ask;
        let waiting = ask.read().clone();
        if let Some(evt) = waiting {
            ask.set(None);
            on_sidebar.call(evt);
        }
    });

    let do_nav = use_callback(move |step: isize| {
        let mut nav = st.nav;
        let Some(pos) = nav.peek().peek(step, can_open_page) else {
            return;
        };
        let Some(entry) = nav.write().jump(pos) else {
            return;
        };
        let mut st = st;
        match entry {
            NavEntry::Request(id) => {
                if open_tabs.peek().iter().any(|t| t.id == id) {
                    do_switch_tab(id);
                } else {
                    on_sidebar(SidebarEvent::new(SidebarAction::SelectRequest, Some(id), None));
                }
                return;
            }
            NavEntry::Collection(id) => {
                st.hide_stage_pages();
                editing_collection_id.set(Some(id));
                return;
            }
            _ => {}
        }
        st.hide_stage_pages();
        editing_collection_id.set(None);
        match entry {
            NavEntry::Home => st.show_home.set(true),
            NavEntry::Settings => {
                settings_tab_open.set(true);
                show_settings.set(true);
            }
            NavEntry::Vars => {
                vars_tab_open.set(true);
                show_vars.set(true);
            }
            NavEntry::Runner => {
                st.runner_tab_open.set(true);
                show_runner.set(true);
            }
            NavEntry::Perf => {
                st.perf_tab_open.set(true);
                st.show_perf.set(true);
            }
            NavEntry::Team => {
                st.team_tab_open.set(true);
                st.show_team.set(true);
            }
            NavEntry::Lint => {
                st.lint_tab_open.set(true);
                st.show_lint.set(true);
            }
            NavEntry::WhatsNew => {
                st.whats_new_tab_open.set(true);
                st.show_whats_new.set(true);
            }
            NavEntry::Request(_) | NavEntry::Collection(_) => {}
        }
    });

    use_future(move || async move {
        let mut system_dark = st.system_dark;
        let mut told = document::eval(
            "const m = matchMedia('(prefers-color-scheme: dark)'); dioxus.send(m.matches); m.addEventListener('change', e => dioxus.send(e.matches)); await new Promise(() => {});",
        );
        while let Ok(dark) = told.recv::<bool>().await {
            system_dark.set(dark);
        }
    });
    let ui = (st.theme_preview)().unwrap_or_else(|| app_settings().ui).clamped().for_system((st.system_dark)());
    let live_sidebar_w = if sidebar_drag().is_some() {
        sidebar_w()
    } else {
        ui.sidebar_width_px as f64
    };
    let custom_theme_css = ui.custom_theme_inline_css();
    let method_colors_css = ui.method_colors_inline_css();
    let appearance_css = ui.appearance_inline_css();
    let shell_style = format!(
        "--fs-base: {}px; --fs-body: {}px; --fs-input: {}px; --fs-editor: {}px; --fs-response: {}px; --sidebar-w: {}px; --editor-tab-size: {}; --bar-h: {}px; {custom_theme_css} {appearance_css} {method_colors_css}",
        ui.ui_font_size_px,
        ui.ui_font_size_px,
        ui.input_font_size_px,
        ui.editor_font_size_px,
        ui.response_font_size_px,
        live_sidebar_w,
        ui.tab_size,
        ui.toolbar_height_px
    );
    let live_request_h = pane_h();
    let live_split_pct = split_pct();
    let live_console_h = console_h();
    let request_h_css = if live_request_h > 0.0 {
        format!("{live_request_h}px")
    } else {
        "60%".to_string()
    };
    let workbench_style = format!(
        "--request-h: {request_h_css}; --split-pct: {live_split_pct:.2}%; --console-h: {}px;",
        live_console_h
    );
    let appearance_tokens = ui.shell_class_tokens();
    let has_modal = st.has_active_modal();
    let is_resizing_sidebar = sidebar_drag().is_some();
    let is_resizing_pane_h = matches!(pane_drag(), Some(PaneDrag::RequestSplitX { .. }));
    let is_resizing_pane_v = matches!(
        pane_drag(),
        Some(PaneDrag::Request { .. } | PaneDrag::Console { .. })
    );
    let shell_class = {
        let mut classes = vec!["app-shell", &appearance_tokens];
        if has_modal {
            classes.push("modal-open");
        }
        if is_resizing_sidebar {
            classes.push("sidebar-resizing");
        }
        if is_resizing_pane_h {
            classes.push("pane-resizing-h");
        } else if is_resizing_pane_v {
            classes.push("pane-resizing-v");
        }
        if (st.zen_mode)() {
            classes.push("zen-mode");
        }
        if ui.sidebar_hidden {
            classes.push("sidebar-hidden");
        }
        classes.join(" ")
    };
    let workbench_class = {
        let mut classes = vec!["workbench"];
        if show_settings() {
            classes.push("workbench-settings");
        }
        if is_resizing_pane_h {
            classes.push("pane-resizing-h");
        } else if is_resizing_pane_v {
            classes.push("pane-resizing-v");
        }
        if (st.zen_mode)() {
            classes.push("zen-mode");
        }
        classes.join(" ")
    };
    let top_nav_menus_open =
        (st.workspace_menu_open)();

    // The response pane shows the last response, or an older call picked from its menu. A tab opened
    // from History shows that call until the request is sent again.
    let tab_id = draft().id;
    let past_entry = {
        let list = history.read();
        let picked = past_call().filter(|(tab, _)| *tab == tab_id).map(|(_, id)| id);
        let id = picked.or_else(|| response.read().is_none().then_some(tab_id));
        id.and_then(|id| list.iter().find(|h| h.id == id).cloned())
    };
    let past_calls: Vec<PastCall> = history
        .read()
        .iter()
        .filter(|h| h.draft.id == tab_id || h.id == tab_id)
        .map(|h| PastCall {
            id: h.id,
            when: item_pages::when(h.at),
            address: format!("{} {}", h.method.as_str(), h.url),
            status: h.status,
        })
        .collect();
    let past_note = past_entry.as_ref().map(|h| PastNote {
        id: h.id,
        when: item_pages::when(h.at),
        missing: h.response_view().is_none(),
        status: h.status,
        elapsed_ms: h.elapsed_ms,
        has_current: response.read().is_some(),
    });
    let shown_response = match &past_entry {
        Some(h) => h.response_view().map(Arc::new),
        None => response(),
    };
    let shown_for_example = shown_response.clone();

    let shown_for_share = shown_response.clone();

    let on_save_example = use_callback(move |_| {
        let mut st = st;
        if let Some(view) = shown_for_example.clone() {
            let mut d = draft();
            let taken = d.examples.iter().filter(|e| e.name.starts_with(&d.name)).count();
            let name = if taken == 0 { d.name.clone() } else { format!("{} {}", d.name, taken + 1) };
            let ex = SavedExample::from_response(name, &view).with_request(&d).with_readable_body();
            let (req_id, ex_id) = (d.id, ex.id);
            let mut cols = collections();
            if save_example_to_request(&mut cols, req_id, ex.clone()) {
                collections.set(cols);
                st.after_tree_change();
                st.hide_stage_pages();
                editing_collection_id.set(Some(ex_id));
                st.pin_page(Some(ex_id));
            } else {
                // Not in a collection yet: the example is saved along with the request.
                d.examples.push(ex);
                draft.set(d);
                st.notify("Save the request to a collection to see this example under it.", ToastLevel::Info);
            }
            st.persist();
            status_msg.set("saved response as example".into());
        }
    });
    let on_auto_assert = use_callback(move |_| {
        let Some(view) = response() else { return; };
        if view.error.is_some() || view.status == 0 {
            status_msg.set("auto-assert: no successful response to learn from".into());
            return;
        }
        let mut suggested = crate::core::suggest_from_response(
            view.status,
            &view.headers,
            &view.body,
            view.elapsed_ms,
        );
        if let Some(schema_assertion) = crate::core::suggest_schema_from_body(&view.body) {
            suggested.push(schema_assertion);
        }
        let mut d = draft();
        let added = crate::core::merge_assertions(&mut d.assertions, suggested);
        draft.set(d);
        status_msg.set(if added == 0 {
            "auto-assert: all assertions already present".into()
        } else {
            format!("auto-assert: added {added} assertion(s) — review in Tests tab, ⌘S to save")
        });
    });

    let on_settings_event = move |evt: SettingsEvent| {
        let mut st = st;
        match evt {
            SettingsEvent::OpenServer => st.show_server.clone().set(true),
            SettingsEvent::Close => {
                settings_tab_open.set(false);
                show_settings.set(false);
            }
            SettingsEvent::Save(mut s) => {
                let prev_cloud = app_settings().cloud_sync;
                if crate::core::normalize_remote_for_compare(&prev_cloud.remote_url)
                    != crate::core::normalize_remote_for_compare(&s.cloud_sync.remote_url)
                    && !s.cloud_sync.remote_url.trim().is_empty()
                    && s.cloud_sync.clone_path.trim() == prev_cloud.clone_path.trim()
                    && !s.cloud_sync.clone_path.trim().is_empty()
                {
                    let cp = std::path::Path::new(s.cloud_sync.clone_path.trim());
                    if is_git_repo(cp) {
                        if let Some(existing_origin) = crate::core::read_origin_url(cp) {
                            if crate::core::normalize_remote_for_compare(&existing_origin)
                                != crate::core::normalize_remote_for_compare(&s.cloud_sync.remote_url)
                            {
                                s.cloud_sync.clone_path.clear();
                            }
                        }
                    }
                }
                let repo_switched =
                    !prev_cloud.is_same_repo(&s.cloud_sync.remote_url, &s.cloud_sync.clone_path);
                if repo_switched {
                    s.cloud_sync.last_status.clear();
                    s.cloud_sync.last_branch.clear();
                }
                s.cloud_sync.record_recent_repo();

                let cur_root = data_root();
                let target_root = if s.storage_root.trim().is_empty() {
                    JsonStore::open_default()
                        .map(|store| store.root().display().to_string())
                        .unwrap_or_else(|_| cur_root.clone())
                } else {
                    s.storage_root.trim().to_string()
                };
                s.storage_root = target_root.clone();
                let root_changed =
                    std::path::Path::new(&target_root) != std::path::Path::new(&cur_root);
                if root_changed {
                    st.request_workspace_switch(PendingWorkspaceSwitch::StorageRoot(Box::new(s)));
                } else if repo_switched {
                    // Restore previous settings while confirmation is pending; request_git_switch commits on confirm.
                    let mut restored = s.clone();
                    restored.cloud_sync = prev_cloud;
                    app_settings.set(restored);
                    cloud::request_git_switch(st, s);
                    // Otherwise the confirmation dialog is open and nothing is saved yet.
                    if (st.pending_git_switch)().is_none() {
                        st.notify("Settings saved", ToastLevel::Success);
                    }
                } else {
                    app_settings.set(s);
                    st.persist_now();
                    let status = status_msg();
                    if status.starts_with("save error") {
                        st.notify(status, ToastLevel::Error);
                    } else {
                        status_msg.set("settings saved".into());
                        st.notify("Settings saved", ToastLevel::Success);
                    }
                }
            }
        }
    };

    let on_request_page = matches!(page(), NavEntry::Request(_)) && conflict_state().is_none();

    rsx! {
        div {
            class: "{shell_class}",
            style: "{shell_style}",
            tabindex: "0",
            onmousedown: move |_| {
                let mut st = st;
                st.close_header_menus();
            },
            onmousemove: move |evt| {
                if let Some((start_x, start_w)) = sidebar_drag() {
                    let delta = (evt.client_coordinates().x - start_x).round() as i32;
                    let new_w = UiSettings::clamp_sidebar_width(
                        (start_w as i32 + delta).max(0) as u32,
                    );
                    sidebar_w.set(new_w as f64);
                } else if let Some(drag) = pane_drag() {
                    let y = evt.client_coordinates().y;
                    match drag {
                        PaneDrag::Request { start_y, start_h } => {
                            let delta = (y - start_y).round() as i32;
                            let new_h = UiSettings::clamp_request_pane_height(
                                (start_h as i32 + delta).max(0) as u32,
                            );
                            pane_h.set(new_h as f64);
                        }
                        PaneDrag::RequestSplitX {
                            start_x,
                            start_pct,
                            container_w,
                        } => {
                            let new_pct = compute_split_pct(
                                start_pct,
                                start_x,
                                evt.client_coordinates().x,
                                container_w,
                            );
                            split_pct.set(new_pct as f64);
                        }
                        PaneDrag::Console { start_y, start_h } => {
                            let delta = (start_y - y).round() as i32;
                            let new_h = UiSettings::clamp_console_height(
                                (start_h as i32 + delta).max(0) as u32,
                            );
                            console_h.set(new_h as f64);
                        }
                    }
                }
            },
            onmouseup: {
                let split_drag_pending = split_drag_pending.clone();
                move |_| {
                    split_drag_pending.store(false, std::sync::atomic::Ordering::Relaxed);
                    let mut changed = false;
                    if sidebar_drag().is_some() {
                        sidebar_drag.set(None);
                        changed = true;
                    }
                    if pane_drag().is_some() {
                        pane_drag.set(None);
                        changed = true;
                    }
                    if changed {
                        let mut st = st;
                        let mut s = app_settings();
                        s.ui.sidebar_width_px = sidebar_w() as u32;
                        s.ui.request_pane_height_px = pane_h() as u32;
                        s.ui.request_split_pct =
                            UiSettings::clamp_split_pct(split_pct().round().max(0.0) as u32);
                        s.ui.console_height_px = console_h() as u32;
                        app_settings.set(s);
                        st.persist_view_now();
                    }
                }
            },
            onmouseleave: {
                let split_drag_pending = split_drag_pending.clone();
                move |_| {
                    split_drag_pending.store(false, std::sync::atomic::Ordering::Relaxed);
                    let mut changed = false;
                    if sidebar_drag().is_some() {
                        sidebar_drag.set(None);
                        changed = true;
                    }
                    if pane_drag().is_some() {
                        pane_drag.set(None);
                        changed = true;
                    }
                    if changed {
                        let mut st = st;
                        let mut s = app_settings();
                        s.ui.sidebar_width_px = sidebar_w() as u32;
                        s.ui.request_pane_height_px = pane_h() as u32;
                        s.ui.request_split_pct =
                            UiSettings::clamp_split_pct(split_pct().round().max(0.0) as u32);
                        s.ui.console_height_px = console_h() as u32;
                        app_settings.set(s);
                        st.persist_view_now();
                    }
                }
            },
            onkeydown: move |evt| {
                let mut st = st;
                let combo = settings_panes::combo_of(&evt).unwrap_or_default();
                let action = crate::core::shortcuts::find(&app_settings.peek().shortcuts, &combo);

                // When any modal is open, modals own priority #1: block all background shortcuts.
                if st.has_active_modal() {
                    if evt.key() == Key::Escape {
                        if st.dismiss_topmost_modal() {
                            evt.prevent_default();
                            evt.stop_propagation();
                        }
                    } else if action == Some(Action::Search) && (st.show_palette)() && !st.has_blocking_confirm_modal() {
                        evt.prevent_default();
                        show_palette.set(false);
                    }
                    return;
                }
                if let Some(n) = combo.strip_prefix("mod+").and_then(|k| k.parse::<usize>().ok()).filter(|n| (1..=9).contains(n)) {
                    evt.prevent_default();
                    do_switch_tab_num(n);
                    return;
                }
                if action.is_some() {
                    evt.prevent_default();
                }

                match action {
                    Some(Action::Send) => do_send(()),
                    Some(Action::Save) => do_save(()),
                    Some(Action::NewTab) => do_new_tab(()),
                    Some(Action::CloseTab) => do_close_active_tab(()),
                    Some(Action::Settings) => {
                        if show_settings() {
                            show_settings.set(false);
                        } else {
                            st.hide_stage_pages();
                            settings_tab_open.set(true);
                            show_settings.set(true);
                        }
                    }
                    Some(Action::Environment) => {
                        if show_vars() {
                            show_vars.set(false);
                            st.persist();
                        } else {
                            st.hide_stage_pages();
                            st.vars_active_tab.set(0);
                            vars_tab_open.set(true);
                            show_vars.set(true);
                        }
                    }
                    Some(Action::Import) => impex_modal.set(Some(crate::ui::workbench::state::ImpexModal::Import { text: String::new() })),
                    Some(Action::Search) => show_palette.set(!show_palette()),
                    Some(Action::Console) => st.toggle_console(),
                    Some(Action::Focus) => st.zen_mode.set(!(st.zen_mode)()),
                    Some(Action::Layout) => {
                        let mut s = app_settings();
                        s.ui.layout = s.ui.layout.toggle();
                        let msg = match s.ui.layout {
                            crate::core::WorkbenchLayout::Row => "Layout: Side-by-Side",
                            crate::core::WorkbenchLayout::Column => "Layout: Top / Bottom",
                        };
                        app_settings.set(s);
                        st.persist_local();
                        status_msg.set(msg.into());
                    }
                    Some(Action::ZoomIn) => do_zoom_in(()),
                    Some(Action::ZoomOut) => do_zoom_out(()),
                    Some(Action::ZoomReset) => do_zoom_reset(()),
                    Some(Action::PasteCurl) => {
                        let parent = active_collection_id();
                        spawn(async move {
                            let script = r#"
                                (async () => {
                                    try {
                                        return await navigator.clipboard.readText();
                                    } catch (e) {
                                        return "";
                                    }
                                })()
                            "#;
                            let trimmed = document::eval(script)
                                .await
                                .ok()
                                .and_then(|v| v.as_str().map(|s| s.trim().to_string()))
                                .unwrap_or_default();
                            if trimmed.is_empty() {
                                return;
                            }
                            if let Ok(mut imported) = import_curl(&trimmed) {
                                imported.name = if imported.name.is_empty() {
                                    "Imported cURL".into()
                                } else {
                                    imported.name
                                };
                                let mut cols = collections();
                                let owner = parent
                                    .or_else(|| cols.first().map(|c| c.id))
                                    .unwrap_or(Uuid::nil());
                                if add_request_under(&mut cols, owner, imported.clone()) {
                                    collections.set(cols.clone());
                                    open_tabs.with_mut(|tabs| {
                                        if !tabs.iter().any(|t| t.id == imported.id) {
                                            tabs.push(imported.clone());
                                        }
                                    });
                                    draft.set(imported.clone());
                                    active_collection_id.set(Some(owner));
                                    active_request_id.set(Some(imported.id));
                                    let mut st = st;
                                    st.persist();
                                    status_msg.set("pasted cURL into collection".into());
                                }
                            } else {
                                status_msg.set("clipboard is not valid cURL".into());
                            }
                        });
                    }
                    None if evt.key() == Key::Escape => {
                        let mut closed = true;
                        if (st.pending_workspace_switch)().is_some() {
                            let mut sig = st.pending_workspace_switch;
                            sig.set(None);
                        } else if (st.pending_delete)().is_some() {
                            let mut sig = st.pending_delete;
                            sig.set(None);
                        } else if (st.pending_close_tab)().is_some() {
                            let mut sig = st.pending_close_tab;
                            sig.set(None);
                        } else if (st.pending_batch_move)().is_some() {
                            let mut sig = st.pending_batch_move;
                            sig.set(None);
                        } else if tab_ctx_menu().is_some() {
                            tab_ctx_menu.set(None);
                        } else if (st.show_tab_menu)() {
                            let mut sig = st.show_tab_menu;
                            sig.set(false);
                        } else if (st.workspace_menu_open)() {
                            let mut st = st;
                            st.close_header_menus();
                        } else if (st.save_dialog)().is_some() {
                            let mut sig = st.save_dialog;
                            sig.set(None);
                        } else if (st.share)().is_some() {
                            let mut sig = st.share;
                            sig.set(None);
                        } else if (st.show_server)() {
                            let mut sig = st.show_server;
                            sig.set(false);
                        } else if (st.show_palette)() {
                            let mut sig = st.show_palette;
                            sig.set(false);
                        } else if (st.impex_modal)().is_some() {
                            let mut sig = st.impex_modal;
                            sig.set(None);
                        } else if show_col_vars() {
                            let mut st = st;
                            show_col_vars.set(false);
                            st.persist();
                        } else if (st.show_cookies)() {
                            let mut sig = st.show_cookies;
                            sig.set(false);
                        } else if (st.show_team)() {
                            let mut sig = st.show_team;
                            sig.set(false);
                        } else if (st.show_runner)() {
                            let mut sig = st.show_runner;
                            sig.set(false);
                        } else if (st.show_perf)() {
                            let mut sig = st.show_perf;
                            sig.set(false);
                        } else if (st.show_lint)() {
                            let mut sig = st.show_lint;
                            sig.set(false);
                        } else if (st.show_whats_new)() {
                            let mut sig = st.show_whats_new;
                            sig.set(false);
                        } else if (st.compare_history)().is_some() {
                            let mut sig = st.compare_history;
                            sig.set(None);
                        } else if (st.confirm_clear_history)() {
                            let mut sig = st.confirm_clear_history;
                            sig.set(false);
                        } else if (st.show_trash)() {
                            let mut sig = st.show_trash;
                            sig.set(false);
                        } else if (st.show_vars)() {
                            let mut st = st;
                            let mut sig = st.show_vars;
                            sig.set(false);
                            st.persist();
                        } else if show_settings() {
                            show_settings.set(false);
                        } else if editing_collection_id().is_some() {
                            editing_collection_id.set(None);
                        } else if (st.zen_mode)() {
                            st.zen_mode.set(false);
                        } else {
                            closed = false;
                        }
                        if closed {
                            evt.prevent_default();
                        }
                    }
                    _ => {}
                }
            },

            TopBar {
                st,
                can_back: (st.nav)().peek(-1, can_open_page).is_some(),
                can_forward: (st.nav)().peek(1, can_open_page).is_some(),
                on_nav: do_nav,
                on_home: move |_| {
                    let mut st = st;
                    st.hide_stage_pages();
                    editing_collection_id.set(None);
                    st.show_home.set(true);
                },
            }

            div {
                class: "sidebar-slot",
                if !ui.sidebar_hidden {
                Sidebar {
                    key: "{fold_epoch()}",
                    collections: collections,
                    active_collection_id: active_collection_id(),
                    active_request_id: if on_request_page { active_request_id() } else { None },
                    open_page: match page() {
                        NavEntry::Collection(id) => Some(id),
                        _ => None,
                    },
                    history_responses: ui.history_save_responses,
                    history: history,
                    environments,
                    active_env_id: active_env_id(),
                    tab: st.sidebar_tab,
                    hidden_sections: ui.hidden_sidebar_sections.clone(),
                    local_root: {
                        let cs = &app_settings.read().cloud_sync;
                        let linked = cs.enabled
                            && (!cs.remote_url.trim().is_empty() || !cs.clone_path.trim().is_empty());
                        linked.then(|| cs.resolved_clone_path(std::path::Path::new(&*data_root.read())))
                    },
                    on_event: on_sidebar,
                }
                }
                div {
                    class: if sidebar_drag().is_some() {
                        "sidebar-resize active"
                    } else {
                        "sidebar-resize"
                    },
                    title: "Drag to resize sidebar",
                    onmousedown: move |evt| {
                        evt.prevent_default();
                        evt.stop_propagation();
                        sidebar_drag.set(Some((
                            evt.client_coordinates().x,
                            sidebar_w(),
                        )));
                    },
                }
            }

            main {
                class: "{workbench_class}",
                style: "{workbench_style}",
                div { class: "tab-strip",
                    div { class: "tab-strip-scrollable",
                        {
                            let cols_snap = collections();
                            let custom_snap = custom_tab_groups();
                            let tabs_snap = open_tabs();
                            let grouped_mode = tab_groups_enabled();
                            let display_groups = if grouped_mode {
                                group_tabs_for_strip(&tabs_snap, &cols_snap, &custom_snap)
                            } else {
                                vec![(
                                    String::new(),
                                    String::new(),
                                    tabs_snap.into_iter().enumerate().collect(),
                                )]
                            };
                            let collapsed_snap = collapsed_tab_groups();
                            let cur_draft_id = draft().id;
                            

                            rsx! {
                                for (gkey, glabel, gtabs) in display_groups {
                                    {
                                        let is_group = grouped_mode && !gkey.is_empty();
                                        let is_collapsed = is_group && collapsed_snap.contains(&gkey);
                                        let col_match = gkey
                                            .strip_prefix("col:")
                                            .and_then(|cid| Uuid::parse_str(cid).ok())
                                            .and_then(|cid| cols_snap.iter().find(|c| c.id == cid));
                                        let col_icon = col_match.and_then(|c| c.icon.clone());
                                        let gcolor = col_match
                                            .and_then(|c| c.color.clone())
                                            .unwrap_or_else(|| tab_group_accent_color(&gkey).to_string());
                                        let gcount = gtabs.len();
                                        let group_has_active = on_request_page && gtabs.iter().any(|(_, t)| t.id == cur_draft_id);
                                        let gkey_toggle = gkey.clone();
                                        let gkey_close = gkey.clone();
                                        let cluster_cls = if is_group {
                                            format!(
                                                "tab-group-cluster {}{}",
                                                if is_collapsed { "collapsed" } else { "expanded" },
                                                if group_has_active { " has-active" } else { "" }
                                            )
                                        } else {
                                            "tab-flat-cluster".to_string()
                                        };
                                        let cluster_style = if is_group {
                                            format!("--tab-group-color: {gcolor};")
                                        } else {
                                            String::new()
                                        };
                                        let pill_title = if is_collapsed {
                                            format!("Expand '{glabel}' ({gcount} open)")
                                        } else {
                                            format!("Collapse '{glabel}' ({gcount} open)")
                                        };
                                        let chev_name = if is_collapsed { "chevron-right" } else { "chevron-down" };
                                        let is_col_group = col_match.is_some();
                                        let gcolor_opt = Some(gcolor.clone());
                                        rsx! {
                                            div {
                                                key: "cluster-{gkey}",
                                                class: "{cluster_cls}",
                                                style: "{cluster_style}",
                                                if is_group {
                                                    div {
                                                        key: "grp-{gkey}",
                                                        class: if group_has_active { "tab-group-pill has-active" } else { "tab-group-pill" },
                                                        title: "{pill_title}",
                                                        onclick: move |_| {
                                                            let mut set = collapsed_tab_groups();
                                                            if set.contains(&gkey_toggle) {
                                                                set.remove(&gkey_toggle);
                                                            } else {
                                                                set.insert(gkey_toggle.clone());
                                                            }
                                                            collapsed_tab_groups.set(set);
                                                        },
                                                        if is_col_group {
                                                            crate::ui::icons::CollectionIcon {
                                                                icon: col_icon,
                                                                color: gcolor_opt,
                                                                size: 15,
                                                            }
                                                        } else {
                                                            crate::ui::icons::ActionIcon { name: "folder", size: 15 }
                                                        }
                                                        span { class: "tab-group-name", "{glabel}" }
                                                        span { class: "tab-group-count", "{gcount} open" }
                                                        span { class: "tab-group-chevron",
                                                            crate::ui::icons::ActionIcon {
                                                                name: chev_name,
                                                                size: 16,
                                                            }
                                                        }
                                                        button {
                                                            class: "tab-group-close",
                                                            r#type: "button",
                                                            title: "Close all tabs in group '{glabel}'",
                                                            onclick: move |evt: MouseEvent| {
                                                                evt.stop_propagation();
                                                                do_close_group_tabs(gkey_close.clone());
                                                            },
                                                            crate::ui::icons::ActionIcon { name: "close", size: 14 }
                                                        }
                                                    }
                                                }
                                                if !is_collapsed {
                                                    for (idx, t) in gtabs {
                                                        {
                                                            let tid = t.id;
                                                            let tname = request_tab_display_name(&cols_snap, tid);
                                                            let active = on_request_page && cur_draft_id == tid;
                                                            let is_preview = preview_tab() == Some(tid);
                                                            let is_tab_renaming = renaming_tab_id() == Some(tid);
                                                            let tab_draft = if cur_draft_id == tid { draft() } else { t.clone() };
                                                            let is_dirty = is_draft_dirty(&tab_draft, &cols_snap);
                                                            let tab_style = String::new();
                                                            rsx! {
                                                            div {
                                                                key: "{tid}-{idx}",
                                                                class: if active { "tab active" } else { "tab" },
                                                                class: if is_preview { "tab-preview" },
                                                                style: "{tab_style}",
                                                                title: "{tname}",
                                                                ondoubleclick: move |_| {
                                                                    if preview_tab() == Some(tid) {
                                                                        preview_tab.set(None);
                                                                    }
                                                                },
                                                                role: "button",
                                                                tabindex: "0",
                                                                draggable: !is_tab_renaming,
                                                                ondragstart: move |_| {
                                                                    drag_tab_idx.set(Some(idx));
                                                                },
                                                                ondragover: move |evt| {
                                                                    evt.prevent_default();
                                                                },
                                                                ondrop: move |evt| {
                                                                    evt.prevent_default();
                                                                    if let Some(from) = drag_tab_idx() {
                                                                        do_reorder_tab((from, idx));
                                                                        drag_tab_idx.set(None);
                                                                    }
                                                                },
                                                                oncontextmenu: move |evt: MouseEvent| {
                                                                    evt.prevent_default();
                                                                    evt.stop_propagation();
                                                                    let coords = evt.client_coordinates();
                                                                    tab_ctx_menu.set(Some((tid, coords.x, coords.y)));
                                                                },
                                                                onmouseup: move |evt: MouseEvent| {
                                                                    if evt.trigger_button() == Some(dioxus::html::input_data::MouseButton::Auxiliary) {
                                                                        evt.prevent_default();
                                                                        evt.stop_propagation();
                                                                        do_close_tab(tid);
                                                                    }
                                                                },
                                                                onclick: move |_| {
                                                                    if is_tab_renaming {
                                                                        return;
                                                                    }
                                                                    tab_ctx_menu.set(None);
                                                                    do_switch_tab(tid);
                                                                },
                                                                if t.protocol != RequestProtocol::Http {
                                                                    span {
                                                                        class: "tab-method method-{t.protocol.badge_class()}",
                                                                        "{t.protocol.badge_label()}"
                                                                    }
                                                                } else {
                                                                    span {
                                                                        class: "tab-method method-{method_class(t.method)}",
                                                                        "{t.method.as_str()}"
                                                                    }
                                                                }
                                                                if is_tab_renaming {
                                                                    input {
                                                                        class: "tab-rename-input",
                                                                        value: "{rename_tab_draft()}",
                                                                        autofocus: true,
                                                                        onclick: move |evt| evt.stop_propagation(),
                                                                        onmousedown: move |evt| evt.stop_propagation(),
                                                                        oninput: move |evt| {
                                                                            rename_tab_draft.set(evt.value());
                                                                        },
                                                                        onblur: move |_| {
                                                                            let raw = rename_tab_draft();
                                                                            let next = sanitize_rename_name(&raw);
                                                                            renaming_tab_id.set(None);
                                                                            rename_tab_draft.set(String::new());
                                                                            if !next.is_empty() {
                                                                                let mut cols = collections();
                                                                                if rename_across(&mut cols, tid, next.clone()) {
                                                                                    collections.set(cols);
                                                                                    st.persist();
                                                                                }
                                                                                if draft().id == tid {
                                                                                    let mut d = draft();
                                                                                    d.name = next.clone();
                                                                                    draft.set(d);
                                                                                }
                                                                                let mut tabs = open_tabs();
                                                                                if let Some(tab_slot) = tabs.iter_mut().find(|x| x.id == tid) {
                                                                                    tab_slot.name = next.clone();
                                                                                }
                                                                                open_tabs.set(tabs);
                                                                            }
                                                                        },
                                                                        onkeydown: move |evt| {
                                                                            evt.stop_propagation();
                                                                            match evt.key() {
                                                                                Key::Enter => {
                                                                                    let raw = rename_tab_draft();
                                                                                    let next = sanitize_rename_name(&raw);
                                                                                    renaming_tab_id.set(None);
                                                                                    rename_tab_draft.set(String::new());
                                                                                    if !next.is_empty() {
                                                                                        let mut cols = collections();
                                                                                        if rename_across(&mut cols, tid, next.clone()) {
                                                                                            collections.set(cols);
                                                                                            st.persist();
                                                                                        }
                                                                                        if draft().id == tid {
                                                                                            let mut d = draft();
                                                                                            d.name = next.clone();
                                                                                            draft.set(d);
                                                                                        }
                                                                                        let mut tabs = open_tabs();
                                                                                        if let Some(tab_slot) = tabs.iter_mut().find(|x| x.id == tid) {
                                                                                            tab_slot.name = next.clone();
                                                                                        }
                                                                                        open_tabs.set(tabs);
                                                                                    }
                                                                                }
                                                                                Key::Escape => {
                                                                                    renaming_tab_id.set(None);
                                                                                    rename_tab_draft.set(String::new());
                                                                                }
                                                                                _ if evt.key() == Key::Escape => {
                        let mut closed = true;
                        if (st.pending_workspace_switch)().is_some() {
                            let mut sig = st.pending_workspace_switch;
                            sig.set(None);
                        } else if (st.pending_delete)().is_some() {
                            let mut sig = st.pending_delete;
                            sig.set(None);
                        } else if (st.pending_close_tab)().is_some() {
                            let mut sig = st.pending_close_tab;
                            sig.set(None);
                        } else if (st.pending_batch_move)().is_some() {
                            let mut sig = st.pending_batch_move;
                            sig.set(None);
                        } else if tab_ctx_menu().is_some() {
                            tab_ctx_menu.set(None);
                        } else if (st.show_tab_menu)() {
                            let mut sig = st.show_tab_menu;
                            sig.set(false);
                        } else if (st.workspace_menu_open)() {
                            let mut st = st;
                            st.close_header_menus();
                        } else if (st.save_dialog)().is_some() {
                            let mut sig = st.save_dialog;
                            sig.set(None);
                        } else if (st.share)().is_some() {
                            let mut sig = st.share;
                            sig.set(None);
                        } else if (st.show_server)() {
                            let mut sig = st.show_server;
                            sig.set(false);
                        } else if (st.show_palette)() {
                            let mut sig = st.show_palette;
                            sig.set(false);
                        } else if (st.impex_modal)().is_some() {
                            let mut sig = st.impex_modal;
                            sig.set(None);
                        } else if show_col_vars() {
                            let mut st = st;
                            show_col_vars.set(false);
                            st.persist();
                        } else if (st.show_cookies)() {
                            let mut sig = st.show_cookies;
                            sig.set(false);
                        } else if (st.show_team)() {
                            let mut sig = st.show_team;
                            sig.set(false);
                        } else if (st.show_runner)() {
                            let mut sig = st.show_runner;
                            sig.set(false);
                        } else if (st.show_perf)() {
                            let mut sig = st.show_perf;
                            sig.set(false);
                        } else if (st.show_lint)() {
                            let mut sig = st.show_lint;
                            sig.set(false);
                        } else if (st.show_whats_new)() {
                            let mut sig = st.show_whats_new;
                            sig.set(false);
                        } else if (st.compare_history)().is_some() {
                            let mut sig = st.compare_history;
                            sig.set(None);
                        } else if (st.confirm_clear_history)() {
                            let mut sig = st.confirm_clear_history;
                            sig.set(false);
                        } else if (st.show_trash)() {
                            let mut sig = st.show_trash;
                            sig.set(false);
                        } else if (st.show_vars)() {
                            let mut st = st;
                            let mut sig = st.show_vars;
                            sig.set(false);
                            st.persist();
                        } else if show_settings() {
                            show_settings.set(false);
                        } else if editing_collection_id().is_some() {
                            editing_collection_id.set(None);
                        } else if (st.zen_mode)() {
                            st.zen_mode.set(false);
                        } else {
                            closed = false;
                        }
                        if closed {
                            evt.prevent_default();
                        }
                    }
                    _ => {}
                                                                            }
                                                                        },
                                                                    }
                                                                } else {
                                                                    span { class: "tab-label", "{t.name}" }
                                                                }
                                                                if is_dirty {
                                                                    span {
                                                                        class: "tab-dirty-dot",
                                                                        title: "Unsaved changes",
                                                                        "•"
                                                                    }
                                                                }
                                                                button {
                                                                    class: "tab-close",
                                                                    r#type: "button",
                                                                    title: "Close tab",
                                                                    onclick: move |evt| {
                                                                        evt.stop_propagation();
                                                                        do_close_tab(tid);
                                                                    },
                                                                    crate::ui::icons::ActionIcon { name: "close", size: 13 }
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
                            PageTabs { st }
                            if vars_tab_open() {
                                div {
                                    class: if show_vars() && !show_settings() { "tab active tab-settings" } else { "tab tab-settings" },
                                    role: "button",
                                    tabindex: "0",
                                    title: "Environments",
                                    onclick: move |_| {
                                        let mut st = st;
                                        st.hide_stage_pages();
                                        show_vars.set(true);
                                    },
                                    onmouseup: move |evt: MouseEvent| {
                                        if evt.trigger_button() == Some(dioxus::html::input_data::MouseButton::Auxiliary) {
                                            evt.prevent_default();
                                            evt.stop_propagation();
                                            let mut st = st;
                                            vars_tab_open.set(false);
                                            show_vars.set(false);
                                            st.persist();
                                        }
                                    },
                                    span {
                                        class: "tab-method method-settings",
                                        "{{ }}"
                                    }
                                    span { class: "tab-label", "Environments" }
                                    button {
                                        class: "tab-close",
                                        r#type: "button",
                                        title: "Close tab",
                                        onclick: move |evt: MouseEvent| {
                                            evt.stop_propagation();
                                            let mut st = st;
                                            vars_tab_open.set(false);
                                            show_vars.set(false);
                                            st.persist();
                                        },
                                        crate::ui::icons::ActionIcon { name: "close", size: 13 }
                                    }
                                }
                            }
                            if (st.runner_tab_open)() {
                                div {
                                    class: if show_runner() { "tab active tab-settings" } else { "tab tab-settings" },
                                    role: "button",
                                    tabindex: "0",
                                    title: "Collection Runner",
                                    onclick: move |_| {
                                        let mut st = st;
                                        st.hide_stage_pages();
                                        show_runner.set(true);
                                    },
                                    onmouseup: move |evt: MouseEvent| {
                                        if evt.trigger_button() == Some(dioxus::html::input_data::MouseButton::Auxiliary) {
                                            evt.prevent_default();
                                            evt.stop_propagation();
                                            let mut st = st;
                                            st.runner_tab_open.set(false);
                                            show_runner.set(false);
                                        }
                                    },
                                    span { class: "tab-method method-settings",
                                        crate::ui::icons::ActionIcon { name: "play", size: 12 }
                                    }
                                    span { class: "tab-label", "Runner" }
                                    button {
                                        class: "tab-close",
                                        r#type: "button",
                                        title: "Close tab",
                                        onclick: move |evt: MouseEvent| {
                                            evt.stop_propagation();
                                            let mut st = st;
                                            st.runner_tab_open.set(false);
                                            show_runner.set(false);
                                        },
                                        crate::ui::icons::ActionIcon { name: "close", size: 13 }
                                    }
                                }
                            }
                            if (st.perf_tab_open)() {
                                div {
                                    class: if (st.show_perf)() { "tab active tab-settings" } else { "tab tab-settings" },
                                    role: "button",
                                    tabindex: "0",
                                    title: "Performance Benchmark & Load Tester",
                                    onclick: move |_| {
                                        let mut st = st;
                                        st.hide_stage_pages();
                                        st.show_perf.set(true);
                                    },
                                    onmouseup: move |evt: MouseEvent| {
                                        if evt.trigger_button() == Some(dioxus::html::input_data::MouseButton::Auxiliary) {
                                            evt.prevent_default();
                                            evt.stop_propagation();
                                            let mut st = st;
                                            st.perf_tab_open.set(false);
                                            st.show_perf.set(false);
                                        }
                                    },
                                    span { class: "tab-method method-settings", "⚡" }
                                    span { class: "tab-label", "Performance" }
                                    button {
                                        class: "tab-close",
                                        r#type: "button",
                                        title: "Close tab",
                                        onclick: move |evt: MouseEvent| {
                                            evt.stop_propagation();
                                            let mut st = st;
                                            st.perf_tab_open.set(false);
                                            st.show_perf.set(false);
                                        },
                                        crate::ui::icons::ActionIcon { name: "close", size: 13 }
                                    }
                                }
                            }
                            if (st.team_tab_open)() {
                                div {
                                    class: if (st.show_team)() { "tab active tab-settings" } else { "tab tab-settings" },
                                    role: "button",
                                    tabindex: "0",
                                    title: "Team Collaboration & Git Activity",
                                    onclick: move |_| {
                                        let mut st = st;
                                        st.hide_stage_pages();
                                        st.show_team.set(true);
                                    },
                                    onmouseup: move |evt: MouseEvent| {
                                        if evt.trigger_button() == Some(dioxus::html::input_data::MouseButton::Auxiliary) {
                                            evt.prevent_default();
                                            evt.stop_propagation();
                                            let mut st = st;
                                            st.team_tab_open.set(false);
                                            st.show_team.set(false);
                                        }
                                    },
                                    span { class: "tab-method method-settings", "☁" }
                                    span { class: "tab-label", "Team" }
                                    button {
                                        class: "tab-close",
                                        r#type: "button",
                                        title: "Close tab",
                                        onclick: move |evt: MouseEvent| {
                                            evt.stop_propagation();
                                            let mut st = st;
                                            st.team_tab_open.set(false);
                                            st.show_team.set(false);
                                        },
                                        crate::ui::icons::ActionIcon { name: "close", size: 13 }
                                    }
                                }
                            }
                            if (st.lint_tab_open)() {
                                div {
                                    class: if (st.show_lint)() { "tab active tab-settings" } else { "tab tab-settings" },
                                    role: "button",
                                    tabindex: "0",
                                    title: "Collection Lint & API Audit",
                                    onclick: move |_| {
                                        let mut st = st;
                                        st.hide_stage_pages();
                                        st.show_lint.set(true);
                                    },
                                    onmouseup: move |evt: MouseEvent| {
                                        if evt.trigger_button() == Some(dioxus::html::input_data::MouseButton::Auxiliary) {
                                            evt.prevent_default();
                                            evt.stop_propagation();
                                            let mut st = st;
                                            st.lint_tab_open.set(false);
                                            st.show_lint.set(false);
                                        }
                                    },
                                    span { class: "tab-method method-settings", "✓" }
                                    span { class: "tab-label", "Lint" }
                                    button {
                                        class: "tab-close",
                                        r#type: "button",
                                        title: "Close tab",
                                        onclick: move |evt: MouseEvent| {
                                            evt.stop_propagation();
                                            let mut st = st;
                                            st.lint_tab_open.set(false);
                                            st.show_lint.set(false);
                                        },
                                        crate::ui::icons::ActionIcon { name: "close", size: 13 }
                                    }
                                }
                            }
                            if (st.whats_new_tab_open)() {
                                div {
                                    class: if (st.show_whats_new)() { "tab active tab-settings" } else { "tab tab-settings" },
                                    role: "button",
                                    tabindex: "0",
                                    title: "What's New in PutMan",
                                    onclick: move |_| {
                                        let mut st = st;
                                        st.hide_stage_pages();
                                        st.show_whats_new.set(true);
                                    },
                                    onmouseup: move |evt: MouseEvent| {
                                        if evt.trigger_button() == Some(dioxus::html::input_data::MouseButton::Auxiliary) {
                                            evt.prevent_default();
                                            evt.stop_propagation();
                                            let mut st = st;
                                            st.whats_new_tab_open.set(false);
                                            st.show_whats_new.set(false);
                                        }
                                    },
                                    span { class: "tab-method method-settings", "★" }
                                    span { class: "tab-label", "What's New" }
                                    button {
                                        class: "tab-close",
                                        r#type: "button",
                                        title: "Close tab",
                                        onclick: move |evt: MouseEvent| {
                                            evt.stop_propagation();
                                            let mut st = st;
                                            st.whats_new_tab_open.set(false);
                                            st.show_whats_new.set(false);
                                        },
                                        crate::ui::icons::ActionIcon { name: "close", size: 13 }
                                    }
                                }
                            }
                            if settings_tab_open() {
                                div {
                                    class: if show_settings() { "tab active tab-settings" } else { "tab tab-settings" },
                                    role: "button",
                                    tabindex: "0",
                                    title: "Settings & Preferences",
                                    onclick: move |_| {
                                        let mut st = st;
                                        st.hide_stage_pages();
                                        show_settings.set(true);
                                    },
                                    onmouseup: move |evt: MouseEvent| {
                                        if evt.trigger_button() == Some(dioxus::html::input_data::MouseButton::Auxiliary) {
                                            evt.prevent_default();
                                            evt.stop_propagation();
                                            settings_tab_open.set(false);
                                            show_settings.set(false);
                                        }
                                    },
                                    span {
                                        class: "tab-method method-settings",
                                        "⚙"
                                    }
                                    span { class: "tab-label", "Settings" }
                                    button {
                                        class: "tab-close",
                                        r#type: "button",
                                        title: "Close tab",
                                        onclick: move |evt: MouseEvent| {
                                            evt.stop_propagation();
                                            settings_tab_open.set(false);
                                            show_settings.set(false);
                                        },
                                        crate::ui::icons::ActionIcon { name: "close", size: 13 }
                                    }
                                }
                            }
                            button {
                                class: "tab tab-add",
                                title: "New request tab (⌘T)",
                                onclick: move |_| do_new_tab(()),
                                aria_label: "New request tab",
                                crate::ui::icons::ActionIcon { name: "add", size: 16 }
                            }
                        }
                        if !open_tabs().is_empty() {
                            div { class: "tab-strip-trailing",
                                button {
                                    class: if show_tab_menu() { "tab tab-more active" } else { "tab tab-more" },
                                    title: "All open tabs",
                                    aria_label: "All open tabs",
                                    onclick: move |_| {
                                        selected_menu_tabs.set(std::collections::HashSet::new());
                                        show_tab_menu.set(!show_tab_menu());
                                    },
                                    crate::ui::icons::ActionIcon { name: "chevron-down", size: 14 }
                                }
                            }
                        }
                        EnvSelector {
                            environments: environments(),
                            active_id: active_env_id(),
                            collection: var_edit::target_collection(st).and_then(|id| {
                                collections.read().iter().find(|c| c.id == id).map(|c| (c.name.clone(), c.pinned_environment_id))
                            }),
                            menu_open: st.env_menu_open,
                            variables_open: on_request_page && (st.right_panel)() == Some(right_sidebar::RightPanel::Variables),
                            can_sync: app_settings.read().cloud_sync.enabled && !app_settings.read().cloud_sync.remote_url.trim().is_empty(),
                            on_action: move |action| {
                                let mut st = st;
                                match action {
                                    EnvMenuAction::Select(id) => cloud::switch_to_env(st, id),
                                    EnvMenuAction::TogglePin(env) => {
                                        if let Some(col) = var_edit::target_collection(st) {
                                            env_page::toggle_env_pin(st, col, env);
                                        }
                                    }
                                    EnvMenuAction::Open(id) => open_environment(st, id),
                                    EnvMenuAction::New => {
                                        let id = var_edit::new_environment(st);
                                        cloud::switch_to_env(st, Some(id));
                                        open_environment(st, id);
                                    }
                                    EnvMenuAction::Sync(id) => cloud::sync_selected_env(st, id),
                                    EnvMenuAction::Compare => {
                                        st.hide_stage_pages();
                                        st.vars_active_tab.set(2);
                                        vars_tab_open.set(true);
                                        show_vars.set(true);
                                    }
                                    EnvMenuAction::Variables => {
                                        let panel = right_sidebar::RightPanel::Variables;
                                        let open = on_request_page && *st.right_panel.peek() == Some(panel);
                                        if !on_request_page && !open_tabs.peek().is_empty() {
                                            st.hide_stage_pages();
                                            editing_collection_id.set(None);
                                        }
                                        st.right_panel.set((!open).then_some(panel));
                                    }
                                }
                            },
                        }
                        if show_tab_menu() {
                            DismissBackdrop {
                                z_index: 950,
                                on_dismiss: move |_| show_tab_menu.set(false),
                            }
                            {
                                let cols_snap = collections();
                                let custom_snap = custom_tab_groups();
                                let tabs_snap = open_tabs();
                                let total_tabs = tabs_snap.len();
                                let grouped_menu = group_tabs_for_strip(&tabs_snap, &cols_snap, &custom_snap);
                                let sel_count = selected_menu_tabs().len();
                                rsx! {
                                    div {
                                        class: "tab-dropdown-menu",
                                        div { class: "tab-dropdown-header",
                                            span { "Open Tabs ({total_tabs})" }
                                            div { class: "tab-dropdown-header-actions",
                                                button {
                                                    class: "tab-dropdown-footer-btn tab-dropdown-action-subtle",
                                                    title: "Group the tab strip by collection",
                                                    aria_pressed: if tab_groups_enabled() { "true" } else { "false" },
                                                    onclick: move |_| tab_groups_enabled.set(!tab_groups_enabled()),
                                                    if tab_groups_enabled() { "Ungroup" } else { "Group" }
                                                }
                                                if sel_count > 0 {
                                                    button {
                                                        class: "tab-dropdown-footer-btn",
                                                        onclick: move |_| {
                                                            let ids = selected_menu_tabs();
                                                            selected_menu_tabs.set(std::collections::HashSet::new());
                                                            do_close_selected_tabs(ids);
                                                        },
                                                        "Close ({sel_count})"
                                                    }
                                                }
                                                button {
                                                    class: "tab-dropdown-footer-btn tab-dropdown-action-subtle",
                                                    title: "Close all unmodified tabs",
                                                    onclick: move |_| {
                                                        selected_menu_tabs.set(std::collections::HashSet::new());
                                                        do_close_clean_tabs(());
                                                    },
                                                    "Close Clean"
                                                }
                                                button {
                                                    class: "tab-dropdown-footer-btn",
                                                    onclick: move |_| {
                                                        show_tab_menu.set(false);
                                                        do_close_all_tabs(());
                                                    },
                                                    "Close All"
                                                }
                                            }
                                        }
                                        for (gkey, glabel, gtabs) in grouped_menu {
                                            {
                                                let gkey_close = gkey.clone();
                                                let gcolor = tab_group_accent_color(&gkey);
                                                let gcount = gtabs.len();
                                                rsx! {
                                                    div {
                                                        key: "menu-grp-{gkey}",
                                                        class: "tab-dropdown-group-head",
                                                        span {
                                                            class: "tab-group-dot",
                                                            style: "background: {gcolor};",
                                                        }
                                                        span { class: "tab-dropdown-group-title", "{glabel} ({gcount})" }
                                                        button {
                                                            class: "tab-dropdown-footer-btn",
                                                            title: "Close all tabs in {glabel}",
                                                            onclick: move |evt: MouseEvent| {
                                                                evt.stop_propagation();
                                                                do_close_group_tabs(gkey_close.clone());
                                                            },
                                                            "Close Group"
                                                        }
                                                    }
                                                    for (i, t) in gtabs {
                                                        {
                                                            let tid = t.id;
                                                            let tname = request_tab_display_name(&cols_snap, tid);
                                                            let active = draft().id == tid;
                                                            let tab_draft = if active { draft() } else { t.clone() };
                                                            let is_dirty = is_draft_dirty(&tab_draft, &cols_snap);
                                                            let is_checked = selected_menu_tabs().contains(&tid);
                                                            let idx_label = if i < 9 { format!("⌘{}", i + 1) } else { String::new() };
                                                            rsx! {
                                                                div {
                                                                    key: "menu-{tid}-{i}",
                                                                    class: if active { "tab-dropdown-item active" } else { "tab-dropdown-item" },
                                                                    onclick: move |_| {
                                                                        show_tab_menu.set(false);
                                                                        do_switch_tab(tid);
                                                                    },
                                                                    input {
                                                                        class: "tab-dropdown-check",
                                                                        r#type: "checkbox",
                                                                        checked: is_checked,
                                                                        onclick: move |evt: MouseEvent| {
                                                                            evt.stop_propagation();
                                                                        },
                                                                        onchange: move |_| {
                                                                            let mut set = selected_menu_tabs();
                                                                            if set.contains(&tid) {
                                                                                set.remove(&tid);
                                                                            } else {
                                                                                set.insert(tid);
                                                                            }
                                                                            selected_menu_tabs.set(set);
                                                                        },
                                                                    }
                                                                    if t.protocol != RequestProtocol::Http {
                                                                        span {
                                                                            class: "tab-method method-{t.protocol.badge_class()}",
                                                                            "{t.protocol.badge_label()}"
                                                                        }
                                                                    } else {
                                                                        span {
                                                                            class: "tab-method method-{method_class(t.method)}",
                                                                            "{t.method.as_str()}"
                                                                        }
                                                                    }
                                                                    span { class: "tab-dropdown-name", "{tname}" }
                                                                    if is_dirty {
                                                                        span { class: "tab-dirty-dot", title: "Unsaved changes", "•" }
                                                                    }
                                                                    if !idx_label.is_empty() {
                                                                        span { class: "tab-dropdown-idx", "{idx_label}" }
                                                                    }
                                                                    button {
                                                                        class: "tab-dropdown-item-close",
                                                                        r#type: "button",
                                                                        title: "Close tab",
                                                                        onclick: move |evt: MouseEvent| {
                                                                            evt.stop_propagation();
                                                                            do_close_tab(tid);
                                                                        },
                                                                        crate::ui::icons::ActionIcon { name: "close", size: 13 }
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
                    }

                        if let Some((ctx_tid, ctx_x, ctx_y)) = tab_ctx_menu() {
                            DismissBackdrop {
                                z_index: 1040,
                                on_dismiss: move |_| tab_ctx_menu.set(None),
                            }
                            {
                                let (ctx_gkey, ctx_glabel) = tab_group_key_and_label(
                                    &collections(),
                                    &custom_tab_groups(),
                                    ctx_tid,
                                );
                                rsx! {
                                    div {
                                        id: "tab-ctx-menu",
                                        class: "tab-context-menu",
                                        style: "top: {ctx_y}px; left: {ctx_x}px; visibility: hidden;",
                                        button {
                                            class: "tab-context-item",
                                            onclick: move |_| {
                                                tab_ctx_menu.set(None);
                                                do_close_tab(ctx_tid);
                                            },
                                            span { "Close Tab" }
                                            span { class: "tab-context-shortcut", "⌘W" }
                                        }
                                        button {
                                            class: "tab-context-item",
                                            onclick: move |_| {
                                                tab_ctx_menu.set(None);
                                                do_close_other_tabs(ctx_tid);
                                            },
                                            span { "Close Other Tabs" }
                                        }
                                        button {
                                            class: "tab-context-item",
                                            onclick: move |_| {
                                                tab_ctx_menu.set(None);
                                                do_close_tabs_to_left(ctx_tid);
                                            },
                                            span { "Close Tabs to Left" }
                                        }
                                        button {
                                            class: "tab-context-item",
                                            onclick: move |_| {
                                                tab_ctx_menu.set(None);
                                                do_close_tabs_to_right(ctx_tid);
                                            },
                                            span { "Close Tabs to Right" }
                                        }
                                        button {
                                            class: "tab-context-item",
                                            onclick: move |_| {
                                                tab_ctx_menu.set(None);
                                                do_close_clean_tabs(());
                                            },
                                            span { "Close Unmodified Tabs" }
                                        }
                                        button {
                                            class: "tab-context-item",
                                            onclick: move |_| {
                                                tab_ctx_menu.set(None);
                                                do_close_group_tabs(ctx_gkey.clone());
                                            },
                                            span { "Close Group ({ctx_glabel})" }
                                        }
                                        button {
                                            class: "tab-context-item danger",
                                            onclick: move |_| {
                                                tab_ctx_menu.set(None);
                                                do_close_all_tabs(());
                                            },
                                            span { "Close All Tabs" }
                                        }
                                div { class: "menu-divider" }
                                button {
                                    class: "tab-context-item",
                                    onclick: move |_| {
                                        tab_ctx_menu.set(None);
                                        do_duplicate_tab(ctx_tid);
                                    },
                                    span { "Duplicate Tab" }
                                }
                                button {
                                    class: "tab-context-item",
                                    onclick: move |_| {
                                        tab_ctx_menu.set(None);
                                        let tabs = open_tabs();
                                        if let Some(t) = tabs.iter().find(|t| t.id == ctx_tid) {
                                            renaming_tab_id.set(Some(ctx_tid));
                                            rename_tab_draft.set(t.name.clone());
                                        }
                                    },
                                    span { "Rename Tab" }
                                }
                                button {
                                    class: "tab-context-item",
                                    onclick: move |_| {
                                        tab_ctx_menu.set(None);
                                        let tabs = open_tabs();
                                        if let Some(t) = tabs.iter().find(|t| t.id == ctx_tid) {
                                            crate::ui::copy_to_clipboard(&t.url);
                                            status_msg.set("URL copied to clipboard".into());
                                        }
                                    },
                                    span { "Copy URL" }
                                }
                            }
                                }
                            }
                        }

                    div { class: "workbench-stage",
                    if show_settings() {
                        SettingsPanel {
                            settings: app_settings,
                            data_root: data_root,
                            active_tab: st.settings_tab,
                            on_event: on_settings_event,
                        }
                    } else if show_vars() {
                        VarsPage { st }
                    } else if show_runner() || (st.show_perf)() || (st.show_team)() || (st.show_lint)() || (st.show_whats_new)() {
                        StageToolPages { st }
                    } else if let Some(conflict) = conflict_state() {
                        ConflictResolver {
                            conflict: conflict.clone(),
                            on_server: app_settings().cloud_sync.is_server_workspace(),
                            on_resolved: move |_| {
                                let clone_path = conflict.clone_path.clone();
                                let cur_cols = collections();
                                let cur_envs = environments();
                                let cur_globals = vars().global;
                                let root = data_root();
                                let mut st_res = st;
                                let on_server = app_settings().cloud_sync.is_server_workspace();
                                spawn(async move {
                                    let res = tokio::task::spawn_blocking(move || {
                                        let remaining =
                                            detect_git_conflicts(&clone_path).unwrap_or_default();
                                        let rebasing = is_rebase_in_progress(&clone_path);
                                        if on_server && remaining.is_empty() && !rebasing {
                                            (clone_path, remaining, false, None)
                                        } else if remaining.is_empty() && !rebasing {
                                            let loaded = load_synced_tree_with_secrets(
                                                std::path::Path::new(&root),
                                                &clone_path,
                                                &cur_cols,
                                                &cur_envs,
                                                &cur_globals,
                                            );
                                            (clone_path, remaining, false, Some(loaded))
                                        } else {
                                            (clone_path, remaining, rebasing, None)
                                        }
                                    })
                                    .await;
                                    match res {
                                        Ok((cp, _remaining, _rebasing, Some(Ok((cols, envs, globals))))) => {
                                            conflict_state.set(None);
                                            let _ = cp;
                                            st_res.apply_synced_workspace(
                                                cols,
                                                envs,
                                                globals,
                                                None,
                                                "conflicts resolved",
                                                "",
                                            );
                                            status_msg.set(
                                                "Git conflicts resolved & workspace reloaded".into(),
                                            );
                                        }
                                        Ok((cp, _remaining, _rebasing, Some(Err(e)))) => {
                                            let _ = cp;
                                            conflict_state.set(None);
                                            status_msg.set(format!(
                                                "Conflicts resolved (reload note: {e})"
                                            ));
                                        }
                                        Ok((_, remaining, false, None)) if remaining.is_empty() => {
                                            server_sync::finish_conflict(st_res);
                                        }
                                        Ok((cp, remaining, rebasing, None)) => {
                                            conflict_state.set(Some(ConflictState {
                                                clone_path: cp,
                                                files: remaining,
                                                selected_idx: 0,
                                            }));
                                            if rebasing {
                                                status_msg.set(
                                                    "Remaining rebase step conflicts detected".into(),
                                                );
                                            }
                                        }
                                        Err(e) => {
                                            status_msg.set(format!("conflict reload join: {e}"));
                                        }
                                    }
                                });
                            },
                            on_close: move |_| conflict_state.set(None),
                        }
                    } else if let Some(col) = editing_collection_id().and_then(|cid| collections().into_iter().find(|c| c.id == cid)) {
                        CollectionPage { key: "{col.id}", st, collection: col.clone(), on_event: on_sidebar }
                    } else if let Some(id) = editing_collection_id().filter(|id| find_example_across(&collections.read(), *id).is_some()) {
                        ExamplePage { key: "{id}", st, id, on_event: on_sidebar }
                    } else if let Some((id, kind)) = editing_collection_id().and_then(|id| Some((id, st.page_kind(id)?))) {
                        match kind {
                            PageKind::Environment => rsx! { env_page::EnvironmentPage { key: "{id}", st, id } },
                            PageKind::Schedules => rsx! { runs::SchedulesPage { key: "{id}", st } },
                            PageKind::Schedule => rsx! { runs::SchedulePage { key: "{id}", st, id, on_event: on_sidebar } },
                            PageKind::Run => rsx! { runs::RunPage { key: "{id}", st, id, on_event: on_sidebar } },
                            PageKind::Item(kind) => rsx! { items::ItemRouter { key: "{id}", id, kind } },
                            PageKind::Tool(tool) => rsx! { items::ToolRouter { key: "{id}", tool } },
                            // Drawn above.
                            PageKind::Collection | PageKind::Example => rsx! {},
                        }
                    } else if (st.show_home)() || open_tabs().is_empty() {
                        home::HomePage { on_new: move |()| do_new_tab(()) }
                    } else {
                        {
                            let cur_draft_top = draft();
                            let is_non_http = !matches!(
                                cur_draft_top.protocol,
                                RequestProtocol::Http | RequestProtocol::Grpc
                            );
                            let cur_sending = st.is_request_sending(cur_draft_top.id);
                            let cur_layout = app_settings().ui.layout;
                            let split_class = if is_non_http {
                                "workbench-split protocol-full layout-column".to_string()
                            } else {
                                format!("workbench-split {}", cur_layout.class_token())
                            };
                            rsx! {
                                div {
                                    id: "workbench-split-pane",
                                    class: "{split_class}",
                                    div {
                                        class: "workbench-request-side",
                                {
                                    let cur_draft = cur_draft_top.clone();
                                    let cached_env = request_env_memo();
                                    let ancestor_origin = cached_env.ancestor_origin.clone();
                                    let (effective_vars, _) = cached_env.apply(&cur_draft);
                                    let cur_protocol_log = st.get_request_protocol_log(cur_draft.id);
                                    rsx! {
                                        RequestBuilder {
                                            draft: cur_draft.clone(),
                                            breadcrumb: request_path_names(&collections.read(), cur_draft.id),
                                            vars: effective_vars,
                                            data_root: data_root(),
                                            is_dirty: is_draft_dirty(&cur_draft, &collections()),
                                            ancestor_origin,
                                            on_save: move |_| do_save(()),
                                            on_edit_parent_auth: move |origin_id: Uuid| {
                                                col_vars_open_id.set(Some(origin_id));
                                                col_vars_all.set(true);
                                                show_col_vars.set(true);
                                            },
                                            on_change: move |d: RequestDraft| {
                                                if preview_tab() == Some(d.id) {
                                                    preview_tab.set(None);
                                                }
                                                let mut tabs = open_tabs();
                                                if let Some(slot) = tabs.iter_mut().find(|t| t.id == d.id) {
                                                    *slot = d.clone();
                                                    open_tabs.set(tabs);
                                                }
                                                draft.set(d);
                                            },
                                            on_send: move |_| do_send(()),
                                            on_save_as: move |_| {
                                                let mut st = st;
                                                st.save_dialog.set(Some(SaveDialog {
                                                    draft: draft(),
                                                    save_as: true,
                                                    close_tab: false,
                                                }));
                                            },
                                            on_send_download: move |_| {
                                                let mut st = st;
                                                st.download_after.set(Some(draft().id));
                                                do_send(());
                                            },
                                            on_open_cookies: move |_| {
                                                let mut st = st;
                                                st.show_cookies.set(true);
                                            },
                                            on_beautify_error: Some(EventHandler::new(move |err: String| {
                                                let st = st;
                                                st.notify(err.clone(), ToastLevel::Warn);
                                                let mut msg = status_msg;
                                                msg.set(err);
                                            })),
                                            on_var_edit: move |evt| var_edit::apply(st, evt),
                                            on_protocol_action: move |action: String| {
                                                run_protocol_action(st, action);
                                            },
                                            sending: cur_sending,
                                            protocol_log: cur_protocol_log,
                                        }
                                    }
                                }
                                }

                                if !is_non_http {
                                    div {
                                        class: if matches!(
                                            pane_drag(),
                                            Some(PaneDrag::Request { .. } | PaneDrag::RequestSplitX { .. })
                                        ) {
                                            "pane-resize-h active"
                                        } else {
                                            "pane-resize-h"
                                        },
                                        title: "Drag to resize · Double-click to reset",
                                        onmousedown: {
                                            let split_drag_pending = split_drag_pending.clone();
                                            move |evt| {
                                                evt.prevent_default();
                                                evt.stop_propagation();
                                                if app_settings().ui.layout == crate::core::WorkbenchLayout::Row {
                                                    let start_x = evt.client_coordinates().x;
                                                    let start_pct = split_pct();
                                                    let pending = split_drag_pending.clone();
                                                    pending.store(true, std::sync::atomic::Ordering::Relaxed);
                                                    spawn(async move {
                                                        let val = document::eval(
                                                            "const el = document.getElementById('workbench-split-pane'); return el ? el.getBoundingClientRect().width : window.innerWidth;"
                                                        ).await;
                                                        let container_w = val
                                                            .ok()
                                                            .and_then(|v| v.as_f64())
                                                            .unwrap_or(1000.0);
                                                        if pending.load(std::sync::atomic::Ordering::Relaxed) {
                                                            pane_drag.set(Some(PaneDrag::RequestSplitX {
                                                                start_x,
                                                                start_pct,
                                                                container_w,
                                                            }));
                                                        }
                                                    });
                                                } else {
                                                    pane_drag.set(Some(PaneDrag::Request {
                                                        start_y: evt.client_coordinates().y,
                                                        start_h: if pane_h() > 0.0 {
                                                            pane_h() as u32
                                                        } else {
                                                            420
                                                        },
                                                    }));
                                                }
                                            }
                                        },
                                        ondoubleclick: move |evt| {
                                            evt.prevent_default();
                                            evt.stop_propagation();
                                            let mut st = st;
                                            let mut s = app_settings();
                                            if s.ui.layout == crate::core::WorkbenchLayout::Row {
                                                split_pct.set(55.0);
                                                s.ui.request_split_pct = 55;
                                                status_msg.set("Split reset: 55% / 45%".into());
                                            } else {
                                                pane_h.set(0.0);
                                                s.ui.request_pane_height_px = 0;
                                                status_msg.set("Split reset: default height".into());
                                            }
                                            app_settings.set(s);
                                            st.persist_view_now();
                                        },
                                    }

                                    div {
                                        class: "workbench-response-side",
                                        ResponseViewer {
                                            response: shown_response.clone(),
                                            past: past_note.clone(),
                                            past_calls: past_calls.clone(),
                                            on_past_call: move |id: Option<Uuid>| past_call.set(id.map(|id| (draft.peek().id, id))),
                                            prev_response: prev_responses().get(&draft().id).cloned(),
                                            examples: draft().examples,
                                            draft: Some(draft()),
                                            sending: cur_sending,
                                            default_tab: app_settings().ui.default_response_tab,
                                            wrap_lines: app_settings().ui.wrap_editor_text,
                                            on_open_console: move |_| st.show_in_console(draft.peek().id),
                                            on_cancel: move |_| do_send(()),
                                            on_save_example: on_save_example,
                                            on_share: move |()| if let Some(view) = shown_for_share.clone() { team_pages::share_response(st, &draft.peek(), &view) },
                                            on_auto_assert: on_auto_assert,
                                            on_apply_fix: move |fix: crate::core::DiagnosisFix| {
                                                let mut d = draft();
                                                let msg = crate::core::apply_diagnosis_fix(&mut d, &fix.action);
                                                let mut tabs = open_tabs();
                                                if let Some(slot) = tabs.iter_mut().find(|t| t.id == d.id) {
                                                    *slot = d.clone();
                                                    open_tabs.set(tabs);
                                                }
                                                draft.set(d);
                                                status_msg.set(msg);
                                            },
                                            on_capture_variable: move |(name, source, path): (String, crate::core::CaptureSource, String)| {
                                                let mut d = draft();
                                                let inserted = crate::core::upsert_capture(&mut d.captures, &name, source, &path);
                                                let mut tabs = open_tabs();
                                                if let Some(slot) = tabs.iter_mut().find(|t| t.id == d.id) {
                                                    *slot = d.clone();
                                                    open_tabs.set(tabs);
                                                }
                                                let mut cols = collections();
                                                let mut updated = false;
                                                for col in cols.iter_mut() {
                                                    if col.update_request(d.clone()) {
                                                        updated = true;
                                                        break;
                                                    }
                                                }
                                                if updated {
                                                    collections.set(cols);
                                                    st.persist();
                                                }
                                                draft.set(d);
                                                let verb = if inserted { "added" } else { "updated" };
                                                status_msg.set(format!("auto-chain {verb}: {{{{{name}}}}} ← {path}"));
                                            },
                                            on_set_variable: move |(name, value): (String, String)| {
                                                let mut st = st;
                                                if let Some(id) = active_env_id() {
                                                    let mut envs = environments();
                                                    let mut env_name = String::new();
                                                    if let Some(env) = envs.iter_mut().find(|e| e.id == id) {
                                                        env_name = env.name.clone();
                                                        apply_env_var_edit(env, &name, &value);
                                                    }
                                                    environments.set(envs.clone());
                                                    let mut v = vars();
                                                    sync_env_vars(&envs, Some(id), &mut v);
                                                    vars.set(v);
                                                    st.persist();
                                                    status_msg.set(format!("bound {{{{{name}}}}} in env «{env_name}»"));
                                                } else if let Some(id) = active_collection_id() {
                                                    let mut cols = collections();
                                                    if let Some(col) = cols.iter_mut().find(|c| c.id == id) {
                                                        apply_collection_var_edit(col, &name, &value);
                                                        let mut v = vars();
                                                        v.collection = col.variables_map();
                                                        vars.set(v);
                                                    }
                                                    collections.set(cols);
                                                    st.persist();
                                                    status_msg.set(format!("bound {{{{{name}}}}} in collection vars"));
                                                } else {
                                                    let mut v = vars();
                                                    v.apply_edit(VarResolveScope::Global, &name, &value);
                                                    vars.set(v);
                                                    st.persist_local();
                                                    status_msg.set(format!("bound {{{{{name}}}}} in global vars"));
                                                }
                                            },
                                        }
                                    }
                                }
                        }
                    }
                    }
                    }

                    if (st.terminal_open)() {
                        crate::ui::terminal_panel::TerminalPanel {
                            folder: data_root(),
                            resizing: matches!(pane_drag(), Some(PaneDrag::Console { .. })),
                            on_close: move |()| {
                                let mut open = st.terminal_open;
                                open.set(false);
                            },
                            on_resize_start: move |start_y: f64| pane_drag.set(Some(PaneDrag::Console { start_y, start_h: console_h() as u32 })),
                        }
                    }
                    ConsolePanel {
                        focus: (st.console_focus)(),
                        open: console_open() && !(st.terminal_open)(),
                        lines: console_lines(),
                        resizing: matches!(pane_drag(), Some(PaneDrag::Console { .. })),
                        log_error_details: app_settings().ui.console_log_error_payloads,
                        on_toggle_log_errors: move |val: bool| {
                            let mut st = st;
                            let mut s = app_settings();
                            s.ui.console_log_error_payloads = val;
                            app_settings.set(s);
                            st.persist();
                        },
                        on_toggle: move |_| console_open.set(!console_open()),
                        on_clear: move |_| console_lines.set(vec![]),
                        on_resize_start: move |start_y: f64| {
                            if !console_open() {
                                console_open.set(true);
                            }
                            pane_drag.set(Some(PaneDrag::Console {
                                start_y,
                                start_h: console_h() as u32,
                            }));
                        },
                    }
                }
            }

            RightSidebar { st }
            FooterBar { st }

            // Out-of-flow portal layer: overlays, backdrops, modals & hidden triggers
            // never enter `.app-shell` CSS grid auto-placement.
            div { class: "app-portal-layer",
                if (st.zen_mode)() {
                    button {
                        class: "zen-exit-pill",
                        r#type: "button",
                        title: "Exit Zen Mode (⌘⇧\\ or Esc)",
                        onclick: move |_| {
                            let mut z = st.zen_mode;
                            z.set(false);
                        },
                        span { "Exit Zen" }
                        kbd { "⌘⇧\\" }
                    }
                }
                if top_nav_menus_open {
                    DismissBackdrop {
                        z_index: 900,
                        on_dismiss: move |_| {
                            let mut st = st;
                            st.close_header_menus();
                        },
                    }
                }

                button {
                    id: "putman-btn-zoom-in",
                    style: "display:none;",
                    tabindex: "-1",
                    aria_hidden: "true",
                    onclick: move |_| do_zoom_in(()),
                }
                button {
                    id: "putman-btn-zoom-out",
                    style: "display:none;",
                    tabindex: "-1",
                    aria_hidden: "true",
                    onclick: move |_| do_zoom_out(()),
                }
                button {
                    id: "putman-btn-zoom-reset",
                    style: "display:none;",
                    tabindex: "-1",
                    aria_hidden: "true",
                    onclick: move |_| do_zoom_reset(()),
                }
                button {
                    id: "putman-btn-close-tab",
                    style: "display:none;",
                    tabindex: "-1",
                    aria_hidden: "true",
                    onclick: move |_| do_close_active_tab(()),
                }
                button {
                    id: "putman-btn-new-tab",
                    style: "display:none;",
                    tabindex: "-1",
                    aria_hidden: "true",
                    onclick: move |_| do_new_tab(()),
                }
                button {
                    id: "putman-btn-save",
                    style: "display:none;",
                    tabindex: "-1",
                    aria_hidden: "true",
                    onclick: move |_| do_save(()),
                }
                button {
                    id: "putman-btn-send",
                    style: "display:none;",
                    tabindex: "-1",
                    aria_hidden: "true",
                    onclick: move |_| do_send(()),
                }
                button {
                    id: "putman-btn-next-tab",
                    style: "display:none;",
                    tabindex: "-1",
                    aria_hidden: "true",
                    onclick: move |_| do_step_tab(1),
                }
                button {
                    id: "putman-btn-prev-tab",
                    style: "display:none;",
                    tabindex: "-1",
                    aria_hidden: "true",
                    onclick: move |_| do_step_tab(-1),
                }
                for n in 1..=9usize {
                    button {
                        key: "putman-tab-btn-{n}",
                        id: "putman-btn-tab-{n}",
                        style: "display:none;",
                        tabindex: "-1",
                        aria_hidden: "true",
                        onclick: move |_| do_switch_tab_num(n),
                    }
                }

                if let Some((pct, _)) = zoom_overlay() {
                    div {
                        class: "zoom-overlay-indicator",
                        "Zoom: {pct}%"
                    }
                }

                if let Some(dialog) = (st.save_dialog)() {
                    SaveRequestDialog { key: "{dialog.draft.id}", st, dialog, on_save: do_save_to }
                }
                if let Some(ask) = (st.share)() {
                    team_pages::ShareDialog { key: "{ask.kind}-{ask.source}", ask }
                }
                if (st.show_server)() {
                    server_dialog::ServerDialog { st }
                }
                crate::ui::HistoryCompare {
                    history,
                    pair: st.compare_history,
                    on_open: move |id| on_sidebar(SidebarEvent::new(SidebarAction::OpenHistory, Some(id), None)),
                }
                WorkbenchModals {
                    st,
                    on_send: move |_| do_send(()),
                    on_save: move |_| do_save(()),
                    on_new_tab: move |_| do_new_tab(()),
                }

                set_variable::SetVariableMenu { st }
                ToastContainer {
                    toasts: st.toasts,
                    on_undo: move |what| {
                        let mut st = st;
                        match what {
                            crate::ui::UndoWhat::Tree => st.undo_tree(),
                            crate::ui::UndoWhat::History => st.undo_history(),
                        }
                    },
                }

                if splash_visible() {
                    div {
                        class: if splash_leaving() {
                            "startup-splash leaving"
                        } else {
                            "startup-splash"
                        },
                        div { class: "startup-splash-inner",
                            img {
                                class: "brand-logo brand-logo-splash",
                                src: "{crate::brand::LOGO_SRC.as_str()}",
                                alt: "PutMan",
                            }
                            div { class: "startup-splash-wordmark",
                                span { class: "brand-name", "PutMan" }
                            }
                            div { class: "startup-splash-dots", aria_hidden: "true",
                                span {}
                                span {}
                                span {}
                            }
                        }
                    }
                }

                if let Some(name) = env_switch_overlay() {
                    div { class: "env-switch-overlay",
                        div { class: "env-switch-card",
                            img {
                                class: "brand-logo brand-logo-env",
                                src: "{crate::brand::LOGO_SRC.as_str()}",
                                alt: "PutMan",
                            }
                            div { class: "loading-row",
                                Spinner { }
                                span { class: "loading-text", "Switching environment…" }
                            }
                            div { class: "env-switch-name", "{name}" }
                            div { class: "env-switch-dots", aria_hidden: "true",
                                span {}
                                span {}
                                span {}
                            }
                        }
                    }
                }
            }
        }
    }
}

fn sanitize_rename_name(name: &str) -> String {
    name.trim()
        .trim_start_matches('★')
        .trim()
        .trim_end_matches(" *")
        .trim()
        .to_string()
}

fn count_requests_under(cols: &[Collection], parent_id: Uuid) -> usize {
    for col in cols {
        if col.id == parent_id {
            return col
                .items
                .iter()
                .filter(|i| matches!(i, CollectionItem::Request(_)))
                .count();
        }
        if let Some(n) = count_direct_requests_in(&col.items, parent_id) {
            return n;
        }
    }
    0
}

fn count_direct_requests_in(items: &[CollectionItem], parent_id: Uuid) -> Option<usize> {
    for item in items {
        if let CollectionItem::Folder(f) = item {
            if f.id == parent_id {
                return Some(
                    f.items
                        .iter()
                        .filter(|i| matches!(i, CollectionItem::Request(_)))
                        .count(),
                );
            }
            if let Some(n) = count_direct_requests_in(&f.items, parent_id) {
                return Some(n);
            }
        }
    }
    None
}

fn count_folders_under(cols: &[Collection], parent_id: Uuid) -> usize {
    for col in cols {
        if col.id == parent_id {
            return col
                .items
                .iter()
                .filter(|i| matches!(i, CollectionItem::Folder(_)))
                .count();
        }
        if let Some(n) = count_direct_folders_in(&col.items, parent_id) {
            return n;
        }
    }
    0
}

fn count_direct_folders_in(items: &[CollectionItem], parent_id: Uuid) -> Option<usize> {
    for item in items {
        if let CollectionItem::Folder(f) = item {
            if f.id == parent_id {
                return Some(
                    f.items
                        .iter()
                        .filter(|i| matches!(i, CollectionItem::Folder(_)))
                        .count(),
                );
            }
            if let Some(n) = count_direct_folders_in(&f.items, parent_id) {
                return Some(n);
            }
        }
    }
    None
}

pub fn method_class(m: HttpMethod) -> &'static str {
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

/// Values the console must not show: the vault, and the login of the request.
fn secret_values(vars: &crate::core::VariableContext, auth: &crate::core::AuthConfig) -> Vec<String> {
    let mut all: Vec<String> = vars.vault.entries.values().cloned().collect();
    for v in [&auth.token, &auth.password, &auth.oauth2.client_secret, &auth.oauth2.access_token, &auth.oauth2.refresh_token] {
        all.push(vars.resolve_string(v));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_tabs_for_strip_groups_by_collection_and_custom_group() {
        let mut c1 = Collection::new("Users API");
        let mut c2 = Collection::new("Billing API");
        let r1 = RequestDraft { name: "List Users".into(), ..Default::default() };
        let r2 = RequestDraft { name: "Charge".into(), ..Default::default() };
        let r3 = RequestDraft { name: "Create User".into(), ..Default::default() };
        let r_scratch = RequestDraft { name: "Scratch".into(), ..Default::default() };
        c1.add_request(r1.clone());
        c1.add_request(r3.clone());
        c2.add_request(r2.clone());

        let cols = vec![c1, c2];
        let tabs = vec![r1.clone(), r2.clone(), r3.clone(), r_scratch.clone()];
        let mut custom = std::collections::HashMap::new();
        custom.insert(r_scratch.id, "Pinned".to_string());

        let grouped = super::group_tabs_for_strip(&tabs, &cols, &custom);
        assert_eq!(grouped.len(), 3);
        assert_eq!(grouped[0].1, "Users API");
        assert_eq!(grouped[0].2.len(), 2);
        assert_eq!(grouped[0].2[0].0, 0);
        assert_eq!(grouped[0].2[1].0, 2);
        assert_eq!(grouped[1].1, "Billing API");
        assert_eq!(grouped[1].2.len(), 1);
        assert_eq!(grouped[2].1, "Pinned");
        assert_eq!(grouped[2].2.len(), 1);
    }
}

fn tab_group_key_and_label(
    cols: &[Collection],
    custom_groups: &std::collections::HashMap<Uuid, String>,
    req_id: Uuid,
) -> (String, String) {
    if let Some(name) = custom_groups.get(&req_id) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return (format!("custom:{trimmed}"), trimmed.to_string());
        }
    }
    if let Some(col) = cols.iter().find(|c| c.find_request(req_id).is_some()) {
        return (format!("col:{}", col.id), col.name.clone());
    }
    ("scratch".to_string(), "Scratch".to_string())
}

fn tab_group_accent_color(group_key: &str) -> &'static str {
    const PALETTE: &[&str] = &[
        "#1db954",
        "#38bdf8",
        "#a78bfa",
        "#f59e0b",
        "#f472b6",
        "#2dd4bf",
        "#fb7185",
        "#60a5fa",
    ];
    let mut hash: usize = 5381;
    for b in group_key.bytes() {
        hash = hash.wrapping_mul(33).wrapping_add(b as usize);
    }
    PALETTE[hash % PALETTE.len()]
}

type TabStripGroup = (String, String, Vec<(usize, RequestDraft)>);

fn group_tabs_for_strip(
    tabs: &[RequestDraft],
    cols: &[Collection],
    custom_groups: &std::collections::HashMap<Uuid, String>,
) -> Vec<TabStripGroup> {
    let mut groups: Vec<TabStripGroup> = Vec::new();
    for (idx, t) in tabs.iter().enumerate() {
        let (key, label) = tab_group_key_and_label(cols, custom_groups, t.id);
        if let Some(existing) = groups.iter_mut().find(|(k, _, _)| *k == key) {
            existing.2.push((idx, t.clone()));
        } else {
            groups.push((key, label, vec![(idx, t.clone())]));
        }
    }
    groups
}
