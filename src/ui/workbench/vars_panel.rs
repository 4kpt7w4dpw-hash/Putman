//! Right sidebar panel: the variables a request uses, and everything else in reach.

use std::collections::HashMap;

use dioxus::prelude::*;

use super::nav_history::{current_page, NavEntry};
use super::state::WorkbenchState;
use super::var_edit::{new_environment, target_collection};
use crate::core::{variables_in_request, VarHoverInfo, VarResolveScope};
use crate::ui::icons::ActionIcon;
use crate::ui::var_hover::VarEditEvent;

fn sorted(map: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut rows: Vec<_> = map.iter().filter(|(k, _)| !k.is_empty()).map(|(k, v)| (k.clone(), v.clone())).collect();
    rows.sort();
    rows
}

#[component]
pub fn ScopeBadge(scope: VarResolveScope) -> Element {
    let label = scope.label();
    rsx! { span { class: "scope-badge scope-{label}", title: "{label}", "{scope.letter()}" } }
}

#[component]
pub fn VariablesPanel(st: WorkbenchState) -> Element {
    let mut filter = use_signal(String::new);
    let needle = filter().trim().to_lowercase();
    let matches = |name: &str| needle.is_empty() || name.to_lowercase().contains(&needle);

    let draft = (st.draft)();
    let on_request = matches!(current_page(st), NavEntry::Request(_));
    let cache = st.compute_request_env_cache(draft.id);
    let inherited = cache.inherited_auth.clone().filter(|_| draft.auth.auth_type == crate::core::AuthType::Inherit);
    let vars = cache.apply(&draft).0;
    let used: Vec<VarHoverInfo> = if on_request {
        variables_in_request(&draft, inherited.as_ref()).iter().map(|raw| vars.inspect_var(raw)).collect()
    } else {
        Vec::new()
    };
    let missing = used.iter().filter(|i| i.is_unresolved()).count();

    let env = (st.active_env_id)();
    let env_name = env.and_then(|id| st.environments.read().iter().find(|e| e.id == id).map(|e| e.name.clone()));
    let col = target_collection(st);
    let col_name = col.and_then(|id| st.collections.read().iter().find(|c| c.id == id).map(|c| c.name.clone()));
    let sections = [
        (VarResolveScope::Environment, env_name.clone(), sorted(&vars.environment)),
        (VarResolveScope::Collection, col_name, sorted(&vars.collection)),
        (VarResolveScope::Global, Some("Globals".to_string()), sorted(&vars.global)),
    ];

    rsx! {
        div { class: "right-panel-body vars-panel",
            input {
                class: "vars-panel-filter",
                r#type: "text",
                placeholder: "Filter variables",
                aria_label: "Filter variables",
                value: "{filter}",
                oninput: move |evt: Event<FormData>| filter.set(evt.value()),
            }
            if on_request {
                h4 { class: "right-doc-sub",
                    "Variables in request"
                    if missing > 0 {
                        span { class: "vars-missing", "{missing} without a value" }
                    }
                }
                if used.is_empty() {
                    p { class: "hint", "This request uses no variables. Type {{{{ in any field to add one." }
                }
                for info in used.into_iter().filter(|i| matches(&i.name)) {
                    UsedVariable { key: "{info.raw}", st, info: info.clone(), has_env: env.is_some() }
                }
            }
            h4 { class: "right-doc-sub", "All variables" }
            if env.is_none() {
                p { class: "hint", "No environment is active. "
                    button { class: "link-btn", onclick: move |_| { let mut st = st; st.env_menu_open.set(true); }, "Select" }
                    " or "
                    button {
                        class: "link-btn",
                        onclick: move |_| super::cloud::switch_to_env(st, Some(new_environment(st))),
                        "create one"
                    }
                }
            }
            for (scope, name, rows) in sections {
                if let Some(name) = name {
                    div { key: "{scope.label()}", class: "vars-scope",
                        div { class: "vars-scope-head",
                            ScopeBadge { scope }
                            span { class: "vars-scope-name", "{name}" }
                            button {
                                class: "btn-icon",
                                title: "Open and edit",
                                aria_label: "Open {name}",
                                onclick: move |_| open_scope(st, scope),
                                ActionIcon { name: "edit", size: 13 }
                            }
                        }
                        if rows.is_empty() {
                            p { class: "hint", "No variables" }
                        }
                        for (key, value) in rows.into_iter().filter(|(k, _)| matches(k)) {
                            {
                                // A value from a closer scope wins over this one.
                                let winner = vars.inspect_var(&key).scope;
                                let hidden = winner != scope;
                                let copy = value.clone();
                                let title = if hidden { format!("Not used: the {} value wins", winner.label()) } else { value.clone() };
                                rsx! {
                                    div { key: "{key}", class: if hidden { "vars-row overridden" } else { "vars-row" }, title: "{title}",
                                        span { class: "vars-row-name", "{key}" }
                                        span { class: if value.is_empty() { "vars-row-value empty" } else { "vars-row-value" },
                                            if value.is_empty() { "Empty" } else { "{value}" }
                                        }
                                        button {
                                            class: "btn-icon",
                                            title: "Copy value",
                                            aria_label: "Copy value of {key}",
                                            onclick: move |_| crate::ui::copy_to_clipboard(&copy),
                                            ActionIcon { name: "copy", size: 13 }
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

fn open_scope(mut st: WorkbenchState, scope: VarResolveScope) {
    match scope {
        VarResolveScope::Environment => {
            if let Some(id) = *st.active_env_id.peek() {
                super::open_environment(st, id);
            }
        }
        VarResolveScope::Collection => {
            if let Some(id) = target_collection(st) {
                st.hide_stage_pages();
                st.collection_tab.set(Some((id, crate::ui::CollectionEditorTab::Variables)));
                st.editing_collection_id.set(Some(id));
            }
        }
        _ => {
            st.hide_stage_pages();
            st.vars_active_tab.set(if scope == VarResolveScope::Vault { super::modals::VAULT_TAB } else { 1 });
            st.vars_tab_open.set(true);
            st.show_vars.set(true);
        }
    }
}

/// One variable of the request. Its value can be changed here; a missing one can be added.
#[component]
fn UsedVariable(st: WorkbenchState, info: VarHoverInfo, has_env: bool) -> Element {
    let mut draft = use_signal(|| None::<String>);
    let mut adding = use_signal(|| false);
    let missing = info.is_unresolved();
    let fixed = info.scope == VarResolveScope::Dynamic;
    let secret = info.scope == VarResolveScope::Vault || info.raw.starts_with("vault:");
    let shown = draft().unwrap_or_else(|| if fixed { String::new() } else { info.value.clone() });
    let name = info.name.clone();
    let scopes: &'static [(VarResolveScope, &'static str)] = if secret {
        &[(VarResolveScope::Vault, "Vault")]
    } else if has_env {
        &[(VarResolveScope::Environment, "Environment"), (VarResolveScope::Collection, "Collection"), (VarResolveScope::Global, "Globals")]
    } else {
        &[(VarResolveScope::Collection, "Collection"), (VarResolveScope::Global, "Globals")]
    };

    let commit = {
        let info = info.clone();
        move || {
            let mut draft = draft;
            let Some(value) = draft.peek().clone().filter(|v| *v != info.value) else { return };
            if missing || fixed {
                return;
            }
            super::var_edit::apply(st, VarEditEvent::Save { name: info.name.clone(), raw: info.raw.clone(), scope: info.scope, value });
            draft.set(None);
        }
    };
    let commit_key = commit.clone();
    let commit_blur = commit;

    rsx! {
        div { class: if missing { "used-var missing" } else { "used-var" },
            div { class: "used-var-head",
                ScopeBadge { scope: info.scope }
                span { class: "used-var-name", title: "{info.raw}", "{name}" }
                span { class: "hint", if missing { "No value" } else if !fixed && info.value.is_empty() { "Empty value" } else { "{info.scope.label()}" } }
            }
            if fixed {
                p { class: "hint", "Generated again on every send, for example {info.value}" }
            } else {
                input {
                    r#type: if secret { "password" } else { "text" },
                    value: "{shown}",
                    placeholder: "Enter value",
                    aria_label: "Value of {name}",
                    oninput: move |evt: Event<FormData>| draft.set(Some(evt.value())),
                    onkeydown: move |evt| {
                        if evt.key() == Key::Enter {
                            if missing { adding.set(true) } else { commit_key() }
                        } else if evt.key() == Key::Escape {
                            draft.set(None);
                        }
                    },
                    onblur: move |_| commit_blur(),
                }
                if missing && (adding() || draft().is_some_and(|d| !d.is_empty())) {
                    div { class: "used-var-add",
                        span { class: "hint", "Add to" }
                        for &(scope, label) in scopes {
                            button {
                                key: "{label}",
                                class: "btn btn-ghost",
                                onclick: {
                                    let name = name.clone();
                                    move |_| {
                                        let value = draft.peek().clone().unwrap_or_default();
                                        super::var_edit::apply(st, VarEditEvent::Create { name: name.clone(), scope, value });
                                        draft.set(None);
                                        adding.set(false);
                                    }
                                },
                                "{label}"
                            }
                        }
                    }
                }
            }
        }
    }
}
