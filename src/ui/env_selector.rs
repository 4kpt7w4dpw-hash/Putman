use dioxus::prelude::*;
use uuid::Uuid;

use super::icons::{env_tier, ActionIcon, EnvIcon};
use super::DismissBackdrop;
use crate::core::Environment;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EnvMenuAction {
    /// Use an environment, or none.
    Select(Option<Uuid>),
    /// Pin to the active collection, or take the pin off.
    TogglePin(Uuid),
    Open(Uuid),
    New,
    Compare,
    Sync(Uuid),
    /// Show the variables panel.
    Variables,
}

fn has_color(color: &Option<String>) -> Option<&str> {
    color.as_deref().filter(|c| !c.trim().is_empty())
}

#[component]
pub fn EnvSelector(
    environments: Vec<Environment>,
    active_id: Option<Uuid>,
    /// Name of the collection pins apply to, and its pinned environment.
    collection: Option<(String, Option<Uuid>)>,
    menu_open: Signal<bool>,
    variables_open: bool,
    /// The workspace is connected to a remote.
    can_sync: bool,
    on_action: EventHandler<EnvMenuAction>,
) -> Element {
    let mut menu_open = menu_open;
    let mut search = use_signal(String::new);

    let active = environments.iter().find(|e| Some(e.id) == active_id);
    let name = active.map_or("No environment".to_string(), |e| e.name.clone());
    let tier = active.map_or("local", |e| env_tier(&e.name));
    let trigger_style = active
        .and_then(|e| has_color(&e.color))
        .map(|c| format!("background: {c}38; border-color: {c}99;"))
        .unwrap_or_default();
    let needle = search().trim().to_lowercase();
    let pinned = collection.as_ref().and_then(|(_, pin)| *pin);
    let col_name = collection.as_ref().map(|(n, _)| n.clone());
    // The pinned one leads the list.
    let mut listed: Vec<&Environment> =
        environments.iter().filter(|e| needle.is_empty() || e.name.to_lowercase().contains(&needle)).collect();
    listed.sort_by_key(|e| Some(e.id) != pinned);
    let first = listed.first().map(|e| e.id);

    let act = move |action: EnvMenuAction| {
        menu_open.set(false);
        search.set(String::new());
        on_action.call(action);
    };

    rsx! {
        div { class: "env-selector-wrap env-tier-{tier}",
            if menu_open() {
                DismissBackdrop {
                    z_index: 900,
                    on_dismiss: move |_| {
                        menu_open.set(false);
                        search.set(String::new());
                    },
                }
            }
            button {
                class: "env-select-trigger",
                style: "{trigger_style}",
                title: "Environment: {name}",
                aria_haspopup: "menu",
                aria_expanded: if menu_open() { "true" } else { "false" },
                onclick: move |_| menu_open.set(!menu_open()),
                if let Some(env) = active {
                    EnvIcon { icon: env.icon.clone(), color: env.color.clone(), tier, size: 15 }
                }
                span { class: "env-select-label", "{name}" }
                ActionIcon { name: "chevron-down", size: 13, class: "env-select-caret".to_string() }
            }
            button {
                class: if variables_open { "btn-icon btn-icon-active env-action-icon" } else { "btn-icon env-action-icon" },
                title: "Variables in request",
                aria_label: "Variables in request",
                aria_pressed: if variables_open { "true" } else { "false" },
                onclick: move |_| on_action.call(EnvMenuAction::Variables),
                ActionIcon { name: "variable", size: 14 }
            }

            if menu_open() {
                div { class: "env-menu env-menu-v12", role: "menu",
                    div { class: "env-menu-search",
                        input {
                            r#type: "text",
                            placeholder: "Search",
                            aria_label: "Search environments",
                            value: "{search}",
                            onmounted: move |_| {
                                document::eval("setTimeout(() => document.querySelector('.env-menu-search input')?.focus(), 30);");
                            },
                            oninput: move |evt: Event<FormData>| search.set(evt.value()),
                            onkeydown: {
                                let mut act = act;
                                move |evt: Event<KeyboardData>| match evt.key() {
                                    Key::Escape => {
                                        evt.stop_propagation();
                                        menu_open.set(false);
                                    }
                                    Key::Enter => {
                                        if let Some(id) = first {
                                            act(EnvMenuAction::Select(Some(id)));
                                        }
                                    }
                                    _ => {}
                                }
                            },
                        }
                        button {
                            class: "btn-icon",
                            title: "New environment",
                            aria_label: "New environment",
                            onclick: { let mut act = act; move |_| act(EnvMenuAction::New) },
                            ActionIcon { name: "add", size: 15 }
                        }
                    }
                    div { class: "env-menu-list",
                        if needle.is_empty() {
                            button {
                                class: if active_id.is_none() { "env-option none active" } else { "env-option none" },
                                role: "menuitemradio",
                                aria_checked: if active_id.is_none() { "true" } else { "false" },
                                onclick: { let mut act = act; move |_| act(EnvMenuAction::Select(None)) },
                                span { class: "env-option-check", if active_id.is_none() { ActionIcon { name: "check", size: 13 } } }
                                span { class: "env-option-name", "No environment" }
                            }
                        } else if listed.is_empty() {
                            p { class: "hint", "No environment matches." }
                        }
                        for env in listed {
                            {
                                let id = env.id;
                                let on = active_id == Some(id);
                                let is_pinned = pinned == Some(id);
                                let pin_title = match (&col_name, is_pinned) {
                                    (Some(c), true) => format!("Unpin from {c}"),
                                    (Some(c), false) => format!("Pin to {c}: it becomes active when you open that collection"),
                                    (None, _) => String::new(),
                                };
                                let style = has_color(&env.color).map(|c| format!("box-shadow: inset 3px 0 0 {c};")).unwrap_or_default();
                                rsx! {
                                    div { key: "{id}", class: if on { "env-option active" } else { "env-option" }, style: "{style}",
                                        button {
                                            class: "env-option-main",
                                            role: "menuitemradio",
                                            aria_checked: if on { "true" } else { "false" },
                                            title: "Use {env.name}",
                                            onclick: { let mut act = act; move |_| act(EnvMenuAction::Select(Some(id))) },
                                            span { class: "env-option-check", if on { ActionIcon { name: "check", size: 13 } } }
                                            EnvIcon { icon: env.icon.clone(), color: env.color.clone(), tier: env_tier(&env.name), size: 14 }
                                            span { class: "env-option-name", "{env.name}" }
                                        }
                                        button {
                                            class: "btn-icon env-option-tool",
                                            title: "Edit variables",
                                            aria_label: "Edit {env.name}",
                                            onclick: { let mut act = act; move |_| act(EnvMenuAction::Open(id)) },
                                            ActionIcon { name: "edit", size: 13 }
                                        }
                                        if col_name.is_some() {
                                            button {
                                                class: if is_pinned { "btn-icon env-option-tool pinned" } else { "btn-icon env-option-tool" },
                                                title: "{pin_title}",
                                                aria_label: "{pin_title}",
                                                aria_pressed: if is_pinned { "true" } else { "false" },
                                                // Stays open, so the new order is visible.
                                                onclick: move |_| on_action.call(EnvMenuAction::TogglePin(id)),
                                                ActionIcon { name: "pin", size: 13 }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    div { class: "env-menu-foot",
                        button { class: "menu-item", onclick: { let mut act = act; move |_| act(EnvMenuAction::Compare) }, "Compare environments" }
                        if let Some(env) = active.filter(|e| can_sync && !e.name.trim().eq_ignore_ascii_case("Local")) {
                            {
                                let id = env.id;
                                rsx! {
                                    button { class: "menu-item", onclick: { let mut act = act; move |_| act(EnvMenuAction::Sync(id)) }, "Sync {env.name}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
