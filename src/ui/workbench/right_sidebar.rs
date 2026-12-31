//! Right sidebar: an icon strip plus one open panel (documentation, code snippet, request info).

use dioxus::prelude::*;

use crate::core::{
    ancestor_ids_for_request, find_request_across, generate_snippet_resolved, snippet_languages,
};
use crate::ui::icons::ActionIcon;
use crate::ui::workbench::changelog_panel::ChangelogPanel;
use crate::ui::workbench::state::WorkbenchState;
use crate::ui::workbench::vars_panel::VariablesPanel;
use crate::ui::{SelectMenu, SelectOption};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightPanel {
    Docs,
    Code,
    Info,
    Changelog,
    Variables,
    Comments,
    Agent,
}

impl RightPanel {
    const REQUEST: [Self; 6] = [Self::Docs, Self::Code, Self::Variables, Self::Comments, Self::Agent, Self::Info];
    const COLLECTION: [Self; 4] = [Self::Changelog, Self::Comments, Self::Agent, Self::Info];

    fn title(self) -> &'static str {
        match self {
            Self::Docs => "Documentation",
            Self::Code => "Code snippet",
            Self::Info => "Details",
            Self::Changelog => "Changelog",
            Self::Variables => "Variables",
            Self::Comments => "Comments",
            Self::Agent => "Agent Mode",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Docs => "book",
            Self::Code => "code-xml",
            Self::Info => "info",
            Self::Changelog => "history",
            Self::Variables => "variable",
            Self::Comments => "comment",
            Self::Agent => "sparkles",
        }
    }
}

#[component]
pub fn RightSidebar(st: WorkbenchState) -> Element {
    let mut right_panel = st.right_panel;
    let page = match super::nav_history::current_page(st) {
        super::nav_history::NavEntry::Collection(id) => Some(id),
        _ => None,
    };
    let collection = page.filter(|id| st.collections.read().iter().any(|c| c.id == *id));
    let panels: &'static [RightPanel] = match (page, collection) {
        (_, Some(_)) => &RightPanel::COLLECTION,
        (Some(_), None) => &[RightPanel::Comments, RightPanel::Agent],
        _ => &RightPanel::REQUEST,
    };
    let open = right_panel().filter(|p| panels.contains(p));
    let comments = super::comments::target(st).map_or(0, |t| super::comments::open_count(st, t));
    let has_request = !st.open_tabs.read().is_empty();

    rsx! {
        aside { class: if open.is_some() { "right-side open" } else { "right-side" },
            div { class: "right-rail", role: "toolbar", aria_label: "Right sidebar",
                for &panel in panels {
                    button {
                        key: "{panel.title()}",
                        class: if open == Some(panel) { "rail-btn active" } else { "rail-btn" },
                        title: panel.title(),
                        aria_label: panel.title(),
                        aria_pressed: if open == Some(panel) { "true" } else { "false" },
                        onclick: move |_| {
                            let next = if right_panel() == Some(panel) { None } else { Some(panel) };
                            right_panel.set(next);
                        },
                        ActionIcon { name: panel.icon(), size: 15 }
                        if panel == RightPanel::Comments && comments > 0 {
                            span { class: "rail-count", aria_label: "{comments} open", "{comments}" }
                        }
                    }
                }
            }
            if let Some(panel) = open {
                div { class: "right-panel",
                    div { class: "right-panel-head",
                        span { class: "right-panel-title", "{panel.title()}" }
                        button {
                            class: "btn-icon",
                            title: "Close panel",
                            aria_label: "Close panel",
                            onclick: move |_| right_panel.set(None),
                            ActionIcon { name: "close", size: 14 }
                        }
                    }
                    if panel == RightPanel::Agent {
                        div { class: "right-panel-tools", super::agent::AgentHead {} }
                        super::agent::AgentChat {}
                    } else if panel == RightPanel::Comments {
                        super::comments::CommentsPanel {}
                    } else if let Some(id) = collection {
                        if panel == RightPanel::Changelog {
                            ChangelogPanel { key: "{id}", st, collection_id: id }
                        } else {
                            CollectionInfo { st, collection_id: id }
                        }
                    } else if panel == RightPanel::Variables {
                        VariablesPanel { st }
                    } else if !has_request {
                        div { class: "side-empty",
                            p { "Open a request to see this panel." }
                        }
                    } else {
                        match panel {
                            RightPanel::Docs => rsx! { DocsPanel { st } },
                            RightPanel::Code => rsx! { CodePanel { st } },
                            _ => rsx! { InfoPanel { st } },
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn CodePanel(st: WorkbenchState) -> Element {
    let mut lang = st.snippet_lang;
    let mut resolve = st.snippet_resolve_vars;
    let mut copied = use_signal(|| false);
    let draft = (st.draft)();
    let codegen = st.effective_draft_for_codegen(&draft);
    let vars = resolve().then(|| st.effective_vars_for_request(&draft));
    let code = generate_snippet_resolved(&lang(), &codegen, vars.as_ref());
    let code_copy = code.clone();
    let copy_icon = if copied() { "check" } else { "copy" };

    rsx! {
        div { class: "right-panel-tools",
            SelectMenu {
                value: lang(),
                aria_label: "Snippet language".to_string(),
                on_change: move |v: String| lang.set(v),
                options: snippet_languages().iter().map(|&l| SelectOption::new(l, l)).collect::<Vec<_>>(),
            }
            button {
                class: "btn btn-ghost",
                title: "Copy snippet",
                onclick: move |_| {
                    crate::ui::copy_to_clipboard(&code_copy);
                    copied.set(true);
                    spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                        copied.set(false);
                    });
                },
                ActionIcon { name: copy_icon, size: 13 }
                if copied() { "Copied" } else { "Copy" }
            }
        }
        label { class: "right-panel-check",
            input {
                r#type: "checkbox",
                checked: resolve(),
                onchange: move |evt: Event<FormData>| resolve.set(evt.checked()),
            }
            "Replace variables with their values"
        }
        pre { class: "right-panel-code", "{code}" }
    }
}

#[component]
fn DocsPanel(st: WorkbenchState) -> Element {
    let draft = (st.draft)();
    let params: Vec<_> = draft
        .params
        .iter()
        .filter(|p| !p.key.trim().is_empty())
        .cloned()
        .collect();
    let headers: Vec<_> = draft
        .headers
        .iter()
        .filter(|h| !h.key.trim().is_empty())
        .cloned()
        .collect();
    rsx! {
        div { class: "right-panel-body",
            h3 { class: "right-doc-name", "{draft.name}" }
            p { class: "right-doc-url",
                span { class: "method-badge method-{super::method_class(draft.method)}", "{draft.method.as_str()}" }
                span { "{draft.url}" }
            }
            if draft.description.trim().is_empty() {
                p { class: "hint", "No description. Add one in the Docs tab of the request." }
            } else {
                crate::ui::markdown::Markdown { text: draft.description.clone() }
            }
            if let Some((col, _)) = find_request_across(&st.collections.read(), draft.id) {
                button { class: "link-btn", onclick: { let id = draft.id; move |_| super::docs_page::open(st, col, Some(id)) }, "View complete documentation" }
            }
            for (title, rows) in [("Query Params", params), ("Headers", headers)] {
                if !rows.is_empty() {
                    h4 { key: "{title}", class: "right-doc-sub", "{title}" }
                    dl { class: "right-doc-list",
                        for (i, kv) in rows.into_iter().enumerate() {
                            dt { key: "{i}", "{kv.key}" }
                            dd {
                                "{kv.value}"
                                if !kv.description.is_empty() {
                                    span { class: "hint", "{kv.description}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn CollectionInfo(st: WorkbenchState, collection_id: uuid::Uuid) -> Element {
    let cols = st.collections.read();
    let Some(col) = cols.iter().find(|c| c.id == collection_id) else { return rsx! {} };
    let id = col.id.to_string();
    let id_copy = id.clone();
    rsx! {
        dl { class: "right-panel-body right-info",
            dt { "Collection ID" }
            dd {
                code { "{id}" }
                button {
                    class: "btn-icon",
                    title: "Copy ID",
                    aria_label: "Copy collection ID",
                    onclick: move |_| crate::ui::copy_to_clipboard(&id_copy),
                    ActionIcon { name: "copy", size: 13 }
                }
            }
            dt { "Requests" }
            dd { "{col.request_count()}" }
            dt { "Variables" }
            dd { "{col.variables.iter().filter(|v| !v.key.is_empty()).count()}" }
            dt { "Authorization" }
            dd { "{col.auth.auth_type:?}" }
        }
    }
}

#[component]
fn InfoPanel(st: WorkbenchState) -> Element {
    let draft = (st.draft)();
    let collections = st.collections.read();
    let saved = find_request_across(&collections, draft.id).is_some();
    let location = if saved {
        crate::core::request_path_names(&collections, draft.id).join(" / ")
    } else {
        "Not saved yet".to_string()
    };
    let depth = ancestor_ids_for_request(&collections, draft.id).len();
    let id = draft.id.to_string();
    let id_copy = id.clone();
    rsx! {
        dl { class: "right-panel-body right-info",
            dt { "Request ID" }
            dd {
                code { "{id}" }
                button {
                    class: "btn-icon",
                    title: "Copy ID",
                    aria_label: "Copy request ID",
                    onclick: move |_| crate::ui::copy_to_clipboard(&id_copy),
                    ActionIcon { name: "copy", size: 13 }
                }
            }
            dt { "Location" }
            dd { title: "{depth} level(s) deep", "{location}" }
            dt { "Protocol" }
            dd { "{draft.protocol}" }
            dt { "Saved examples" }
            dd { "{draft.examples.len()}" }
        }
    }
}
