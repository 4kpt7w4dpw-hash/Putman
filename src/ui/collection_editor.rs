use dioxus::prelude::*;
use uuid::Uuid;

use crate::core::{
    normalize_tag, AuthConfig, Collection, Environment, KeyValue, VariableContext, COLLECTION_STATUSES,
};
use crate::ui::collection_tools::CollectionTools;
use crate::ui::icons::ActionIcon;
use crate::ui::auth_editor::AuthEditor;
use crate::ui::request_builder::ScriptsEditor;
use crate::ui::var_hover::VarHoverInput;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectionEditorTab {
    Overview,
    Authorization,
    Scripts,
    Variables,
    Runs,
    Tools,
}

/// Last change shown under the title: when, and by whom.
#[derive(Clone, PartialEq)]
pub struct LastChange {
    pub at: String,
    pub author: String,
}

#[component]
pub fn CollectionEditor(
    collection: Collection,
    environments: Vec<Environment>,
    vars: VariableContext,
    /// Tags used by any collection, offered while typing a new one.
    known_tags: Vec<String>,
    last_change: Option<LastChange>,
    /// Just created: put the cursor in the title with the name selected.
    focus_name: Signal<Option<Uuid>>,
    /// Set from elsewhere to switch this page to a tab.
    open_tab: Signal<Option<(Uuid, CollectionEditorTab)>>,
    /// Content of the Runs tab.
    runs: Element,
    on_change: EventHandler<Collection>,
    on_run: EventHandler<()>,
    on_changelog: EventHandler<()>,
    on_open_docs: EventHandler<()>,
) -> Element {
    let mut tab = use_signal(|| CollectionEditorTab::Overview);
    let mut live_col = use_signal(|| collection.clone());
    if *live_col.peek() != collection {
        live_col.set(collection.clone());
    }

    let col_id = collection.id;
    use_effect(use_reactive!(|(col_id,)| {
        let mut open_tab = open_tab;
        if let Some((_, t)) = open_tab().filter(|(id, _)| *id == col_id) {
            tab.set(t);
            open_tab.set(None);
        }
    }));
    let title_id = format!("col-title-{col_id}");
    let requests = collection.request_count();
    let requests = format!("{requests} request{}", if requests == 1 { "" } else { "s" });
    let variables = collection.variables.iter().filter(|v| !v.key.is_empty()).count();
    let tabs = [
        ("Overview", CollectionEditorTab::Overview, String::new()),
        ("Authorization", CollectionEditorTab::Authorization, String::new()),
        ("Scripts", CollectionEditorTab::Scripts, String::new()),
        ("Variables", CollectionEditorTab::Variables, if variables > 0 { variables.to_string() } else { String::new() }),
        ("Runs", CollectionEditorTab::Runs, String::new()),
        ("Tools", CollectionEditorTab::Tools, String::new()),
    ];

    rsx! {
        div { class: "collection-editor-pane item-page",
            div { class: "item-page-head",
                super::icons::CollectionIconPicker {
                    icon: collection.icon.clone(),
                    color: collection.color.clone(),
                    on_select: move |(new_icon, new_color): (Option<String>, Option<String>)| {
                        let mut c = live_col.peek().clone();
                        c.icon = new_icon;
                        c.color = new_color;
                        live_col.set(c.clone());
                        on_change.call(c);
                    },
                }
                span { class: "item-page-name", title: "{collection.name}", "{collection.name}" }
                button {
                    class: "btn btn-ghost",
                    title: "Run every request in this collection",
                    onclick: move |_| on_run.call(()),
                    ActionIcon { name: "play", size: 13 }
                    "Run"
                }
            }
            div { class: "builder-tabs item-page-tabs", role: "tablist",
                for (label, t, count) in tabs {
                    button {
                        key: "{label}",
                        role: "tab",
                        aria_selected: if tab() == t { "true" } else { "false" },
                        class: if tab() == t { "builder-tab active" } else { "builder-tab" },
                        onclick: move |_| tab.set(t),
                        "{label}"
                        if !count.is_empty() {
                            span { class: "builder-tab-count", "{count}" }
                        }
                    }
                }
            }

            div { class: "col-editor-body",
                match tab() {
                    CollectionEditorTab::Overview => rsx! {
                        div { class: "col-overview",
                            input {
                                id: "{title_id}",
                                class: "col-title",
                                value: "{collection.name}",
                                placeholder: "Collection name",
                                aria_label: "Collection name",
                                onmounted: {
                                    let title_id = title_id.clone();
                                    move |_| {
                                        let mut focus_name = focus_name;
                                        if *focus_name.peek() == Some(col_id) {
                                            focus_name.set(None);
                                            document::eval(&format!(
                                                "setTimeout(() => {{ const e = document.getElementById('{title_id}'); e?.focus(); e?.select(); }}, 60);"
                                            ));
                                        }
                                    }
                                },
                                oninput: move |evt: Event<FormData>| {
                                    let mut c = live_col.peek().clone();
                                    c.name = evt.value();
                                    live_col.set(c.clone());
                                    on_change.call(c);
                                },
                                // A collection always has a name.
                                onblur: move |_| {
                                    let mut c = live_col.peek().clone();
                                    if c.name.trim().is_empty() {
                                        c.name = "New Collection".into();
                                        live_col.set(c.clone());
                                        on_change.call(c);
                                    }
                                },
                                onkeydown: move |evt| {
                                    if evt.key() == Key::Enter {
                                        document::eval("document.querySelector('.col-description')?.click()");
                                    }
                                },
                            }
                            div { class: "col-meta",
                                span { "{requests}" }
                                if let Some(last) = last_change.clone() {
                                    button {
                                        class: "col-meta-time",
                                        title: "Open the changelog",
                                        onclick: move |_| on_changelog.call(()),
                                        ActionIcon { name: "history", size: 13 }
                                        "{last.at}"
                                    }
                                    span { "{last.author}" }
                                }
                            }
                            TagRow {
                                key: "tags-{col_id}",
                                status: collection.status.clone(),
                                tags: collection.tags.clone(),
                                known_tags,
                                on_change: move |(status, tags): (String, Vec<String>)| {
                                    let mut c = live_col.peek().clone();
                                    c.status = status;
                                    c.tags = tags;
                                    live_col.set(c.clone());
                                    on_change.call(c);
                                },
                            }
                            super::description_editor::DescriptionEditor {
                                key: "{collection.id}",
                                id: "collection-{collection.id}",
                                value: collection.description.clone(),
                                placeholder: "Help people understand your collection by adding a description.",
                                on_change: move |desc: String| {
                                    let mut c = live_col.peek().clone();
                                    c.description = desc;
                                    live_col.set(c.clone());
                                    on_change.call(c);
                                }
                            }
                            button { class: "link-btn col-docs-link", onclick: move |_| on_open_docs.call(()),
                                "View complete documentation"
                                ActionIcon { name: "chevron-right", size: 13 }
                            }
                        }
                    },
                    CollectionEditorTab::Runs => runs,
                    CollectionEditorTab::Tools => rsx! {
                        CollectionTools { collection: collection.clone(), environments: environments.clone(), on_change }
                    },
                    CollectionEditorTab::Authorization => rsx! {
                        div { class: "col-editor-section builder-pane",
                            p { class: "hint",
                                "Used by every request in this collection whose authorization is set to Inherit auth from parent."
                            }
                            div { class: "col-auth-wrapper",
                                AuthEditor {
                                    auth: collection.auth.clone(),
                                    ancestor_origin: None,
                                    vars: Some(vars.clone()),
                                    on_edit_parent_auth: move |_| {},
                                    on_change: move |new_auth: AuthConfig| {
                                        let mut c = live_col.peek().clone();
                                        c.auth = new_auth;
                                        live_col.set(c.clone());
                                        on_change.call(c);
                                    }
                                }
                            }
                        }
                    },
                    CollectionEditorTab::Scripts => rsx! {
                        div { class: "col-editor-section builder-pane",
                            p { class: "hint",
                                "These scripts run before and after every request in this collection."
                            }
                            ScriptsEditor {
                                pre: collection.pre_request_script.clone(),
                                test: collection.test_script.clone(),
                                vars: vars.clone(),
                                on_change: move |(pre, test): (String, String)| {
                                    let mut c = live_col.peek().clone();
                                    c.pre_request_script = pre;
                                    c.test_script = test;
                                    live_col.set(c.clone());
                                    on_change.call(c);
                                }
                            }
                        }
                    },
                    CollectionEditorTab::Variables => rsx! {
                        div { class: "col-editor-section builder-pane",
                            p { class: "hint",
                                "Requests in this collection can use these as {{{{variable}}}}. Values are shared when the workspace syncs, so keep passwords and tokens in the Vault."
                            }
                            table { class: "kv-table",
                                thead {
                                    tr {
                                        th { "Variable" }
                                        th { "Value" }
                                        th { "Current value" }
                                        th { style: "width: 36px;", "" }
                                    }
                                }
                                tbody {
                                    // The last row is empty: typing in it adds a variable.
                                    for (i, row) in collection.variables.iter().cloned().chain([KeyValue::default()]).enumerate() {
                                        {
                                            let k = row.key.clone();
                                            let v = row.value.clone();
                                            rsx! {
                                                tr { key: "{col_id}-var-{i}",
                                                    td {
                                                        input {
                                                            r#type: "text",
                                                            value: "{k}",
                                                            placeholder: "Add variable",
                                                            oninput: move |evt: Event<FormData>| {
                                                                let mut c = live_col.peek().clone();
                                                                variable_at(&mut c, i).key = evt.value();
                                                                live_col.set(c.clone());
                                                                on_change.call(c);
                                                            }
                                                        }
                                                    }
                                                    td {
                                                        VarHoverInput {
                                                            class: "kv-var-input".to_string(),
                                                            value: v.clone(),
                                                            placeholder: "Value".to_string(),
                                                            input_id: format!("col-var-{col_id}-{i}"),
                                                            vars: vars.clone(),
                                                            on_input: move |val: String| {
                                                                let mut c = live_col.peek().clone();
                                                                if i == c.variables.len() && val.is_empty() {
                                                                    return;
                                                                }
                                                                variable_at(&mut c, i).value = val;
                                                                live_col.set(c.clone());
                                                                on_change.call(c);
                                                            },
                                                            on_var_edit: move |_| {},
                                                        }
                                                    }
                                                    td {
                                                        input {
                                                            r#type: "text",
                                                            value: "{vars.collection.get(&k).cloned().unwrap_or_else(|| v.clone())}",
                                                            readonly: true,
                                                            tabindex: "-1",
                                                            title: "The value requests use now. A script can change it."
                                                        }
                                                    }
                                                    td {
                                                        if i < collection.variables.len() {
                                                        button {
                                                            class: "btn-icon",
                                                            title: "Remove variable",
                                                            onclick: move |_| {
                                                                let mut c = live_col.peek().clone();
                                                                if i < c.variables.len() {
                                                                    c.variables.remove(i);
                                                                }
                                                                live_col.set(c.clone());
                                                                on_change.call(c);
                                                            },
                                                            super::icons::ActionIcon { name: "delete", size: 13 }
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
                }
            }
        }
    }
}

/// Row `i` of the variables table, added if it is the empty one at the end.
fn variable_at(c: &mut Collection, i: usize) -> &mut KeyValue {
    if i >= c.variables.len() {
        c.variables.push(KeyValue { enabled: true, ..Default::default() });
    }
    let last = c.variables.len() - 1;
    &mut c.variables[i.min(last)]
}

fn status_tone(status: &str) -> &'static str {
    match status {
        "in-development" => "tone-blue",
        "in-review" => "tone-amber",
        "ready-to-use" => "tone-green",
        "deprecated" => "tone-red",
        _ => "tone-gray",
    }
}

/// Status and tags with one box to find or create either.
#[component]
fn TagRow(
    status: String,
    tags: Vec<String>,
    known_tags: Vec<String>,
    on_change: EventHandler<(String, Vec<String>)>,
) -> Element {
    let mut open = use_signal(|| false);
    let mut query = use_signal(String::new);
    let typed = normalize_tag(&query());
    let mut statuses: Vec<String> = COLLECTION_STATUSES.iter().map(|s| s.to_string()).collect();
    if !status.is_empty() && !statuses.contains(&status) {
        statuses.push(status.clone());
    }
    let is_new_status = !typed.is_empty() && !statuses.contains(&typed);
    statuses.retain(|s| s.contains(&typed));
    let mut found = known_tags.clone();
    found.extend(tags.iter().filter(|t| !known_tags.contains(t)).cloned());
    found.sort();
    let is_new_tag = !typed.is_empty() && !found.contains(&typed);
    found.retain(|t| t.contains(&typed));
    let toggled = |tag: &str| {
        let mut next = tags.clone();
        match next.iter().position(|t| t == tag) {
            Some(i) => {
                next.remove(i);
            }
            None => next.push(tag.to_string()),
        }
        (status.clone(), next)
    };
    // Enter takes the exact match, else creates the tag.
    let on_enter = (!typed.is_empty()).then(|| {
        if COLLECTION_STATUSES.contains(&typed.as_str()) {
            (typed.clone(), tags.clone())
        } else {
            toggled(&typed)
        }
    });

    rsx! {
        div { class: "tag-row",
            if !status.is_empty() {
                span { class: "tag-pill status {status_tone(&status)}", "{status}" }
            }
            for tag in tags.iter() {
                span { key: "{tag}", class: "tag-pill", "{tag}" }
            }
            div { class: "tag-add",
                button {
                    class: if status.is_empty() && tags.is_empty() { "tag-open empty" } else { "tag-open" },
                    title: "Select status or tags",
                    aria_label: "Select status or tags",
                    aria_haspopup: "true",
                    aria_expanded: if open() { "true" } else { "false" },
                    onclick: move |_| {
                        query.set(String::new());
                        open.set(!open());
                    },
                    if status.is_empty() && tags.is_empty() {
                        "Select status or other tags"
                    } else {
                        ActionIcon { name: "add", size: 13 }
                    }
                }
                if open() {
                    div { class: "tag-backdrop", onclick: move |_| open.set(false) }
                    div {
                        class: "tag-menu",
                        onkeydown: move |evt| {
                            match evt.key() {
                                Key::Escape => {
                                    evt.stop_propagation();
                                    open.set(false);
                                }
                                Key::Enter => {
                                    if let Some(next) = on_enter.clone() {
                                        evt.prevent_default();
                                        on_change.call(next);
                                        query.set(String::new());
                                    }
                                }
                                _ => {}
                            }
                        },
                        input {
                            class: "input-text",
                            placeholder: "Find or create a tag",
                            aria_label: "Find or create a tag",
                            value: "{query}",
                            onmounted: move |evt| async move { let _ = evt.set_focus(true).await; },
                            oninput: move |evt| query.set(evt.value()),
                        }
                        div { class: "tag-options",
                            if !statuses.is_empty() {
                                div { class: "tag-group", "Status" }
                            }
                            for s in statuses {
                                button {
                                    key: "s-{s}",
                                    class: "menu-item",
                                    role: "menuitemcheckbox",
                                    aria_checked: if s == status { "true" } else { "false" },
                                    onclick: {
                                        let next = (if s == status { String::new() } else { s.clone() }, tags.clone());
                                        move |_| on_change.call(next.clone())
                                    },
                                    span { class: "tag-pill status {status_tone(&s)}", "{s}" }
                                    if s == status {
                                        ActionIcon { name: "check", size: 13 }
                                    }
                                }
                            }
                            if !found.is_empty() {
                                div { class: "tag-group", "Tags" }
                            }
                            for t in found {
                                button {
                                    key: "t-{t}",
                                    class: "menu-item",
                                    role: "menuitemcheckbox",
                                    aria_checked: if tags.contains(&t) { "true" } else { "false" },
                                    onclick: {
                                        let next = toggled(&t);
                                        move |_| on_change.call(next.clone())
                                    },
                                    span { "{t}" }
                                    if tags.contains(&t) {
                                        ActionIcon { name: "check", size: 13 }
                                    }
                                }
                            }
                            if is_new_tag {
                                button {
                                    class: "menu-item",
                                    onclick: {
                                        let next = toggled(&typed);
                                        move |_| {
                                            on_change.call(next.clone());
                                            query.set(String::new());
                                        }
                                    },
                                    ActionIcon { name: "add", size: 13 }
                                    span { "Create tag “{typed}”" }
                                }
                            }
                            if is_new_status && is_new_tag {
                                button {
                                    class: "menu-item",
                                    onclick: {
                                        let next = (typed.clone(), tags.clone());
                                        move |_| {
                                            on_change.call(next.clone());
                                            query.set(String::new());
                                        }
                                    },
                                    ActionIcon { name: "add", size: 13 }
                                    span { "Create custom status “{typed}”" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
