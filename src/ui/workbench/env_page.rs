//! Page of one environment: its variables, with the shared value next to the user's own.

use dioxus::prelude::*;
use uuid::Uuid;

use super::cloud::switch_to_env;
use super::server_sync::active_workspace;
use super::state::WorkbenchState;
use super::var_edit::{delete_environment, edit_environment, target_collection};
use crate::core::cloud_sync::looks_like_secret_key;
use crate::core::{export_environment_json, EnvVar, Environment};
use crate::ui::icons::{env_tier, ActionIcon, EnvIconPicker};
use crate::ui::var_hover::VarHoverInput;
use crate::ui::{DismissBackdrop, ToastLevel};

/// Who sees the shared column of an environment.
#[derive(Clone, PartialEq)]
enum Sharing {
    /// The workspace, or this environment, never leaves the computer.
    OnlyHere,
    CanEdit(String),
    ViewOnly(String),
}

fn sharing(st: WorkbenchState, env: &Environment) -> Sharing {
    if env.name.trim().eq_ignore_ascii_case("Local") {
        return Sharing::OnlyHere;
    }
    if let Some(ws) = active_workspace(st) {
        // Signed out, the role is unknown; the server checks it on the next sync anyway.
        let known = st.server_account.read().is_some();
        return if known && !ws.role.can_edit() { Sharing::ViewOnly(ws.name) } else { Sharing::CanEdit(ws.name) };
    }
    let settings = st.app_settings.read();
    if settings.cloud_sync.enabled && !settings.cloud_sync.remote_url.trim().is_empty() {
        Sharing::CanEdit("the Git repository".into())
    } else {
        Sharing::OnlyHere
    }
}

/// Row `i`, added if it is the empty one at the end.
fn row_at(env: &mut Environment, i: usize) -> &mut EnvVar {
    if i >= env.values.len() {
        env.values.push(EnvVar::new("", ""));
    }
    let last = env.values.len() - 1;
    &mut env.values[i.min(last)]
}

#[component]
pub fn EnvironmentPage(st: WorkbenchState, id: Uuid) -> Element {
    rsx! {
        div { class: "item-page env-page",
            EnvEditor { st, id }
        }
    }
}

#[component]
pub fn EnvEditor(st: WorkbenchState, id: Uuid) -> Element {
    let mut filter = use_signal(String::new);
    let mut menu = use_signal(|| false);
    let mut confirm_delete = use_signal(|| false);
    // Row whose own value is being typed: it stays visible even while it equals the shared one.
    let mut typing = use_signal(|| None::<usize>);
    let envs = st.environments.read();
    let Some(env) = envs.iter().find(|e| e.id == id) else { return rsx! {} };

    let active = (st.active_env_id)() == Some(id);
    let share = sharing(st, env);
    let read_only = matches!(share, Sharing::ViewOnly(_));
    let shared = share != Sharing::OnlyHere;
    let col_id = target_collection(st);
    let pinned = col_id.is_some_and(|c| {
        st.collections.read().iter().any(|col| col.id == c && col.pinned_environment_id == Some(id))
    });
    let needle = filter().trim().to_lowercase();
    let rows: Vec<(usize, EnvVar)> = env
        .values
        .iter()
        .cloned()
        .enumerate()
        .filter(|(_, v)| needle.is_empty() || v.key.to_lowercase().contains(&needle))
        // The last row is empty: typing in it adds a variable.
        .chain((needle.is_empty() && !read_only).then(|| (env.values.len(), EnvVar::new("", ""))))
        .collect();
    let count = env.values.len();
    let vars = (st.vars)();

    let edit = move |f: Box<dyn FnOnce(&mut Environment)>| {
        let mut st = st;
        edit_environment(st, id, f);
        if *st.editing_collection_id.peek() == Some(id) {
            st.pin_page(Some(id));
        }
        st.persist();
    };

    rsx! {
        div { class: "item-page-head",
            EnvIconPicker {
                icon: env.icon.clone(),
                color: env.color.clone(),
                tier: env_tier(&env.name),
                on_select: move |(icon, color): (Option<String>, Option<String>)| edit(Box::new(move |e| {
                    e.icon = icon;
                    e.color = color;
                })),
            }
            input {
                class: "env-page-name",
                r#type: "text",
                value: "{env.name}",
                aria_label: "Environment name",
                placeholder: "Environment name",
                readonly: read_only,
                oninput: move |evt: Event<FormData>| edit(Box::new(move |e| e.name = evt.value())),
                onblur: move |_| {
                    let empty = st.environments.peek().iter().any(|e| e.id == id && e.name.trim().is_empty());
                    if empty {
                        edit(Box::new(|e| e.name = "New Environment".into()));
                    }
                },
            }
            button {
                class: if active { "btn btn-ghost env-active-btn on" } else { "btn btn-ghost env-active-btn" },
                aria_pressed: if active { "true" } else { "false" },
                title: if active { "Requests use this environment. Click to use none." } else { "Use this environment for requests" },
                onclick: move |_| switch_to_env(st, (!active).then_some(id)),
                ActionIcon { name: "check", size: 13 }
                if active { "Active" } else { "Set active" }
            }
            div { class: "history-more",
                button {
                    class: "btn-icon",
                    title: "More actions",
                    aria_label: "More actions",
                    onclick: move |_| menu.toggle(),
                    ActionIcon { name: "more", size: 15 }
                }
                if menu() {
                    DismissBackdrop { z_index: 900, on_dismiss: move |_| { menu.set(false); confirm_delete.set(false); } }
                    div { class: "context-menu history-menu env-page-menu",
                        if let Some(col_id) = col_id {
                            button {
                                class: "menu-item",
                                onclick: move |_| {
                                    menu.set(false);
                                    toggle_env_pin(st, col_id, id);
                                },
                                if pinned { "Unpin from collection" } else { "Pin to collection" }
                            }
                        }
                        button {
                            class: "menu-item",
                            onclick: move |_| {
                                menu.set(false);
                                let mut st = st;
                                let copy = st.environments.peek().iter().find(|e| e.id == id).cloned();
                                let Some(mut copy) = copy else { return };
                                copy.id = Uuid::new_v4();
                                copy.name = format!("{} Copy", copy.name);
                                let new_id = copy.id;
                                st.environments.write().push(copy);
                                st.persist();
                                super::open_environment(st, new_id);
                            },
                            "Duplicate"
                        }
                        button {
                            class: "menu-item",
                            onclick: move |_| {
                                menu.set(false);
                                let env = st.environments.peek().iter().find(|e| e.id == id).cloned();
                                if let Some(env) = env {
                                    export(st, env);
                                }
                            },
                            "Export"
                        }
                        button {
                            class: "menu-item danger",
                            onclick: move |_| {
                                if confirm_delete() {
                                    delete_environment(st, id);
                                } else {
                                    confirm_delete.set(true);
                                }
                            },
                            if confirm_delete() { "Click again to delete" } else { "Delete" }
                        }
                    }
                }
            }
        }
        div { class: "env-page-body",
            p { class: if read_only { "env-share-note view-only" } else { "env-share-note" },
                match share {
                    Sharing::OnlyHere => rsx! {
                        ActionIcon { name: "lock", size: 13 }
                        span { "This environment stays on this computer. Shared values are used by others once the workspace syncs." }
                    },
                    Sharing::CanEdit(ref name) => rsx! {
                        ActionIcon { name: "users", size: 13 }
                        span { "Shared values sync to {name}. Your own values stay on this computer and are used instead." }
                    },
                    Sharing::ViewOnly(ref name) => rsx! {
                        ActionIcon { name: "eye", size: 13 }
                        span { "You can view {name}. Only editors can change shared values; you can still set your own." }
                    },
                }
            }
            div { class: "env-page-tools",
                input {
                    class: "env-page-filter",
                    r#type: "text",
                    placeholder: "Filter variables",
                    aria_label: "Filter variables",
                    value: "{filter}",
                    oninput: move |evt: Event<FormData>| filter.set(evt.value()),
                }
                span { class: "hint", "{count} variable(s)" }
            }
            div { class: "builder-pane env-page-table",
                table { class: "kv-table",
                    thead {
                        tr {
                            th { class: "env-col-check", "" }
                            th { "Variable" }
                            th { "Your value" }
                            th {
                                "Shared value"
                                if read_only {
                                    span { class: "env-view-only", "View only" }
                                }
                            }
                            th { class: "env-col-actions", "" }
                        }
                    }
                    tbody {
                        for (i, row) in rows {
                            {
                                let is_new = i >= count;
                                let secret = looks_like_secret_key(&row.key);
                                let own = row.is_overridden();
                                let can_share = own && !read_only && !secret;
                                let own_text = if own || typing() == Some(i) { row.current_value.clone() } else { String::new() };
                                let own_hint = if row.initial_value.is_empty() { "Value".to_string() } else { row.initial_value.clone() };
                                rsx! {
                                    tr { key: "{id}-{i}", class: if row.enabled { "" } else { "env-row-off" },
                                        td { class: "env-col-check",
                                            if !is_new {
                                                input {
                                                    r#type: "checkbox",
                                                    checked: row.enabled,
                                                    aria_label: "Use {row.key}",
                                                    onchange: move |evt: Event<FormData>| {
                                                        let on = evt.checked();
                                                        edit(Box::new(move |e| row_at(e, i).enabled = on));
                                                    },
                                                }
                                            }
                                        }
                                        td {
                                            input {
                                                r#type: "text",
                                                value: "{row.key}",
                                                placeholder: "Add variable",
                                                aria_label: "Variable name",
                                                readonly: read_only && !is_new && !row.initial_value.is_empty(),
                                                oninput: move |evt: Event<FormData>| {
                                                    let key = evt.value();
                                                    edit(Box::new(move |e| row_at(e, i).key = key));
                                                },
                                            }
                                        }
                                        td {
                                            VarHoverInput {
                                                class: "kv-var-input".to_string(),
                                                value: own_text,
                                                placeholder: own_hint,
                                                input_id: format!("env-own-{id}-{i}"),
                                                vars: vars.clone(),
                                                on_input: move |val: String| {
                                                    if is_new && val.is_empty() {
                                                        return;
                                                    }
                                                    typing.set(Some(i));
                                                    // Empty means: use the shared value.
                                                    edit(Box::new(move |e| row_at(e, i).current_value = val));
                                                },
                                                on_var_edit: move |evt| super::var_edit::apply(st, evt),
                                            }
                                        }
                                        td {
                                            if secret {
                                                span { class: "env-secret-note", title: "Its name looks like a password or token, so it is never synced.", "Never shared" }
                                            } else if read_only {
                                                input { r#type: "text", readonly: true, value: "{row.initial_value}", placeholder: "Not shared", aria_label: "Shared value" }
                                            } else {
                                                VarHoverInput {
                                                    class: "kv-var-input".to_string(),
                                                    value: row.initial_value.clone(),
                                                    placeholder: "Not shared".to_string(),
                                                    input_id: format!("env-shared-{id}-{i}"),
                                                    vars: vars.clone(),
                                                    on_input: move |val: String| {
                                                        if is_new && val.is_empty() {
                                                            return;
                                                        }
                                                        edit(Box::new(move |e| {
                                                            let row = row_at(e, i);
                                                            // Someone without a value of their own follows the shared one.
                                                            if !row.is_overridden() {
                                                                row.current_value.clear();
                                                            }
                                                            row.initial_value = val;
                                                        }));
                                                    },
                                                    on_var_edit: move |evt| super::var_edit::apply(st, evt),
                                                }
                                            }
                                        }
                                        td { class: "env-col-actions",
                                            if can_share {
                                                button {
                                                    class: "btn-icon",
                                                    title: if shared { "Share your value with the workspace" } else { "Use your value as the shared value" },
                                                    aria_label: "Share value",
                                                    onclick: move |_| edit(Box::new(move |e| {
                                                        let row = row_at(e, i);
                                                        row.initial_value = std::mem::take(&mut row.current_value);
                                                    })),
                                                    ActionIcon { name: "users", size: 13 }
                                                }
                                            }
                                            if own && !row.initial_value.is_empty() {
                                                button {
                                                    class: "btn-icon",
                                                    title: "Go back to the shared value",
                                                    aria_label: "Reset to shared value",
                                                    onclick: move |_| edit(Box::new(move |e| row_at(e, i).current_value.clear())),
                                                    ActionIcon { name: "undo", size: 13 }
                                                }
                                            }
                                            if !is_new && (!read_only || row.initial_value.is_empty()) {
                                                button {
                                                    class: "btn-icon",
                                                    title: "Remove variable",
                                                    aria_label: "Remove variable",
                                                    onclick: move |_| edit(Box::new(move |e| {
                                                        if i < e.values.len() {
                                                            e.values.remove(i);
                                                        }
                                                    })),
                                                    ActionIcon { name: "delete", size: 13 }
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

/// A pinned environment becomes active when a request of that collection opens.
pub fn toggle_env_pin(mut st: WorkbenchState, collection: Uuid, env: Uuid) {
    st.collections.with_mut(|cols| {
        if let Some(col) = cols.iter_mut().find(|c| c.id == collection) {
            col.pinned_environment_id = if col.pinned_environment_id == Some(env) { None } else { Some(env) };
        }
    });
    st.persist();
}

fn export(st: WorkbenchState, env: Environment) {
    spawn(async move {
        let picked = rfd::FileDialog::new()
            .set_title("Export Environment")
            .set_file_name(format!("{}.postman_environment.json", env.name))
            .add_filter("JSON", &["json"])
            .save_file();
        let Some(path) = picked else { return };
        let saved = export_environment_json(&env).and_then(|json| std::fs::write(&path, json).map_err(|e| e.to_string()));
        match saved {
            Ok(()) => st.notify(format!("Exported {}", env.name), ToastLevel::Success),
            Err(e) => st.notify(format!("Could not export the environment: {e}"), ToastLevel::Error),
        }
    });
}
