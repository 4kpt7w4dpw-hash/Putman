//! "Save Request" dialog: name, description, and which collection or folder to save into.

use std::collections::HashSet;

use dioxus::prelude::*;
use uuid::Uuid;

use crate::core::{add_folder_under, Collection, CollectionItem, Folder, RequestDraft};
use crate::ui::icons::ActionIcon;
use crate::ui::workbench::state::WorkbenchState;
use crate::ui::ModalShell;

/// What asked for the dialog, so the workbench knows what to do with the result.
#[derive(Clone, PartialEq)]
pub struct SaveDialog {
    pub draft: RequestDraft,
    /// Save a copy and leave the open request alone.
    pub save_as: bool,
    /// Close the tab once saved (the user was closing it).
    pub close_tab: bool,
}

#[derive(Clone, PartialEq)]
pub struct SaveTarget {
    /// Dialog input with the name and description the user typed.
    pub dialog: SaveDialog,
    /// Collection or folder to save into.
    pub parent_id: Uuid,
}

#[derive(Clone, Debug, PartialEq)]
struct TargetRow {
    id: Uuid,
    name: String,
    /// Names from the collection down to this row.
    path: Vec<String>,
    is_collection: bool,
    has_children: bool,
}

fn push_folders(items: &[CollectionItem], path: &[String], out: &mut Vec<TargetRow>) {
    for item in items {
        if let CollectionItem::Folder(f) = item {
            let mut path = path.to_vec();
            path.push(f.name.clone());
            out.push(TargetRow {
                id: f.id,
                name: f.name.clone(),
                path: path.clone(),
                is_collection: false,
                has_children: has_folders(&f.items),
            });
            push_folders(&f.items, &path, out);
        }
    }
}

fn has_folders(items: &[CollectionItem]) -> bool {
    items.iter().any(|i| matches!(i, CollectionItem::Folder(_)))
}

fn all_targets(collections: &[Collection]) -> Vec<TargetRow> {
    let mut out = Vec::new();
    for col in collections {
        let path = vec![col.name.clone()];
        out.push(TargetRow {
            id: col.id,
            name: col.name.clone(),
            path: path.clone(),
            is_collection: true,
            has_children: has_folders(&col.items),
        });
        push_folders(&col.items, &path, &mut out);
    }
    out
}

/// Rows to draw: matches of `query` anywhere, or else only the children of open rows.
fn visible_targets(rows: Vec<TargetRow>, open: &HashSet<Uuid>, query: &str) -> Vec<TargetRow> {
    let query = query.trim().to_lowercase();
    if !query.is_empty() {
        return rows
            .into_iter()
            .filter(|r| r.name.to_lowercase().contains(&query))
            .collect();
    }
    let mut hidden_below: Option<usize> = None;
    rows.into_iter()
        .filter(|r| {
            let depth = r.path.len();
            if hidden_below.is_some_and(|d| depth > d) {
                return false;
            }
            hidden_below = (!open.contains(&r.id)).then_some(depth);
            true
        })
        .collect()
}

#[component]
pub fn SaveRequestDialog(
    st: WorkbenchState,
    dialog: SaveDialog,
    on_save: EventHandler<SaveTarget>,
) -> Element {
    let mut save_dialog = st.save_dialog;
    let mut collections = st.collections;
    let mut name = use_signal(|| dialog.draft.name.clone());
    let mut description = use_signal(|| dialog.draft.description.clone());
    let mut show_description = use_signal(|| !dialog.draft.description.is_empty());
    let mut query = use_signal(String::new);
    let mut open = use_signal(HashSet::<Uuid>::new);
    let mut selected = use_signal(|| {
        let active = (st.active_collection_id)();
        active.filter(|id| st.collections.peek().iter().any(|c| c.id == *id))
    });
    // Name being typed for a new collection, or for a new folder in the selected row.
    let mut creating = use_signal(|| None::<(bool, String)>);

    let all = all_targets(&collections.read());
    let selected_path = selected()
        .and_then(|id| all.iter().find(|r| r.id == id))
        .map(|r| r.path.join(" / "));
    let rows = visible_targets(all, &open.read(), &query());
    let can_save = selected_path.is_some() && !name().trim().is_empty();

    let mut submit = {
        let dialog = dialog.clone();
        move || {
            let Some(parent_id) = selected().filter(|_| !name().trim().is_empty()) else {
                return;
            };
            let mut dialog = dialog.clone();
            dialog.draft.name = name().trim().to_string();
            dialog.draft.description = description();
            save_dialog.set(None);
            on_save.call(SaveTarget { dialog, parent_id });
        }
    };
    let mut submit_key = submit.clone();

    let mut create = move || {
        let Some((is_folder, text)) = creating() else {
            return;
        };
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        let mut st = st;
        let mut cols = collections();
        let new_id = match selected().filter(|_| is_folder) {
            Some(parent) => {
                let folder = Folder::new(text);
                let id = folder.id;
                add_folder_under(&mut cols, parent, folder);
                open.write().insert(parent);
                id
            }
            None => {
                let col = Collection::new(text);
                let id = col.id;
                cols.push(col);
                id
            }
        };
        collections.set(cols);
        selected.set(Some(new_id));
        query.set(String::new());
        creating.set(None);
        st.persist();
    };

    rsx! {
        ModalShell {
            title: "Save Request".to_string(),
            z_index: 2300,
            on_close: move |_| save_dialog.set(None),
            div { class: "modal-body save-dialog",
                label { class: "save-label", r#for: "save-request-name", "Request name" }
                input {
                    id: "save-request-name",
                    value: "{name}",
                    onmounted: move |evt| async move {
                        let _ = evt.set_focus(true).await;
                    },
                    oninput: move |evt: Event<FormData>| name.set(evt.value()),
                    onkeydown: move |evt: Event<KeyboardData>| {
                        if evt.key() == Key::Enter {
                            submit_key();
                        }
                    },
                }
                if show_description() {
                    label { class: "save-label", r#for: "save-request-description", "Description" }
                    textarea {
                        id: "save-request-description",
                        rows: 3,
                        value: "{description}",
                        oninput: move |evt: Event<FormData>| description.set(evt.value()),
                    }
                } else {
                    button {
                        class: "link-btn save-add-description",
                        r#type: "button",
                        onclick: move |_| show_description.set(true),
                        "Add description"
                    }
                }
                div { class: "save-to",
                    span { class: "save-label", "Save to" }
                    if let Some(path) = &selected_path {
                        span { class: "save-path", title: "{path}", "{path}" }
                    } else {
                        span { class: "save-path-empty", "Select a collection/folder" }
                    }
                }
                div { class: "save-picker",
                    div { class: "save-filter",
                        ActionIcon { name: "list-filter", size: 14 }
                        input {
                            placeholder: "Search for collection or folder",
                            aria_label: "Search for collection or folder",
                            value: "{query}",
                            oninput: move |evt: Event<FormData>| query.set(evt.value()),
                        }
                    }
                    div { class: "save-list", role: "listbox", aria_label: "Save to",
                        if let Some((is_folder, text)) = creating() {
                            div { class: "save-create",
                                ActionIcon { name: "folder", size: 14 }
                                input {
                                    aria_label: if is_folder { "New folder name" } else { "New collection name" },
                                    placeholder: if is_folder { "Folder name" } else { "Collection name" },
                                    value: "{text}",
                                    onmounted: move |evt| async move {
                                        let _ = evt.set_focus(true).await;
                                    },
                                    oninput: move |evt: Event<FormData>| creating.set(Some((is_folder, evt.value()))),
                                    onkeydown: move |evt: Event<KeyboardData>| match evt.key() {
                                        Key::Enter => create(),
                                        Key::Escape => {
                                            evt.stop_propagation();
                                            creating.set(None);
                                        }
                                        _ => {}
                                    },
                                }
                                button {
                                    class: "btn btn-tag",
                                    disabled: text.trim().is_empty(),
                                    onclick: move |_| create(),
                                    "Create"
                                }
                                button { class: "btn btn-tag", onclick: move |_| creating.set(None), "Cancel" }
                            }
                        }
                        if rows.is_empty() && creating().is_none() {
                            p { class: "save-empty",
                                if query().trim().is_empty() {
                                    "You have no collections yet. Create one to save this request."
                                } else {
                                    "Nothing matches “{query}”."
                                }
                            }
                        }
                        for row in rows {
                            {
                                let id = row.id;
                                let searching = !query().trim().is_empty();
                                let is_open = open.read().contains(&id);
                                let chevron = if is_open { "chevron-down" } else { "chevron-right" };
                                let icon = if row.is_collection { "layers" } else { "folder" };
                                let pad = if searching { 6 } else { 6 + (row.path.len() - 1) * 16 };
                                let is_sel = selected() == Some(id);
                                let parent = row.path[..row.path.len() - 1].join(" / ");
                                rsx! {
                                    div {
                                        key: "{id}",
                                        class: if is_sel { "save-row selected" } else { "save-row" },
                                        style: "padding-left: {pad}px;",
                                        role: "option",
                                        aria_selected: if is_sel { "true" } else { "false" },
                                        if !searching {
                                            button {
                                                class: "save-row-chevron",
                                                r#type: "button",
                                                aria_label: if is_open { "Collapse" } else { "Expand" },
                                                style: if !row.has_children { "visibility: hidden;" },
                                                onclick: move |_| {
                                                    let mut set = open.write();
                                                    if !set.remove(&id) {
                                                        set.insert(id);
                                                    }
                                                },
                                                ActionIcon { name: chevron, size: 13 }
                                            }
                                        }
                                        button {
                                            class: "save-row-main",
                                            r#type: "button",
                                            onclick: move |_| {
                                                selected.set(Some(id));
                                                open.write().insert(id);
                                            },
                                            ActionIcon { name: icon, size: 14 }
                                            span { class: "side-row-label", "{row.name}" }
                                            if searching && !parent.is_empty() {
                                                span { class: "save-row-parent", "{parent}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "modal-actions save-actions",
                button {
                    class: "btn btn-tag",
                    r#type: "button",
                    onclick: move |_| creating.set(Some((false, String::new()))),
                    "New collection"
                }
                if selected().is_some() {
                    button {
                        class: "btn btn-tag",
                        r#type: "button",
                        onclick: move |_| creating.set(Some((true, String::new()))),
                        "New folder"
                    }
                }
                span { class: "spacer" }
                button { class: "btn btn-ghost", onclick: move |_| save_dialog.set(None), "Cancel" }
                button {
                    class: "btn btn-primary",
                    disabled: !can_save,
                    onclick: move |_| submit(),
                    "Save"
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_follow_open_rows_and_search() {
        let mut col = Collection::new("API");
        let mut outer = Folder::new("Users");
        outer.items.push(CollectionItem::Folder(Folder::new("Admin")));
        let outer_id = outer.id;
        col.items.push(CollectionItem::Folder(outer));
        let col_id = col.id;
        let cols = [col, Collection::new("Other")];
        let names = |open: &HashSet<Uuid>, q: &str| -> Vec<String> {
            visible_targets(all_targets(&cols), open, q)
                .into_iter()
                .map(|r| r.path.join("/"))
                .collect()
        };
        assert_eq!(names(&HashSet::new(), ""), ["API", "Other"]);
        assert_eq!(names(&HashSet::from([col_id]), ""), ["API", "API/Users", "Other"]);
        // A folder left open inside a closed collection stays hidden.
        assert_eq!(names(&HashSet::from([outer_id]), ""), ["API", "Other"]);
        assert_eq!(names(&HashSet::new(), "adm"), ["API/Users/Admin"]);
    }
}
