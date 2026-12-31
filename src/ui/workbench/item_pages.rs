//! Pages of single items (collections, examples, environments, runs): their tabs in the strip and how edits reach the workspace.

use dioxus::prelude::*;
use uuid::Uuid;

use super::changelog_panel::{entry_time, use_changelog};
use super::right_sidebar::RightPanel;
use super::runs::RunsTab;
use super::state::{PageKind, WorkbenchState};
use crate::core::{find_example_across, request_path_names, update_example_across, Collection, RequestDraft, SavedExample};
use crate::ui::icons::{env_tier, ActionIcon, CollectionIcon, EnvIcon};
use crate::ui::sidebar::{SidebarAction, SidebarEvent};
use crate::ui::{CollectionEditor, ExampleEditor, LastChange};

/// "Today, 1:04 PM", "March 3, 9:15 AM".
pub fn when(at: chrono::DateTime<chrono::Utc>) -> String {
    let at = at.with_timezone(&chrono::Local);
    let day = crate::ui::sidebar_history::day_label(at.date_naive(), chrono::Local::now().date_naive());
    format!("{day}, {}", at.format("%-I:%M:%S %p"))
}

#[component]
pub fn PageTabs(st: WorkbenchState) -> Element {
    let cols = st.collections.read();
    let envs = st.environments.read();
    let schedules = st.schedules.read();
    let runs = st.runs.read();
    let items = st.items.read();
    let open = match super::nav_history::current_page(st) {
        super::nav_history::NavEntry::Collection(id) => Some(id),
        _ => None,
    };
    rsx! {
        for (id, preview) in (st.page_tabs)() {
            {
                let Some(kind) = st.page_kind(id) else { return rsx! {} };
                let env = envs.iter().find(|e| e.id == id);
                let name = match kind {
                    PageKind::Collection => cols.iter().find(|c| c.id == id).map(|c| c.name.clone()),
                    PageKind::Example => find_example_across(&cols, id).map(|(_, _, e)| e.name.clone()),
                    PageKind::Environment => env.map(|e| e.name.clone()),
                    PageKind::Schedules => Some("Scheduled runs".to_string()),
                    PageKind::Schedule => schedules.iter().find(|s| s.id == id).map(|s| s.name.clone()),
                    PageKind::Run => runs.iter().find(|r| r.id == id).map(|r| format!("{} - Run results", r.collection_name)),
                    PageKind::Item(_) => items.iter().find(|i| i.id == id).map(|i| i.name.clone()),
                    PageKind::Tool(tool) => Some(tool.title().to_string()),
                }
                .unwrap_or_default();
                let icon = match kind {
                    PageKind::Collection => {
                        let col = cols.iter().find(|c| c.id == id);
                        rsx! { CollectionIcon { icon: col.and_then(|c| c.icon.clone()), color: col.and_then(|c| c.color.clone()), size: 14 } }
                    }
                    PageKind::Example => rsx! { span { class: "tree-eg", "eg" } },
                    PageKind::Environment => rsx! {
                        EnvIcon {
                            icon: env.and_then(|e| e.icon.clone()),
                            color: env.and_then(|e| e.color.clone()),
                            tier: env_tier(&name),
                            size: 14,
                        }
                    },
                    PageKind::Schedules | PageKind::Schedule => rsx! { ActionIcon { name: "calendar", size: 13 } },
                    PageKind::Run => rsx! { ActionIcon { name: "chart-bar", size: 13 } },
                    PageKind::Item(kind) => rsx! { ActionIcon { name: kind.icon(), size: 13 } },
                    PageKind::Tool(tool) => rsx! { ActionIcon { name: tool.icon(), size: 13 } },
                };
                let mut class = String::from("tab tab-settings tab-page");
                if open == Some(id) {
                    class.push_str(" active");
                }
                if preview {
                    class.push_str(" tab-preview");
                }
                rsx! {
                    div {
                        key: "{id}",
                        class: "{class}",
                        role: "button",
                        tabindex: "0",
                        title: "{name}",
                        onclick: move |_| {
                            let mut st = st;
                            st.hide_stage_pages();
                            st.editing_collection_id.set(Some(id));
                        },
                        ondoubleclick: move |_| {
                            let mut st = st;
                            st.pin_page(Some(id));
                        },
                        onmouseup: move |evt: MouseEvent| {
                            if evt.trigger_button() == Some(dioxus::html::input_data::MouseButton::Auxiliary) {
                                evt.prevent_default();
                                evt.stop_propagation();
                                let mut st = st;
                                st.close_page(id);
                            }
                        },
                        {icon}
                        span { class: "tab-label", "{name}" }
                        button {
                            class: "tab-close",
                            r#type: "button",
                            title: "Close tab",
                            onclick: move |evt: MouseEvent| {
                                evt.stop_propagation();
                                let mut st = st;
                                st.close_page(id);
                            },
                            ActionIcon { name: "close", size: 13 }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn CollectionPage(st: WorkbenchState, collection: Collection, on_event: EventHandler<SidebarEvent>) -> Element {
    let id = collection.id;
    let log = use_changelog(st, id);
    let last_change = log.read().as_ref().and_then(|l| l.first()).map(|e| LastChange {
        at: entry_time(e.at, "%-I:%M %p, %B %d, %Y"),
        author: if e.author.is_empty() { "You".into() } else { e.author.clone() },
    });
    let mut known_tags: Vec<String> = st.collections.read().iter().flat_map(|c| c.tags.clone()).collect();
    known_tags.sort();
    known_tags.dedup();

    rsx! {
        CollectionEditor {
            collection,
            environments: (st.environments)(),
            vars: (st.vars)(),
            known_tags,
            last_change,
            focus_name: st.focus_collection_name,
            open_tab: st.collection_tab,
            runs: rsx! { RunsTab { st, collection_id: id } },
            on_change: move |updated: Collection| {
                let mut st = st;
                let is_active = (st.active_collection_id)() == Some(id);
                let variables = updated.variables_map();
                st.collections.with_mut(|cols| {
                    if let Some(slot) = cols.iter_mut().find(|c| c.id == id) {
                        *slot = updated;
                    }
                });
                if is_active && st.vars.peek().collection != variables {
                    st.vars.write().collection = variables;
                }
                st.pin_page(Some(id));
                st.persist();
            },
            on_run: move |_| on_event.call(SidebarEvent::new(SidebarAction::RunCollection, Some(id), Some(id))),
            on_changelog: move |_| {
                let mut panel = st.right_panel;
                panel.set(Some(RightPanel::Changelog));
            },
            on_open_docs: move |_| super::docs_page::open(st, id, None),
        }
    }
}

#[component]
pub fn ExamplePage(st: WorkbenchState, id: Uuid, on_event: EventHandler<SidebarEvent>) -> Element {
    let cols = st.collections.read();
    let Some((col_id, request, example)) = find_example_across(&cols, id) else { return rsx! {} };
    let request_id = request.id;
    let mut path = request_path_names(&cols, request_id);
    path.retain(|p| !p.is_empty());

    rsx! {
        ExampleEditor {
            example: example.clone(),
            request: request.clone(),
            path,
            vars: st.effective_vars_for_request(request),
            data_root: (st.data_root)(),
            on_change: move |ex: SavedExample| {
                let mut st = st;
                st.collections.with_mut(|cols| update_example_across(cols, ex));
                st.after_tree_change();
                st.pin_page(Some(id));
                st.persist();
            },
            on_open_request: move |_| on_event.call(SidebarEvent::new(SidebarAction::SelectRequest, Some(request_id), Some(col_id))),
            on_try: move |draft: RequestDraft| {
                let mut st = st;
                st.open_draft(draft);
            },
            on_delete: move |_| on_event.call(SidebarEvent::new(SidebarAction::Delete, Some(id), Some(col_id))),
        }
    }
}
