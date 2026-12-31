use std::collections::HashMap;
use std::sync::atomic::Ordering;
use uuid::Uuid;

use dioxus::prelude::*;

use crate::ui::ToastLevel;

use crate::ui::workbench::save_dialog::SaveDialog;
use crate::core::{
    batch_move_items, detect_git_conflicts,
    find_environment, find_request_across, get_team_activity_ex,
    is_rebase_in_progress, pull_workspace, purge_from_trash,
    TreeUndo, push_workspace, reorder_environments, restore_from_trash,
    save_request_to_collections,
    valid_move_destinations, Collection, KeyValue,
    RequestDraft, VariableContext,
};
use crate::storage::JsonStore;
use crate::ui::runner_panel::{RunnerEvent, RunnerPanel};
use crate::ui::var_hover::VarHoverInput;
use crate::ui::workbench::env_page::EnvEditor;
use crate::ui::workbench::var_edit::new_environment;
use crate::ui::workbench::cookie_manager::CookieManager;
use crate::ui::workbench::runs;
use crate::ui::workbench::vault_page::VaultPage;
use crate::ui::workbench::state::{
    execute_batch_delete, execute_tree_delete, ImpexModal, WorkbenchState,
};
use crate::ui::{
    EnvDiffView, LintPanel, ModalShell, TeamModal,
    WhatsNewAction, WhatsNewPanel,
};

/// Index of the Vault tab in `vars_active_tab`.
pub const VAULT_TAB: usize = 3;

#[component]
pub fn VarsPage(st: WorkbenchState) -> Element {
    let mut show_vars = st.show_vars;
    let mut vars_tab_open = st.vars_tab_open;
    let mut vars_active_tab = st.vars_active_tab;
    let mut environments = st.environments;
    let active_env_id = st.active_env_id;
    let mut editing_env_id = st.editing_env_id;
    let mut vars = st.vars;
    let mut drag_env_idx = use_signal(|| None::<usize>);
    let mut drop_env_idx = use_signal(|| None::<usize>);

    if !show_vars() {
        return rsx! {};
    }

    rsx! {
        div {
            class: "vars-page",
            tabindex: "-1",
            onkeydown: move |evt: KeyboardEvent| {
                if evt.key() == Key::Escape {
                    let mut st = st;
                    show_vars.set(false);
                    st.persist();
                }
            },
            div { class: "vars-page-head",
                div { class: "vars-page-title-wrap",
                    h2 { "Environments" }
                    div { class: "vars-tabs",
                        button {
                            class: if vars_active_tab() == 0 { "vars-tab active" } else { "vars-tab" },
                            onclick: move |_| vars_active_tab.set(0),
                            "Environments ({environments().len()})"
                        }
                        button {
                            class: if vars_active_tab() == 1 { "vars-tab active" } else { "vars-tab" },
                            onclick: move |_| vars_active_tab.set(1),
                            "Globals"
                        }
                        button {
                            class: if vars_active_tab() == VAULT_TAB { "vars-tab active" } else { "vars-tab" },
                            onclick: move |_| vars_active_tab.set(VAULT_TAB),
                            "Vault"
                        }
                        button {
                            class: if vars_active_tab() == 2 { "vars-tab active" } else { "vars-tab" },
                            onclick: move |_| vars_active_tab.set(2),
                            "Diff & Drift Inspector"
                        }
                    }
                }
                button {
                    class: "btn btn-ghost vars-close-btn",
                    title: "Close (Esc)",
                    onclick: move |_| {
                        let mut st = st;
                        vars_tab_open.set(false);
                        show_vars.set(false);
                        st.persist();
                    },
                    "✕ Close (Esc)"
                }
            }
            if vars_active_tab() == 0 {
                div { class: "vars-env-layout",
                    div { class: "env-sidebar-col",
                        div { class: "env-sidebar-header",
                            span { "Environments" }
                            button {
                                class: "btn-icon",
                                title: "Add environment",
                                onclick: move |_| editing_env_id.set(Some(new_environment(st))),
                                crate::ui::icons::ActionIcon { name: "add", size: 16 }
                            }
                        }
                        div { class: "env-sidebar-list",
                            for (e_idx, env) in environments().into_iter().enumerate() {
                                {
                                    let id = env.id;
                                    let name = env.name.clone();
                                    let icon = env.icon.clone();
                                    let color = env.color.clone();
                                    let tier = crate::ui::icons::env_tier(&name);
                                    let is_editing = editing_env_id() == Some(id);
                                    let is_active = active_env_id() == Some(id);
                                    let is_dragging = drag_env_idx() == Some(e_idx);
                                    let is_drop_target = drop_env_idx() == Some(e_idx) && !is_dragging;
                                    let item_class = match (is_editing, is_dragging, is_drop_target) {
                                        (true, true, _) => "env-sidebar-item active dragging",
                                        (true, false, true) => "env-sidebar-item active drag-over",
                                        (true, false, false) => "env-sidebar-item active",
                                        (false, true, _) => "env-sidebar-item dragging",
                                        (false, false, true) => "env-sidebar-item drag-over",
                                        (false, false, false) => "env-sidebar-item",
                                    };
                                    rsx! {
                                        div {
                                            key: "{id}",
                                            class: "{item_class}",
                                            draggable: true,
                                            style: if let Some(c) = color.as_deref().filter(|s| !s.trim().is_empty()) {
                                                format!("background: {c}33; border-left: 3px solid {c};")
                                            } else {
                                                String::new()
                                            },
                                            ondragstart: move |_| {
                                                drag_env_idx.set(Some(e_idx));
                                            },
                                            ondragover: move |evt| {
                                                evt.prevent_default();
                                                if drop_env_idx() != Some(e_idx) {
                                                    drop_env_idx.set(Some(e_idx));
                                                }
                                            },
                                            ondragleave: move |_| {
                                                if drop_env_idx() == Some(e_idx) {
                                                    drop_env_idx.set(None);
                                                }
                                            },
                                            ondrop: move |evt| {
                                                evt.prevent_default();
                                                if let Some(from) = drag_env_idx() {
                                                    let mut envs = environments();
                                                    if reorder_environments(&mut envs, from, e_idx) {
                                                        environments.set(envs);
                                                        let mut st = st;
                                                        st.persist();
                                                    }
                                                }
                                                drag_env_idx.set(None);
                                                drop_env_idx.set(None);
                                            },
                                            ondragend: move |_| {
                                                drag_env_idx.set(None);
                                                drop_env_idx.set(None);
                                            },
                                            onclick: move |_| {
                                                editing_env_id.set(Some(id));
                                            },
                                            span {
                                                class: "env-drag-handle",
                                                title: "Drag to reorder",
                                                "⠿"
                                            }
                                            crate::ui::icons::EnvIcon { icon, color: color.clone(), tier, size: 15 }
                                            span { class: "env-name-text", "{name}" }
                                            if is_active {
                                                span { class: "env-active-indicator", "Active" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    div { class: "env-editor-col",
                        {
                            let envs = environments.read();
                            let shown = editing_env_id()
                                .or(active_env_id())
                                .filter(|id| envs.iter().any(|e| e.id == *id))
                                .or_else(|| envs.first().map(|e| e.id));
                            match shown {
                                Some(id) => rsx! {
                                    EnvEditor { key: "{id}", st, id }
                                },
                                None => rsx! {
                                    p { class: "hint", "No environments yet. Use + to create one." }
                                },
                            }
                        }
                    }
                }
            } else if vars_active_tab() == 1 {
                div { class: "vars-page-inner",
                    div { class: "vars-section",
                        h4 { "Globals" }
                        p { class: "vars-section-desc",
                            "Universal variables accessible across all workspaces, environments, and collections."
                        }
                        MapVarEditor {
                            rows: sorted_map_rows(&vars().global),
                            on_change: move |rows: Vec<(String, String)>| {
                                let mut v = vars();
                                v.global = rows_to_map(rows);
                                vars.set(v);
                            },
                        }
                    }

                }
            }
            if vars_active_tab() == VAULT_TAB {
                VaultPage { st }
            }
            if vars_active_tab() == 2 {
                EnvDiffView {
                    environments,
                    active_env_id,
                    on_done: move |_| {
                        let mut st = st;
                        show_vars.set(false);
                        st.persist();
                    },
                }
            }
        }
    }
}

#[component]
pub fn StageToolPages(st: WorkbenchState) -> Element {
    let mut show_lint = st.show_lint;
    let mut lint_tab_open = st.lint_tab_open;
    let mut show_runner = st.show_runner;
    let mut runner_tab_open = st.runner_tab_open;
    let runner_running = st.runner_running;
    let runner_report = st.runner_report;
    let runner_cancel = st.runner_cancel;
    let runner_progress = st.runner_progress;
    let show_perf = st.show_perf;
    let mut show_team = st.show_team;
    let mut team_tab_open = st.team_tab_open;
    let mut team_syncing = st.team_syncing;
    let mut team_activity = st.team_activity;

    let mut collections = st.collections;
    let environments = st.environments;
    let mut active_collection_id = st.active_collection_id;
    let mut active_request_id = st.active_request_id;
    let mut editing_collection_id = st.editing_collection_id;
    let mut draft = st.draft;
    let vars = st.vars;
    let mut status_msg = st.status_msg;
    let app_settings = st.app_settings;
    let active_env_id = st.active_env_id;

    rsx! {
        if show_runner() {
            RunnerPanel {
                collections: collections(),
                environments: environments(),
                active_env_id: active_env_id(),
                selected_id: active_collection_id(),
                target: st.runner_target,
                schedule_first: st.runner_schedule_first,
                running: runner_running(),
                progress: runner_progress(),
                report: runner_report(),
                record: (st.runner_record)(),
                on_event: move |evt| match evt {
                    RunnerEvent::Close => {
                        runner_tab_open.set(false);
                        show_runner.set(false);
                    }
                    RunnerEvent::Cancel => {
                        if let Some(flag) = runner_cancel() {
                            flag.store(true, Ordering::SeqCst);
                            status_msg.set("stopping collection run…".into());
                        }
                    }
                    RunnerEvent::OpenRequest {
                        collection_id,
                        request_id,
                    } => {
                        let cols = collections();
                        if let Some((col_id, req)) = find_request_across(&cols, request_id) {
                            active_collection_id.set(Some(col_id));
                            active_request_id.set(Some(req.id));
                            editing_collection_id.set(None);
                            draft.set(req.clone());
                            let mut tabs = (st.open_tabs)();
                            if !tabs.iter().any(|t| t.id == req.id) {
                                tabs.push(req.clone());
                                st.open_tabs.set(tabs);
                            }
                            let cached = (st.responses)().get(&req.id).cloned();
                            let mut resp_sig = st.response;
                            resp_sig.set(cached);
                            show_runner.set(false);
                        } else {
                            active_collection_id.set(Some(collection_id));
                            show_runner.set(false);
                        }
                    }
                    RunnerEvent::Run(settings) => runs::start(st, settings),
                    RunnerEvent::Schedule { name, settings, frequency } => runs::new_schedule(st, name, settings, frequency),
                    RunnerEvent::OpenPerformance => {
                        let mut st = st;
                        st.hide_stage_pages();
                        st.perf_tab_open.set(true);
                        st.show_perf.set(true);
                    }
                    RunnerEvent::OpenSchedules => runs::open_page(st, runs::SCHEDULES_PAGE),
                    RunnerEvent::ViewRuns(id) => runs::open_runs(st, id),
                    RunnerEvent::SavePreset {
                        collection_id,
                        preset,
                    } => {
                        let mut cols = collections();
                        if let Some(col) = cols.iter_mut().find(|c| c.id == collection_id) {
                            let label = preset.name.clone();
                            if let Some(existing) = col
                                .runner_presets
                                .iter_mut()
                                .find(|p| p.name.eq_ignore_ascii_case(&preset.name))
                            {
                                existing.request_ids = preset.request_ids;
                                existing.iterations = preset.iterations;
                                existing.delay_ms = preset.delay_ms;
                                existing.data_file = preset.data_file;
                                existing.stop_on_error = preset.stop_on_error;
                                existing.persist_vars = preset.persist_vars;
                                status_msg.set(format!("updated playlist «{label}»"));
                            } else {
                                col.runner_presets.push(preset);
                                status_msg.set(format!("saved playlist «{label}»"));
                            }
                            collections.set(cols);
                            st.persist();
                        }
                    }
                    RunnerEvent::DeletePreset {
                        collection_id,
                        preset_id,
                    } => {
                        let mut cols = collections();
                        if let Some(col) = cols.iter_mut().find(|c| c.id == collection_id) {
                            col.runner_presets.retain(|p| p.id != preset_id);
                            collections.set(cols);
                            st.persist();
                            status_msg.set("deleted playlist".into());
                        }
                    }
                },
            }
        } else if (st.show_whats_new)() {
            WhatsNewPanel {
                upgraded_from: (st.upgraded_from_version)(),
                on_action: move |act| {
                    let mut st_m = st;
                    match act {
                        WhatsNewAction::Close => {
                            st_m.whats_new_tab_open.set(false);
                            st_m.show_whats_new.set(false);
                        }
                        WhatsNewAction::OpenSettings => {
                            st_m.hide_stage_pages();
                            st_m.settings_tab_open.set(true);
                            st_m.show_settings.set(true);
                        }
                        WhatsNewAction::OpenEnvironments => {
                            st_m.hide_stage_pages();
                            st_m.vars_tab_open.set(true);
                            st_m.show_vars.set(true);
                        }
                        WhatsNewAction::OpenRunner => {
                            st_m.hide_stage_pages();
                            st_m.runner_tab_open.set(true);
                            st_m.show_runner.set(true);
                        }
                        WhatsNewAction::OpenLint => {
                            st_m.hide_stage_pages();
                            st_m.lint_tab_open.set(true);
                            st_m.show_lint.set(true);
                        }
                        WhatsNewAction::OpenRequest => {
                            st_m.hide_stage_pages();
                        }
                    }
                },
            }
        } else if show_lint() {
            LintPanel {
                collections: collections(),
                vars: vars(),
                on_close: move |_| {
                    lint_tab_open.set(false);
                    show_lint.set(false);
                },
            }
        } else if show_perf() {
            super::perf_page::PerfPage { st }
        } else if show_team() {
            TeamModal {
                activity: team_activity(),
                is_syncing: team_syncing() || (st.cloud_busy)(),
                on_close: move |_| {
                    team_tab_open.set(false);
                    show_team.set(false);
                },
                on_refresh: move |_| {
                    if (st.cloud_busy)() || team_syncing() {
                        return;
                    }
                    let Ok(store) = JsonStore::open_path(&(st.data_root)()) else {
                        status_msg.set("team: cannot open store".into());
                        return;
                    };
                    let settings = app_settings();
                    let clone_path = settings.cloud_sync.resolved_clone_path(store.root());
                    team_syncing.set(true);
                    let mut st_busy = st;
                    st_busy.cloud_busy.set(true);
                    spawn(async move {
                        let res = tokio::task::spawn_blocking(move || {
                            get_team_activity_ex(&clone_path, 30, true).map_err(|e| e.to_string())
                        })
                        .await;
                        match res {
                            Ok(Ok(act)) => {
                                team_activity.set(act);
                                status_msg.set("team: refreshed activity".into());
                            }
                            Ok(Err(e)) => status_msg.set(format!("team refresh: {e}")),
                            Err(e) => status_msg.set(format!("team join: {e}")),
                        }
                        team_syncing.set(false);
                        st_busy.cloud_busy.set(false);
                    });
                },
                on_pull: move |_| {
                    if app_settings().cloud_sync.is_server_workspace() {
                        return crate::ui::workbench::server_sync::sync_now(st);
                    }
                    if (st.cloud_busy)() || team_syncing() {
                        return;
                    }
                    let Ok(store) = JsonStore::open_path(&(st.data_root)()) else {
                        return;
                    };
                    let root = store.root().to_path_buf();
                    let mut settings = app_settings();
                    if settings.cloud_sync.remote_url.trim().is_empty() {
                        status_msg.set("Configure Remote Git URL in Cloud Settings first".into());
                        return;
                    }
                    settings.cloud_sync.enabled = true;
                    let clone_path = settings.cloud_sync.resolved_clone_path(&root);
                    let envs = environments();
                    let cols = collections();
                    let globals = vars().global;
                    team_syncing.set(true);
                    let mut st_busy = st;
                    st_busy.cloud_busy.set(true);
                    spawn(async move {
                        let cp_bg = clone_path.clone();
                        let res = tokio::task::spawn_blocking(move || {
                            let r = pull_workspace(&root, &mut settings, &cols, &envs, &globals);
                            let act = get_team_activity_ex(&cp_bg, 30, false).ok();
                            let need_conflicts =
                                r.is_err() || matches!(&r, Ok(sw) if !sw.result.ok);
                            let (conflicts, rebasing) = if need_conflicts {
                                (
                                    detect_git_conflicts(&cp_bg).unwrap_or_default(),
                                    is_rebase_in_progress(&cp_bg),
                                )
                            } else {
                                (Vec::new(), false)
                            };
                            (r, settings, act, conflicts, rebasing)
                        })
                        .await;
                        team_syncing.set(false);
                        st_busy.cloud_busy.set(false);
                        match res {
                            Ok((Ok(synced), updated_settings, act, conflicts, rebasing)) => {
                                if !synced.result.ok {
                                    st_busy.patch_cloud_meta(
                                        &updated_settings.cloud_sync.last_status,
                                        &updated_settings.cloud_sync.last_branch,
                                        Some(true),
                                        None,
                                        None,
                                    );
                                    if crate::ui::workbench::cloud::open_conflicts_if_any(
                                        st_busy,
                                        clone_path,
                                        conflicts,
                                        rebasing,
                                    ) {
                                        show_team.set(false);
                                    } else {
                                        status_msg.set(format!("pull: {}", synced.result.message));
                                    }
                                    return;
                                }
                                st_busy.apply_synced_workspace(
                                    synced.collections,
                                    synced.environments,
                                    synced.globals,
                                    None,
                                    &synced.result.message,
                                    &synced.result.branch,
                                );
                                st_busy.patch_cloud_meta(
                                    &synced.result.message,
                                    &synced.result.branch,
                                    Some(true),
                                    None,
                                    None,
                                );
                                if let Some(act) = act {
                                    team_activity.set(act);
                                }
                                status_msg.set(synced.result.message);
                            }
                            Ok((Err(e), _, _, conflicts, rebasing)) => {
                                if crate::ui::workbench::cloud::open_conflicts_if_any(
                                    st_busy,
                                    clone_path,
                                    conflicts,
                                    rebasing,
                                ) {
                                    show_team.set(false);
                                } else {
                                    status_msg.set(format!("pull: {e}"));
                                }
                            }
                            Err(e) => status_msg.set(format!("pull join: {e}")),
                        }
                    });
                },
                on_push: move |_| {
                    if app_settings().cloud_sync.is_server_workspace() {
                        return crate::ui::workbench::server_sync::sync_now(st);
                    }
                    if (st.cloud_busy)() || team_syncing() {
                        return;
                    }
                    let Ok(store) = JsonStore::open_path(&(st.data_root)()) else {
                        return;
                    };
                    let root = store.root().to_path_buf();
                    let mut settings = app_settings();
                    if settings.cloud_sync.remote_url.trim().is_empty() {
                        status_msg.set("Configure Remote Git URL in Cloud Settings first".into());
                        return;
                    }
                    settings.cloud_sync.enabled = true;
                    let clone_path = settings.cloud_sync.resolved_clone_path(&root);
                    let envs = environments();
                    let cols = collections();
                    let v = vars();
                    let active_env_name = find_environment(&envs, active_env_id())
                        .map(|e| e.name.clone())
                        .unwrap_or_else(|| "No Environment".into());
                    let commit = settings.cloud_sync.commit_message.clone();
                    team_syncing.set(true);
                    let mut st_busy = st;
                    st_busy.cloud_busy.set(true);
                    spawn(async move {
                        let cp_bg = clone_path.clone();
                        let res = tokio::task::spawn_blocking(move || {
                            let r = push_workspace(
                                &root,
                                &mut settings,
                                &cols,
                                &envs,
                                &active_env_name,
                                Some(commit.as_str()),
                                &v,
                            );
                            let act = get_team_activity_ex(&cp_bg, 30, false).ok();
                            let (conflicts, rebasing) = if !r.ok {
                                (
                                    detect_git_conflicts(&cp_bg).unwrap_or_default(),
                                    is_rebase_in_progress(&cp_bg),
                                )
                            } else {
                                (Vec::new(), false)
                            };
                            (r, settings, act, conflicts, rebasing)
                        })
                        .await;
                        team_syncing.set(false);
                        st_busy.cloud_busy.set(false);
                        if let Ok((r, updated_settings, act, conflicts, rebasing)) = res {
                            st_busy.patch_cloud_meta(
                                &updated_settings.cloud_sync.last_status,
                                &updated_settings.cloud_sync.last_branch,
                                Some(true),
                                None,
                                None,
                            );
                            if let Some(act) = act {
                                team_activity.set(act);
                            }
                            if !r.ok
                                && crate::ui::workbench::cloud::open_conflicts_if_any(
                                    st_busy,
                                    clone_path,
                                    conflicts,
                                    rebasing,
                                )
                            {
                                show_team.set(false);
                            } else {
                                status_msg.set(r.message);
                                st_busy.persist_local();
                            }
                        }
                    });
                },
            }
        }
    }
}

#[component]
pub fn WorkbenchModals(
    st: WorkbenchState,
    on_send: EventHandler<()>,
    on_save: EventHandler<()>,
    on_new_tab: EventHandler<()>,
) -> Element {
    let mut show_palette = st.show_palette;
    let mut pending_delete = st.pending_delete;
    let mut pending_batch_move = st.pending_batch_move;
    let mut pending_close_tab = st.pending_close_tab;
    let mut pending_git_switch = st.pending_git_switch;
    let mut pending_workspace_switch = st.pending_workspace_switch;
    let mut new_mcp_tools_modal = st.new_mcp_tools_modal;
    let mut mcp_install_status = st.mcp_install_status;
    let mut show_trash = st.show_trash;
    let show_cookies = st.show_cookies;
    let mut show_col_vars = st.show_col_vars;
    let mut col_vars_all = st.col_vars_all;
    let mut col_vars_open_id = st.col_vars_open_id;
    let mut impex_modal = st.impex_modal;
    let mut collections = st.collections;
    let mut active_collection_id = st.active_collection_id;
    let mut active_request_id = st.active_request_id;
    let mut draft = st.draft;
    let mut trash = st.trash;
    let vars = st.vars;
    let mut status_msg = st.status_msg;

    rsx! {
        if show_palette() {
            crate::ui::command_palette::CommandPalette {
                st,
                on_send: move |_| on_send.call(()),
                on_save: move |_| on_save.call(()),
                on_new_tab: move |_| on_new_tab.call(()),
                on_close: move |_| {
                    show_palette.set(false);
                    spawn(async move {
                        let script = r#"
                            setTimeout(() => {
                                let target = window.__putman_last_focused;
                                if (!target || !document.contains(target) || target.classList.contains('palette-search-input')) {
                                    target = document.getElementById('np-url-input') || document.querySelector('.url-input');
                                }
                                if (target && typeof target.focus === 'function') {
                                    target.focus();
                                    if (target.id === 'np-url-input' && typeof target.select === 'function') {
                                        target.select();
                                    }
                                } else {
                                    const shell = document.querySelector('.app-shell') || document.body;
                                    if (shell) {
                                        if (!shell.hasAttribute('tabindex')) shell.setAttribute('tabindex', '-1');
                                        shell.focus();
                                    }
                                }
                            }, 10);
                        "#;
                        let _ = document::eval(script).await;
                    });
                },
            }
        }

        if let Some((next_settings, reason)) = pending_git_switch() {
            {
                let target_label = if !next_settings.cloud_sync.remote_url.trim().is_empty() {
                    crate::core::cloud_sync::mask_remote_url(&next_settings.cloud_sync.remote_url)
                } else if !next_settings.cloud_sync.clone_path.trim().is_empty() {
                    next_settings.cloud_sync.clone_path.clone()
                } else {
                    "(cleared)".into()
                };
                rsx! {
                    ModalShell {
                        title: "Switch Git Repository?".to_string(),
                        z_index: 2400,
                        on_close: move |_| pending_git_switch.set(None),
                        div { class: "modal-body",
                            p {
                                "Switching to "
                                strong { "{target_label}" }
                                " will clear the current workspace UI."
                            }
                            p { class: "hint", "Detected {reason}." }
                        }
                        div { class: "modal-actions",
                            button {
                                class: "btn btn-ghost",
                                onclick: move |_| pending_git_switch.set(None),
                                "Cancel"
                            }
                            button {
                                class: "btn btn-ghost danger",
                                onclick: move |_| {
                                    let mut st = st;
                                    pending_git_switch.set(None);
                                    st.app_settings.set(next_settings.clone());
                                    st.persist_local();
                                    crate::ui::workbench::cloud::cloud_switch_repo(st);
                                },
                                "Discard & Switch"
                            }
                        }
                    }
                }
            }
        }

        if !new_mcp_tools_modal().is_empty() {
            {
                let added = new_mcp_tools_modal();
                rsx! {
                    ModalShell {
                        title: format!("{} new MCP tool(s) available", added.len()),
                        z_index: 2400,
                        on_close: move |_| {
                            new_mcp_tools_modal.set(Vec::new());
                            mcp_install_status.set(None);
                        },
                        div { class: "modal-body",
                            p {
                                "This update added new MCP tools for your AI coding agents. Install/refresh the PutMan MCP configuration in detected IDEs to make them available."
                            }
                            div {
                                style: "display: flex; flex-wrap: wrap; gap: 6px; max-height: 180px; overflow-y: auto; margin-top: 10px;",
                                for tool in &added {
                                    code {
                                        key: "{tool}",
                                        style: "font-size: 11px; padding: 3px 8px; border-radius: 6px; background: var(--bg-input); border: 1px solid var(--surface-border);",
                                        "{tool}"
                                    }
                                }
                            }
                            if let Some(status) = mcp_install_status() {
                                p { class: "hint", style: "margin-top: 10px;", "{status}" }
                            }
                        }
                        div { class: "modal-actions",
                            button {
                                class: "btn btn-ghost",
                                r#type: "button",
                                onclick: move |_| {
                                    new_mcp_tools_modal.set(Vec::new());
                                    mcp_install_status.set(None);
                                },
                                "Later"
                            }
                            button {
                                class: "btn btn-primary",
                                r#type: "button",
                                onclick: move |_| {
                                    mcp_install_status.set(Some("Installing MCP tools in detected IDEs…".into()));
                                    spawn(async move {
                                        let res = tokio::task::spawn_blocking(|| {
                                            let bin = std::env::current_exe()
                                                .unwrap_or_else(|_| std::path::PathBuf::from("putman"));
                                            let targets = crate::core::mcp_setup::scan_installed_ides();
                                            if targets.is_empty() {
                                                return "No supported IDEs detected. Run `putman mcp setup` in a terminal to configure manually.".to_string();
                                            }
                                            let mut ok = Vec::new();
                                            let mut failed = Vec::new();
                                            for t in &targets {
                                                match crate::core::mcp_setup::configure_target(t, &bin) {
                                                    Ok(()) => ok.push(t.name),
                                                    Err(e) => failed.push(format!("{}: {e}", t.name)),
                                                }
                                            }
                                            if failed.is_empty() {
                                                format!("Installed/updated MCP tools for: {}. Restart your IDE to load them.", ok.join(", "))
                                            } else {
                                                format!(
                                                    "Updated: {}. Failed: {}.",
                                                    if ok.is_empty() { "none".to_string() } else { ok.join(", ") },
                                                    failed.join("; ")
                                                )
                                            }
                                        })
                                        .await;
                                        match res {
                                            Ok(msg) => mcp_install_status.set(Some(msg)),
                                            Err(e) => mcp_install_status.set(Some(format!("Install task failed: {e}"))),
                                        }
                                    });
                                },
                                "Install MCP Tools"
                            }
                        }
                    }
                }
            }
        }

        if let Some(switch) = pending_workspace_switch() {
            ModalShell {
                title: "Stop run and switch workspace?".to_string(),
                z_index: 2400,
                on_close: move |_| pending_workspace_switch.set(None),
                div { class: "modal-body",
                    if let Some(run) = st.active_run_label() {
                        p { "A {run} is still in progress. Switching workspace will stop it and discard its results." }
                    } else {
                        p { "The run has finished. Switch workspace now?" }
                    }
                }
                div { class: "modal-actions",
                    button {
                        class: "btn btn-ghost",
                        onclick: move |_| pending_workspace_switch.set(None),
                        "No, stay here"
                    }
                    button {
                        class: "btn btn-ghost danger",
                        onclick: move |_| {
                            let mut st = st;
                            pending_workspace_switch.set(None);
                            st.commit_workspace_switch(switch.clone());
                        },
                        "Yes, switch"
                    }
                }
            }
        }

        if let Some(del) = pending_delete() {
            {
                let del_id = del.id;
                let del_ids = del.ids.clone();
                let del_label = del.label.clone();
                let is_batch = del_ids.len() > 1;
                let title = if is_batch {
                    format!("Delete {} items?", del_ids.len())
                } else {
                    "Delete item?".to_string()
                };
                let prompt = if is_batch {
                    format!("Delete {} selected items?", del_ids.len())
                } else {
                    if collections.read().iter().any(|c| c.id == del_id) {
                        format!("Move “{del_label}” to Trash?")
                    } else {
                        format!("Delete “{del_label}”?")
                    }
                };
                rsx! {
                    ModalShell {
                        title,
                        z_index: 2400,
                        on_close: move |_| pending_delete.set(None),
                        div { class: "modal-body",
                            p { "{prompt}" }
                        }
                        div { class: "modal-actions",
                            button {
                                class: "btn btn-ghost",
                                onclick: move |_| pending_delete.set(None),
                                "Cancel"
                            }
                            button {
                                class: "btn btn-ghost danger",
                                onclick: move |_| {
                                    let mut st = st;
                                    pending_delete.set(None);
                                    let mut cols = collections();
                                    let undo = TreeUndo::before_delete(
                                        &cols,
                                        &del_ids,
                                        if is_batch { format!("Deleted {} items", del_ids.len()) } else { format!("Deleted “{del_label}”") },
                                    );
                                    let mut tr = trash();
                                    let mut col_id = active_collection_id();
                                    let mut req_id = active_request_id();
                                    let mut d = draft();
                                    let mut tabs = (st.open_tabs)();
                                    if is_batch {
                                        let count = execute_batch_delete(
                                            &del_ids,
                                            &mut cols,
                                            &mut tr,
                                            &mut col_id,
                                            &mut req_id,
                                            &mut d,
                                            &mut tabs,
                                        );
                                        st.open_tabs.set(tabs);
                                        status_msg.set(format!("Deleted {count} items"));
                                    } else {
                                        if let Some(msg) = execute_tree_delete(
                                            del_id,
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
                                    }
                                    trash.set(tr);
                                    collections.set(cols);
                                    active_collection_id.set(col_id);
                                    active_request_id.set(req_id);
                                    draft.set(d);
                                    st.after_tree_change();
                                    st.offer_tree_undo(undo);
                                    st.persist();
                                },
                                "Delete"
                            }
                        }
                    }
                }
            }
        }

        if (st.confirm_clear_history)() {
            ModalShell {
                title: "Clear history?".to_string(),
                z_index: 2400,
                on_close: move |_| {
                    let mut open = st.confirm_clear_history;
                    open.set(false);
                },
                div { class: "modal-body",
                    p { "All {st.history.read().len()} requests in History and their saved responses will be deleted. Collections and open tabs stay as they are." }
                }
                div { class: "modal-actions",
                    button {
                        class: "btn btn-ghost",
                        onclick: move |_| {
                            let mut open = st.confirm_clear_history;
                            open.set(false);
                        },
                        "Cancel"
                    }
                    button {
                        class: "btn btn-ghost danger",
                        onclick: move |_| {
                            let mut st = st;
                            st.confirm_clear_history.set(false);
                            let all: Vec<_> = st.history.peek().iter().map(|h| h.id).collect();
                            st.delete_history(&all);
                        },
                        "Clear history"
                    }
                }
            }
        }

        if let Some(move_ids) = pending_batch_move() {
            {
                let cols = collections();
                let destinations = valid_move_destinations(&cols, &move_ids);
                let count = move_ids.len();
                let title = format!("Move {count} item{} to...", if count == 1 { "" } else { "s" });
                rsx! {
                    ModalShell {
                        title,
                        z_index: 2400,
                        on_close: move |_| pending_batch_move.set(None),
                        div { class: "modal-body move-modal-body",
                            if destinations.is_empty() {
                                p { class: "hint", "No available destination folders or collections." }
                            } else {
                                for (di, dest) in destinations.into_iter().enumerate() {
                                    {
                                        let did = dest.id;
                                        let pad = dest.depth * 14 + 10;
                                        let icon = if dest.is_collection { "📦" } else { "📁" };
                                        rsx! {
                                            button {
                                                key: "{did}-{di}",
                                                class: "move-target-row",
                                                style: "padding-left: {pad}px;",
                                                onclick: {
                                                    let move_ids = move_ids.clone();
                                                    move |_| {
                                                        let mut st = st;
                                                        pending_batch_move.set(None);
                                                        let mut cols = collections();
                                                        let ids = super::in_tree_order(&cols, &move_ids);
                                                        let undo = TreeUndo::before_move(&cols, &ids, format!("Moved {} item{}", ids.len(), if ids.len() == 1 { "" } else { "s" }));
                                                        let count = batch_move_items(&mut cols, &ids, did);
                                                        if count > 0 {
                                                            collections.set(cols);
                                                            st.offer_tree_undo(undo);
                                                            status_msg.set(format!(
                                                                "moved {} item{}",
                                                                count,
                                                                if count == 1 { "" } else { "s" }
                                                            ));
                                                            st.persist();
                                                        } else {
                                                            status_msg.set("cannot move there".into());
                                                        }
                                                    }
                                                },
                                                span { class: "move-target-icon", "{icon}" }
                                                span { class: "move-target-name", "{dest.name}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        div { class: "modal-actions",
                            button {
                                class: "btn btn-ghost",
                                onclick: move |_| pending_batch_move.set(None),
                                "Cancel"
                            }
                        }
                    }
                }
            }
        }

        if let Some(pending) = pending_close_tab() {
            {
                let req_name = if pending.draft.name.trim().is_empty() {
                    "Untitled Request".to_string()
                } else {
                    pending.draft.name.clone()
                };
                rsx! {
                    ModalShell {
                        title: "Save Changes?".to_string(),
                        z_index: 2400,
                        on_close: move |_| pending_close_tab.set(None),
                        div { class: "modal-body",
                            p {
                                "Do you want to save the changes you made to "
                                strong { "“{req_name}”" }
                                "?"
                            }
                            p { class: "hint", "Your changes will be lost if you discard them." }
                        }
                        div { class: "modal-actions",
                            button {
                                class: "btn btn-ghost",
                                onclick: move |_| pending_close_tab.set(None),
                                "Cancel"
                            }
                            button {
                                class: "btn btn-ghost danger",
                                onclick: {
                                    let tid = pending.tab_id;
                                    move |_| {
                                        pending_close_tab.set(None);
                                        let mut tabs = (st.open_tabs)();
                                        let cur = (st.draft)();
                                        let Some(idx) = tabs.iter().position(|t| t.id == tid) else {
                                            return;
                                        };
                                        let closing_active = cur.id == tid;
                                        tabs.remove(idx);
                                        if tabs.is_empty() {
                                            let mut st = st;
                                            st.active_request_id.set(None);
                                            st.response.set(None);
                                            st.draft.set(RequestDraft::default());
                                            st.open_tabs.set(tabs.clone());
                                            st.cleanup_closed_tabs(&tabs, None);
                                            st.persist_now();
                                            st.status_msg.set("tab closed".into());
                                            return;
                                        }
                                        let mut next_active = Some(cur.id);
                                        if closing_active {
                                            let mut st = st;
                                            let next_idx = if idx < tabs.len() { idx } else { tabs.len() - 1 };
                                            let next = tabs[next_idx].clone();
                                            next_active = Some(next.id);
                                            st.draft.set(next.clone());
                                            st.active_request_id.set(Some(next.id));
                                            let resp_map = (st.responses)();
                                            if let Some(cached) = resp_map.get(&next.id).cloned() {
                                                st.response.set(Some(cached));
                                            } else {
                                                st.response.set(None);
                                            }
                                        }
                                        let mut st = st;
                                        st.open_tabs.set(tabs.clone());
                                        st.cleanup_closed_tabs(&tabs, next_active);
                                        st.persist_now();
                                        st.status_msg.set("changes discarded".into());
                                    }
                                },
                                "Discard Changes"
                            }
                            button {
                                class: "btn btn-send",
                                onclick: {
                                    let pd = pending.draft.clone();
                                    let tid = pending.tab_id;
                                    move |_| {
                                        let mut st = st;
                                        pending_close_tab.set(None);
                                        if find_request_across(&collections.read(), pd.id).is_none() {
                                            st.save_dialog.set(Some(SaveDialog {
                                                draft: pd.clone(),
                                                save_as: false,
                                                close_tab: true,
                                            }));
                                            return;
                                        }
                                        let mut cols = collections();
                                        let owner = save_request_to_collections(&mut cols, active_collection_id(), pd.clone());
                                        collections.set(cols);
                                        active_collection_id.set(Some(owner));
                                        let mut tabs = (st.open_tabs)();
                                        let cur = (st.draft)();
                                        let Some(idx) = tabs.iter().position(|t| t.id == tid) else {
                                            st.persist_now();
                                            return;
                                        };
                                        let closing_active = cur.id == tid;
                                        tabs.remove(idx);
                                        if tabs.is_empty() {
                                            st.active_request_id.set(None);
                                            st.response.set(None);
                                            st.draft.set(RequestDraft::default());
                                            st.open_tabs.set(tabs.clone());
                                            st.cleanup_closed_tabs(&tabs, None);
                                            st.persist_now();
                                            st.status_msg.set(format!("saved & closed '{}'", pd.name));
                                            return;
                                        }
                                        let mut next_active = Some(cur.id);
                                        if closing_active {
                                            let next_idx = if idx < tabs.len() { idx } else { tabs.len() - 1 };
                                            let next = tabs[next_idx].clone();
                                            next_active = Some(next.id);
                                            st.draft.set(next.clone());
                                            st.active_request_id.set(Some(next.id));
                                            let resp_map = (st.responses)();
                                            if let Some(cached) = resp_map.get(&next.id).cloned() {
                                                st.response.set(Some(cached));
                                            } else {
                                                st.response.set(None);
                                            }
                                        }
                                        st.open_tabs.set(tabs.clone());
                                        st.cleanup_closed_tabs(&tabs, next_active);
                                        st.persist_now();
                                        st.status_msg.set(format!("saved & closed '{}'", pd.name));
                                    }
                                },
                                "Save & Close"
                            }
                        }
                    }
                }
            }
        }

        if show_trash() {
            ModalShell {
                title: "Trash".to_string(),
                on_close: move |_| show_trash.set(false),
                div { class: "modal-body",
                    if trash().is_empty() {
                        p { class: "hint", "Trash is empty. Deleted collections are kept here until you delete them for good." }
                    } else {
                        for (ti, c) in trash().into_iter().enumerate() {
                            TrashRow { key: "{c.id}-{ti}", st, collection: c }
                        }
                    }
                }
                div { class: "modal-actions",
                    button { class: "btn btn-ghost", onclick: move |_| show_trash.set(false), "Close" }
                }
            }
        }

        if show_cookies() {
            CookieManager { st }
        }

        if show_col_vars() {
            ModalShell {
                title: "Collection variables".to_string(),
                class: "col-vars-modal".to_string(),
                on_close: move |_| {
                    let mut st = st;
                    show_col_vars.set(false);
                    st.persist();
                },
                div { class: "modal-body",
                    div { class: "modal-tabs",
                        button {
                            class: if !col_vars_all() { "builder-tab active" } else { "builder-tab" },
                            onclick: move |_| col_vars_all.set(false),
                            "Active"
                        }
                        button {
                            class: if col_vars_all() { "builder-tab active" } else { "builder-tab" },
                            onclick: move |_| {
                                col_vars_all.set(true);
                                if col_vars_open_id().is_none() {
                                    col_vars_open_id.set(active_collection_id());
                                }
                            },
                            "All collections"
                        }
                    }
                    {
                        let cols = collections();
                        let active_id = active_collection_id();
                        if !col_vars_all() {
                            let col = active_id.and_then(|id| cols.iter().find(|c| c.id == id));
                            match col {
                                Some(c) => {
                                    let cid = c.id;
                                    let rows = c.variables.clone();
                                    let name = c.name.clone();
                                    rsx! {
                                        p { class: "hint",
                                            "Editing “{name}” — synced to VariableContext.collection"
                                        }
                                        ColVarEditor {
                                            collection_id: cid,
                                            rows,
                                            sync_active: true,
                                            collections,
                                            vars,
                                        }
                                    }
                                }
                                None => rsx! {
                                    p { class: "hint", "Select a collection in the sidebar first." }
                                },
                            }
                        } else {
                            rsx! {
                                p { class: "hint",
                                    "Browse and edit variables for every collection. Active collection still drives VariableContext.collection."
                                }
                                div { class: "col-vars-accordion",
                                    for c in cols.iter() {
                                        {
                                            let cid = c.id;
                                            let name = c.name.clone();
                                            let rows = c.variables.clone();
                                            let n = rows.len();
                                            let open = col_vars_open_id() == Some(cid);
                                            let is_active = active_id == Some(cid);
                                            rsx! {
                                                div { class: "col-vars-section",
                                                    button {
                                                        class: "col-vars-section-head",
                                                        onclick: move |_| {
                                                            if col_vars_open_id() == Some(cid) {
                                                                col_vars_open_id.set(None);
                                                            } else {
                                                                col_vars_open_id.set(Some(cid));
                                                            }
                                                        },
                                                        span { style: "display: inline-flex; align-items: center; gap: 6px;",
                                                            if open {
                                                                super::super::icons::ActionIcon { name: "chevron-down", size: 14 }
                                                            } else {
                                                                super::super::icons::ActionIcon { name: "chevron-right", size: 14 }
                                                            }
                                                            "{name}"
                                                            if is_active { " · active" }
                                                        }
                                                        span { class: "hint", "{n} vars" }
                                                    }
                                                    if open {
                                                        ColVarEditor {
                                                            collection_id: cid,
                                                            rows,
                                                            sync_active: is_active,
                                                            collections,
                                                            vars,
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
                    div { class: "kv-actions",
                        button {
                            class: "btn btn-send",
                            onclick: move |_| {
                                let mut st = st;
                                show_col_vars.set(false);
                                st.persist();
                            },
                            "✕ Close"
                        }
                    }
                }
            }
        }

        if let Some(modal) = impex_modal() {
            match modal {
                ImpexModal::Import { text } => rsx! {
                    super::import_dialog::ImportDialog { text, on_close: move |()| impex_modal.set(None) }
                },
                ImpexModal::Export { name, text } => rsx! {
                    ExportDialog { name, text, on_close: move |()| impex_modal.set(None) }
                },
            }
        }

        if (st.show_update_modal)() {
            if let Some(upd) = (st.available_update)() {
                UpdateAvailableModal {
                    st,
                    info: upd,
                }
            }
        }
    }
}

fn format_update_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[component]
fn UpdateAvailableModal(st: WorkbenchState, info: crate::core::UpdateInfo) -> Element {
    let mut show_update_modal = st.show_update_modal;
    let installing = (st.installing_update)();
    let progress = (st.update_progress)();
    let err_msg = (st.update_error)();
    let rel_name = info.release_name.trim().to_string();

    rsx! {
        ModalShell {
            title: format!("Update Available — PutMan v{}", info.latest_version),
            z_index: 2400,
            on_close: move |_| {
                if !(st.installing_update)() {
                    show_update_modal.set(false);
                }
            },
            div { class: "update-modal",
                div { class: "update-modal-head",
                    span { class: "update-version-pill", "Current: v{info.current_version} → New: v{info.latest_version}" }
                    if !rel_name.is_empty() {
                        span { class: "hint", "{rel_name}" }
                    }
                }
                if let Some(p) = &progress {
                    div { class: "update-progress-wrap",
                        div { class: "update-progress-meta",
                            span { "{p.message}" }
                            if matches!(p.stage, crate::core::UpdateStage::Downloading) {
                                if let (Some(pct), Some(total)) = (p.percent(), p.total_bytes) {
                                    span { class: "update-progress-pct",
                                        "{format_update_bytes(p.downloaded_bytes)} / {format_update_bytes(total)} ({pct}%)"
                                    }
                                } else if p.downloaded_bytes > 0 {
                                    span { class: "update-progress-pct",
                                        "{format_update_bytes(p.downloaded_bytes)}"
                                    }
                                }
                            } else if matches!(p.stage, crate::core::UpdateStage::Verifying) {
                                span { class: "update-progress-pct", "Verifying…" }
                            } else if matches!(p.stage, crate::core::UpdateStage::Installing) {
                                span { class: "update-progress-pct", "Installing…" }
                            }
                        }
                        div { class: "update-progress-track",
                            if matches!(p.stage, crate::core::UpdateStage::Downloading) {
                                if let Some(pct) = p.percent() {
                                    div {
                                        class: "update-progress-fill",
                                        style: "width: {pct}%;",
                                    }
                                } else {
                                    div { class: "update-progress-fill update-progress-indeterminate" }
                                }
                            } else {
                                div {
                                    class: "update-progress-fill update-progress-indeterminate",
                                    style: "width: 100%;",
                                }
                            }
                        }
                    }
                }
                if let Some(err) = &err_msg {
                    div { class: "update-error-box", "{err}" }
                }
                div { class: "kv-actions",
                    if !installing {
                        button {
                            class: "btn btn-send",
                            onclick: {
                                let info = info.clone();
                                move |_| st.start_update_install(info.clone())
                            },
                            if err_msg.is_some() {
                                "Retry Update"
                            } else {
                                "Download & Install"
                            }
                        }
                        button {
                            class: "btn btn-ghost",
                            onclick: {
                                let url = info.release_url.clone();
                                move |_| crate::core::open_browser_url(&url)
                            },
                            "Release Notes"
                        }
                        button {
                            class: "btn btn-ghost",
                            onclick: move |_| show_update_modal.set(false),
                            "Later"
                        }
                    } else {
                        span { class: "hint", "Please wait — PutMan will restart automatically when ready." }
                    }
                }
            }
        }
    }
}

#[component]
fn TrashRow(st: WorkbenchState, collection: Collection) -> Element {
    let id = collection.id;
    let mut confirming = use_signal(|| false);
    let n = collection.request_count();
    rsx! {
        div { class: "trash-row",
            span { class: "trash-name", title: "{collection.name}", "{collection.name}" }
            span { class: "hint", "{n} request" if n != 1 { "s" } }
            button {
                class: "btn btn-ghost",
                onclick: move |_| {
                    let mut st = st;
                    let (mut cols, mut tr) = ((st.collections)(), (st.trash)());
                    if restore_from_trash(&mut cols, &mut tr, id) {
                        st.collections.set(cols);
                        st.trash.set(tr);
                        st.persist();
                    }
                },
                "Restore"
            }
            button {
                class: "btn btn-ghost danger",
                title: "This cannot be undone",
                onclick: move |_| {
                    if !confirming() {
                        confirming.set(true);
                        return;
                    }
                    let mut st = st;
                    let mut tr = (st.trash)();
                    if purge_from_trash(&mut tr, id) {
                        st.trash.set(tr);
                        st.status_msg.set("permanently deleted".into());
                        st.persist();
                    }
                },
                onblur: move |_| confirming.set(false),
                if confirming() { "Click again to delete" } else { "Delete forever" }
            }
        }
    }
}

pub fn sorted_map_rows(map: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut rows: Vec<_> = map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows
}

pub fn rows_to_map(rows: Vec<(String, String)>) -> HashMap<String, String> {
    rows.into_iter().filter(|(k, _)| !k.is_empty()).collect()
}

/// Editable flat key/value map, used for globals.
#[component]
pub fn MapVarEditor(
    rows: Vec<(String, String)>,
    on_change: EventHandler<Vec<(String, String)>>,
) -> Element {
    let mut local_rows = use_signal(|| rows.clone());

    // Changed somewhere else, for example by a sync. Half-typed rows never reach the parent.
    use_effect(use_reactive!(|(rows,)| {
        let incoming: HashMap<String, String> = rows.iter().cloned().collect();
        if rows_to_map(local_rows.peek().clone()) != incoming {
            local_rows.set(rows.clone());
        }
    }));

    rsx! {
        table { class: "kv-table",
            thead { tr { th { "Key" } th { "Value" } th { "" } } }
            tbody {
                for (i, (key, val)) in local_rows().iter().enumerate() {
                    tr {
                        key: "{i}",
                        td {
                            input {
                                value: "{key}",
                                placeholder: "Key",
                                oninput: move |evt: Event<FormData>| {
                                    let mut next = local_rows();
                                    if let Some(r) = next.get_mut(i) {
                                        r.0 = evt.value();
                                    }
                                    local_rows.set(next.clone());
                                    on_change.call(next);
                                }
                            }
                        }
                        td {
                            input {
                                value: "{val}",
                                placeholder: "Value",
                                oninput: move |evt: Event<FormData>| {
                                    let mut next = local_rows();
                                    if let Some(r) = next.get_mut(i) {
                                        r.1 = evt.value();
                                    }
                                    local_rows.set(next.clone());
                                    on_change.call(next);
                                }
                            }
                        }
                        td {
                            button {
                                class: "btn btn-ghost",
                                onclick: move |_| {
                                    let mut next = local_rows();
                                    if i < next.len() {
                                        next.remove(i);
                                    }
                                    local_rows.set(next.clone());
                                    on_change.call(next);
                                },
                                super::super::icons::ActionIcon { name: "close", size: 13 }
                            }
                        }
                    }
                }
            }
        }
        div { class: "kv-actions",
            button {
                class: "btn btn-ghost",
                onclick: move |_| {
                    let mut next = local_rows();
                    next.push((String::new(), String::new()));
                    local_rows.set(next.clone());
                    on_change.call(next);
                },
                super::super::icons::ActionIcon { name: "add", size: 14 }
                span { "Add row" }
            }
        }
    }
}

/// Editable key/value rows for one collection's variables.
#[component]
pub fn ColVarEditor(
    collection_id: Uuid,
    rows: Vec<KeyValue>,
    sync_active: bool,
    mut collections: Signal<Vec<Collection>>,
    mut vars: Signal<VariableContext>,
) -> Element {
    let cid = collection_id;
    rsx! {
        table { class: "kv-table",
            thead { tr { th { "Key" } th { "Value" } th { "" } } }
            tbody {
                for (i, row) in rows.iter().enumerate() {
                    tr {
                        key: "{cid}-{i}",
                        td {
                            input {
                                value: "{row.key}",
                                oninput: move |evt: Event<FormData>| {
                                    let mut cols = collections();
                                    if let Some(col) = cols.iter_mut().find(|c| c.id == cid) {
                                        if let Some(r) = col.variables.get_mut(i) {
                                            r.key = evt.value();
                                        }
                                        if sync_active {
                                            let mut v = vars();
                                            v.collection = col.variables_map();
                                            vars.set(v);
                                        }
                                    }
                                    collections.set(cols);
                                }
                            }
                        }
                        td {
                            VarHoverInput {
                                class: "kv-var-input".to_string(),
                                value: row.value.clone(),
                                placeholder: "Value".to_string(),
                                input_id: format!("modal-col-var-{cid}-{i}"),
                                vars: vars(),
                                on_input: move |val: String| {
                                    let mut cols = collections();
                                    if let Some(col) = cols.iter_mut().find(|c| c.id == cid) {
                                        if let Some(r) = col.variables.get_mut(i) {
                                            r.value = val;
                                        }
                                        if sync_active {
                                            let mut v = vars();
                                            v.collection = col.variables_map();
                                            vars.set(v);
                                        }
                                    }
                                    collections.set(cols);
                                },
                                on_var_edit: move |_| {},
                            }
                        }
                        td {
                            button {
                                class: "btn btn-ghost",
                                onclick: move |_| {
                                    let mut cols = collections();
                                    if let Some(col) = cols.iter_mut().find(|c| c.id == cid) {
                                        if i < col.variables.len() {
                                            col.variables.remove(i);
                                        }
                                        if sync_active {
                                            let mut v = vars();
                                            v.collection = col.variables_map();
                                            vars.set(v);
                                        }
                                    }
                                    collections.set(cols);
                                },
                                super::super::icons::ActionIcon { name: "close", size: 13 }
                            }
                        }
                    }
                }
            }
        }
        div { class: "kv-actions",
            button {
                class: "btn btn-ghost",
                onclick: move |_| {
                    let mut cols = collections();
                    if let Some(col) = cols.iter_mut().find(|c| c.id == cid) {
                        col.variables.push(KeyValue::new("", ""));
                    }
                    collections.set(cols);
                },
                "Add row"
            }
        }
    }
}

#[component]
pub fn ExportDialog(name: String, text: String, on_close: EventHandler<()>) -> Element {
    let st = use_context::<WorkbenchState>();
    let (to_copy, to_save) = (text.clone(), text.clone());
    let file = format!("{}.json", name.replace(['/', '\\', ':'], "-"));
    let save = move |_| {
        let (file, text) = (file.clone(), to_save.clone());
        async move {
            let Some(target) = rfd::AsyncFileDialog::new().set_file_name(&file).save_file().await else { return };
            match target.write(text.as_bytes()).await {
                Ok(()) => st.notify(format!("Saved to {}", target.file_name()), ToastLevel::Success),
                Err(e) => st.notify(e.to_string(), ToastLevel::Error),
            }
        }
    };
    rsx! {
        ModalShell { title: format!("Export: {name}"), on_close,
            div { class: "modal-body",
                textarea { class: "impex-editor", readonly: true, aria_label: "Exported text", value: "{text}" }
            }
            div { class: "modal-actions",
                button {
                    class: "btn btn-ghost",
                    r#type: "button",
                    onclick: move |_| {
                        crate::ui::copy_to_clipboard(&to_copy);
                        st.notify("Copied".to_string(), ToastLevel::Success);
                    },
                    "Copy"
                }
                button { class: "btn btn-send", r#type: "button", onclick: save, "Save to file" }
            }
        }
    }
}
