use std::collections::HashSet;

use dioxus::prelude::*;

use crate::core::items::ItemKind;

use super::DismissBackdrop;
use uuid::Uuid;

use crate::core::{
    ancestor_ids_for_request, ancestor_ids_for_tree_node, collapsed_except_expanded,
    collection_spec_drift, filter_tree_rows, flatten_collections_filtered,
    flatten_collections_searchable, is_internal_mcp_test_collection, paste_target_parent_id,
    search_highlight_term, Collection, Environment,
    CollectionSortMode, HistoryEntry, HttpMethod, RequestProtocol, TreeRowKind,
};

use super::sidebar_shortcuts::{
    label_copy, label_cut, label_delete, label_duplicate, label_open, label_paste, label_rename,
    tree_key_action, CtxMenuItem, TreeKeyAction,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarTab {
    #[default]
    Items,
    History,
    LocalFiles,
}

/// Sections of the Items tab, as stored in `UiSettings::hidden_sidebar_sections`.
const SECTION_COLLECTIONS: &str = "collections";
const SECTION_ENVIRONMENTS: &str = "environments";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SidebarAction {
    SelectRequest,
    SelectCollection,
    /// Open the Collection Runner with every request of the collection ticked.
    RunCollection,
    ToggleExpand,
    NewCollection,
    NewFolder,
    NewRequest,
    Rename,
    Delete,
    Duplicate,
    Favorite,
    Sort,
    MoveItem,
    /// Put the items right above the target.
    MoveBefore,
    /// Open the page of a saved response.
    OpenExample,
    BatchDelete,
    BatchMove,
    BatchDuplicate,
    CopyId,
    Copy,
    Cut,
    Paste,
    OpenHistory,
    ReplayHistory,
    /// Compare one entry with the call made before it.
    DiffHistory,
    /// Compare the two entries in [`SidebarEvent::ids`].
    CompareHistory,
    DeleteHistory,
    ClearHistory,
    ToggleHistoryResponses,
    /// Take back the last delete or move in the tree.
    UndoTree,
    SaveHistoryToCollection,
    SaveHistoryAsExample,
    ImportCollection,
    ExportCollection,
    /// Documentation page at a collection, folder or request.
    ViewDocs,
    ExportStaticDoc,
    /// Make a link to a collection.
    Share,
    /// Show the comments of a tree item.
    Comment,
    /// Pin to the Overview page, or take off.
    PinOverview,
    ExportSwaggerDoc,
    /// Keep a previewed request's tab open (double click).
    PinRequest,
    /// New unsaved request tab.
    NewTab,
    NewEnvironment,
    OpenEnvironment,
    OpenGlobals,
    ActivateEnvironment,
    /// Show or hide the sidebar section named in [`SidebarEvent::name`].
    ToggleSection,
    LinkFolder,
}

#[derive(Clone, PartialEq, Eq)]
pub struct SidebarEvent {
    pub action: SidebarAction,
    pub id: Option<Uuid>,
    pub ids: Vec<Uuid>,
    pub collection_id: Option<Uuid>,
    /// Drop target (collection or folder) for [`SidebarAction::MoveItem`] or [`SidebarAction::BatchMove`].
    pub target_id: Option<Uuid>,
    /// New name for [`SidebarAction::Rename`] (set on Enter confirm).
    pub name: Option<String>,
    /// Sorting variation for [`SidebarAction::Sort`].
    pub sort_mode: Option<CollectionSortMode>,
}

impl SidebarEvent {
    pub(crate) fn new(action: SidebarAction, id: Option<Uuid>, collection_id: Option<Uuid>) -> Self {
        Self {
            action,
            id,
            ids: id.map(|i| vec![i]).unwrap_or_default(),
            collection_id,
            target_id: None,
            name: None,
            sort_mode: None,
        }
    }

    pub fn sort(
        mode: CollectionSortMode,
        target_parent_id: Option<Uuid>,
        collection_id: Option<Uuid>,
    ) -> Self {
        Self {
            action: SidebarAction::Sort,
            id: target_parent_id,
            ids: target_parent_id.map(|i| vec![i]).unwrap_or_default(),
            collection_id,
            target_id: None,
            name: None,
            sort_mode: Some(mode),
        }
    }

    pub fn batch(action: SidebarAction, ids: Vec<Uuid>, target_id: Option<Uuid>) -> Self {
        Self {
            action,
            id: ids.first().copied(),
            ids,
            collection_id: None,
            target_id,
            name: None,
            sort_mode: None,
        }
    }

    fn section(key: &str) -> Self {
        Self {
            name: Some(key.to_string()),
            ..Self::new(SidebarAction::ToggleSection, None, None)
        }
    }

    fn rename(id: Uuid, collection_id: Uuid, name: String) -> Self {
        Self {
            action: SidebarAction::Rename,
            id: Some(id),
            ids: vec![id],
            collection_id: Some(collection_id),
            target_id: None,
            name: Some(name),
            sort_mode: None,
        }
    }
}

#[derive(Clone, PartialEq)]
struct TreeSelection {
    id: Uuid,
    collection_id: Uuid,
    kind: TreeRowKind,
}

#[derive(Clone, PartialEq)]
struct ContextMenuState {
    x: f64,
    y: f64,
    kind: TreeRowKind,
    id: Uuid,
    collection_id: Uuid,
}

#[component]
pub fn Sidebar(
    collections: Signal<Vec<Collection>>,
    active_collection_id: Option<Uuid>,
    active_request_id: Option<Uuid>,
    /// Collection or example whose page is on screen.
    open_page: Option<Uuid>,
    /// Setting: keep responses in History.
    history_responses: bool,
    history: Signal<Vec<HistoryEntry>>,
    environments: Signal<Vec<Environment>>,
    active_env_id: Option<Uuid>,
    mut tab: Signal<SidebarTab>,
    #[props(default)] hidden_sections: Vec<String>,
    /// Folder shown in Local Files; `None` when the workspace has no linked folder.
    #[props(default)] local_root: Option<std::path::PathBuf>,
    on_event: EventHandler<SidebarEvent>,
) -> Element {
    // Empty = all folded (Postman-style). Parent remounts via `key=fold_epoch` to refold.
    let mut expanded = use_signal(HashSet::<Uuid>::new);
    let mut dragging = use_signal(|| None::<Uuid>);
    let mut drop_target = use_signal(|| None::<Uuid>);
    let mut drop_above = use_signal(|| false);
    let mut ctx_menu = use_signal(|| None::<ContextMenuState>);
    let mut renaming_id = use_signal(|| None::<Uuid>);
    let mut rename_draft = use_signal(String::new);
    let mut search = use_signal(String::new);
    let mut focused_row = use_signal(|| None::<TreeSelection>);
    let mut selected_ids = use_signal(HashSet::<Uuid>::new);
    let mut last_selected_id = use_signal(|| None::<Uuid>);
    let mut last_scrolled_req = use_signal(|| None::<Uuid>);
    let mut tree_scroll_row = use_signal(|| 0usize);
    let mut sort_menu_open = use_signal(|| false);
    let mut add_menu_open = use_signal(|| false);
    let st = use_context::<super::workbench::state::WorkbenchState>();
    let mut collections_open = use_signal(|| true);
    let mut environments_open = use_signal(|| false);
    let mut active_sort_mode = use_signal(CollectionSortMode::default);

    use_effect(move || {
        if let Some(menu) = ctx_menu() {
            let script = crate::ui::floating_menu_place_script("sidebar-ctx-menu", menu.x, menu.y);
            spawn(async move {
                let _ = document::eval(&script).await;
            });
        }
    });

    let rows_memo = use_memo(move || {
        let cols: Vec<Collection> = collections
            .read()
            .iter()
            .filter(|c| !is_internal_mcp_test_collection(&c.name))
            .cloned()
            .collect();
        let query = search();
        if !query.trim().is_empty() {
            // While searching, uncollapse all nodes with empty collapsed set and build search index
            let flat = flatten_collections_searchable(&cols, &HashSet::new());
            filter_tree_rows(flat, &query)
        } else {
            let exp = expanded();
            let collapsed = collapsed_except_expanded(&cols, &exp);
            flatten_collections_filtered(&cols, &collapsed)
        }
    });

    let query_raw = search();
    let query_active = !query_raw.trim().is_empty();
    let total_matches = rows_memo.read().len();
    const MAX_SEARCH_RENDER: usize = 150;
    let truncated_search = query_active && total_matches > MAX_SEARCH_RENDER;
    let rendered_len = if truncated_search {
        MAX_SEARCH_RENDER
    } else {
        total_matches
    };
    // Auto-track and reveal active request (expand ancestor folders/collections and scroll into view)
    // Redirection ONLY happens when switching between request files, NOT when clicking or opening folders/collections.
    let (win_start, win_end) = tree_window(rendered_len, tree_scroll_row());
    // Show where the open collection or example is, the same way.
    use_effect(use_reactive!(|(open_page,)| {
        let Some(id) = open_page else { return };
        let parents = ancestor_ids_for_tree_node(&collections.peek(), id);
        if parents.iter().any(|p| !expanded.peek().contains(p)) {
            expanded.with_mut(|set| set.extend(parents));
        }
    }));
    use_effect(move || {
        let cur_req = active_request_id;
        if cur_req == last_scrolled_req() {
            return;
        }
        last_scrolled_req.set(cur_req);
        if let Some(req_id) = cur_req {
            if let Some(pos) = rows_memo.peek().iter().position(|r| r.id == req_id) {
                tree_scroll_row.set(pos.saturating_sub(6));
            }
            let ancestors = ancestor_ids_for_request(&collections.peek(), req_id);
            if !ancestors.is_empty() {
                let mut set = expanded.peek().clone();
                let mut changed = false;
                for aid in ancestors {
                    if set.insert(aid) {
                        changed = true;
                    }
                }
                if changed {
                    expanded.set(set);
                }
            }
            // Smoothly scroll active request row into view if needed
            let script = format!(
                r#"
                setTimeout(() => {{
                    const el = document.getElementById("tree-row-" + {id});
                    if (el) {{
                        el.scrollIntoView({{ behavior: 'smooth', block: 'nearest' }});
                    }}
                }}, 30);
                "#,
                id = serde_json::to_string(&req_id.to_string()).unwrap_or_else(|_| "\"\"".into())
            );
            spawn(async move {
                let _ = document::eval(&script).await;
            });
        }
    });

    let show_collections = !hidden_sections.iter().any(|s| s == SECTION_COLLECTIONS);
    let show_environments = !hidden_sections.iter().any(|s| s == SECTION_ENVIRONMENTS);
    let empty = collections.read().is_empty() || (query_active && total_matches == 0);
    let highlight_term = search_highlight_term(&query_raw);
    let drifted_cols: HashSet<Uuid> = collections
        .read()
        .iter()
        .filter(|c| collection_spec_drift(c))
        .map(|c| c.id)
        .collect();

    rsx! {
        aside {
            class: "sidebar",
            tabindex: "0",
            onkeydown: move |evt| {
                if evt.key() == Key::Escape {
                    ctx_menu.set(None);
                    if !selected_ids().is_empty() {
                        selected_ids.set(HashSet::new());
                    }
                    if renaming_id().is_some() {
                        renaming_id.set(None);
                        rename_draft.set(String::new());
                    }
                } else if (evt.modifiers().meta() || evt.modifiers().ctrl())
                    && !evt.modifiers().shift()
                    && renaming_id().is_none()
                    && (evt.code() == Code::KeyA
                        || matches!(evt.key(), Key::Character(ref c) if c.eq_ignore_ascii_case("a")))
                {
                    evt.prevent_default();
                    selected_ids.set(rows_memo.read().iter().map(|r| r.id).collect());
                }
            },
            onclick: move |_| {
                ctx_menu.set(None);
                if renaming_id().is_some() {
                    renaming_id.set(None);
                    rename_draft.set(String::new());
                }
            },
            oncontextmenu: move |evt| {
                // Bubbled from chrome / empty area (tree rows stop_propagation).
                evt.prevent_default();
                let coords = evt.client_coordinates();
                ctx_menu.set(Some(ContextMenuState {
                    x: coords.x,
                    y: coords.y,
                    kind: TreeRowKind::Collection,
                    id: Uuid::nil(),
                    collection_id: Uuid::nil(),
                }));
            },

            div { class: "side-tabs", role: "tablist",
                for (t, icon, label) in [
                    (SidebarTab::Items, "box", "Items"),
                    (SidebarTab::History, "history", "History"),
                    (SidebarTab::LocalFiles, "folder", "Local Files"),
                ] {
                    button {
                        key: "{label}",
                        class: if tab() == t { "side-tab active" } else { "side-tab" },
                        role: "tab",
                        aria_selected: if tab() == t { "true" } else { "false" },
                        aria_label: label,
                        title: label,
                        onclick: move |_| tab.set(t),
                        super::icons::ActionIcon { name: icon, size: 15 }
                    }
                }
            }
            if tab() == SidebarTab::History {
                super::sidebar_history::SidebarHistory {
                    history,
                    active_collection_id,
                    save_responses: history_responses,
                    on_event,
                }
            }
            if tab() == SidebarTab::LocalFiles {
                super::sidebar_files::SidebarFiles {
                    root: local_root.clone(),
                    on_link: move |_| on_event.call(SidebarEvent::new(SidebarAction::LinkFolder, None, None)),
                    on_open: move |path: std::path::PathBuf| {
                        let _ = crate::core::open_in_file_manager(&path);
                    },
                }
            }
            if tab() == SidebarTab::Items {
            div { class: "side-search-row",
                SidebarSearchInput {
                    query_active,
                    rows: rows_memo,
                    focused_row,
                    expanded,
                    search,
                    tree_scroll_row,
                    collections,
                    on_search: move |val: String| {
                        if !val.trim().is_empty() {
                            collections_open.set(true);
                        }
                        search.set(val);
                    },
                    on_event,
                }
                div { class: "sidebar-sort-wrap",
                    button {
                        class: if add_menu_open() { "btn-icon is-active" } else { "btn-icon" },
                        title: "Create new",
                        aria_label: "Create new",
                        onclick: move |evt| {
                            evt.stop_propagation();
                            add_menu_open.set(!add_menu_open());
                        },
                        super::icons::ActionIcon { name: "add", size: 15 }
                    }
                    if add_menu_open() {
                        DismissBackdrop {
                            z_index: 890,
                            on_dismiss: move |_| add_menu_open.set(false),
                        }
                        div {
                            class: "sidebar-sort-popover",
                            onclick: move |evt| {
                                evt.stop_propagation();
                                add_menu_open.set(false);
                            },
                            for (label, icon, action) in [
                                ("Request", "request", SidebarAction::NewTab),
                                ("Collection", "layers", SidebarAction::NewCollection),
                                ("Environment", "variable", SidebarAction::NewEnvironment),
                            ] {
                                button {
                                    key: "{label}",
                                    class: "menu-item side-menu-item",
                                    onclick: move |_| on_event.call(SidebarEvent::new(action, None, None)),
                                    super::icons::ActionIcon { name: icon, size: 14 }
                                    "{label}"
                                }
                            }
                            for kind in ItemKind::ALL {
                                button {
                                    key: "{kind.key()}",
                                    class: "menu-item side-menu-item",
                                    onclick: move |_| {
                                        super::workbench::items::create(st, kind);
                                    },
                                    super::icons::ActionIcon { name: kind.icon(), size: 14 }
                                    "{kind.label()}"
                                }
                            }
                        }
                    }
                }
                button {
                    class: "btn-icon",
                    title: "Use resources or import",
                    aria_label: "Use resources or import",
                    onclick: move |_| on_event.call(SidebarEvent::new(
                        SidebarAction::ImportCollection,
                        None,
                        active_collection_id,
                    )),
                    super::icons::ActionIcon { name: "import", size: 14 }
                }
                div { class: "sidebar-sort-wrap",
                    button {
                        class: if sort_menu_open() { "btn-icon is-active" } else { "btn-icon" },
                        title: "More options",
                        aria_label: "More options",
                        onclick: move |evt| {
                            evt.stop_propagation();
                            sort_menu_open.set(!sort_menu_open());
                        },
                        super::icons::ActionIcon { name: "more", size: 15 }
                    }
                    if sort_menu_open() {
                        DismissBackdrop {
                            z_index: 890,
                            on_dismiss: move |_| sort_menu_open.set(false),
                        }
                        div {
                            class: "sidebar-sort-popover",
                            onclick: move |evt| evt.stop_propagation(),
                            div { class: "menu-category-header", "Show in sidebar" }
                            for (key, label) in [(SECTION_COLLECTIONS, "Collections"), (SECTION_ENVIRONMENTS, "Environments")]
                                .into_iter()
                                .chain(ItemKind::ALL.map(|k| (k.key(), k.plural())))
                                .chain([(super::workbench::items::TOOLS, "Tools")])
                            {
                                button {
                                    key: "{key}",
                                    class: "menu-item side-menu-item",
                                    role: "menuitemcheckbox",
                                    aria_checked: if hidden_sections.iter().any(|s| s == key) { "false" } else { "true" },
                                    onclick: move |_| on_event.call(SidebarEvent::section(key)),
                                    span { class: "sidebar-sort-check",
                                        if !hidden_sections.iter().any(|s| s == key) { "✓" }
                                    }
                                    "{label}"
                                }
                            }
                            div { class: "menu-category-header", "Sort collections" }
                            for mode in CollectionSortMode::all().iter().copied() {
                                button {
                                    key: "{mode.label()}",
                                    class: "menu-item side-menu-item",
                                    title: mode.hint(),
                                    onclick: move |_| {
                                        active_sort_mode.set(mode);
                                        sort_menu_open.set(false);
                                        on_event.call(SidebarEvent::sort(mode, None, active_collection_id));
                                    },
                                    span { class: "sidebar-sort-check", if active_sort_mode() == mode { "✓" } }
                                    "{mode.label()}"
                                }
                            }
                            div { class: "menu-divider" }
                            button {
                                class: "menu-item side-menu-item",
                                onclick: move |_| {
                                    sort_menu_open.set(false);
                                    on_event.call(SidebarEvent::new(
                                        SidebarAction::ExportCollection,
                                        None,
                                        active_collection_id,
                                    ));
                                },
                                super::icons::ActionIcon { name: "export", size: 14 }
                                "Export active collection"
                            }
                        }
                    }
                }
            }
            if show_collections {
            SectionHead {
                label: "Collections",
                open: collections_open(),
                on_toggle: move |_| collections_open.set(!collections_open()),
                add_title: "New collection",
                on_add: move |_| on_event.call(SidebarEvent::new(SidebarAction::NewCollection, None, None)),
            }
            if collections_open() {
            div {
                class: "sidebar-collections",
                onscroll: move |evt: Event<ScrollData>| {
                    if rendered_len <= TREE_VIRTUAL_THRESHOLD {
                        return;
                    }
                    let row = (evt.data().scroll_top() / TREE_ROW_PX) as usize;
                    let bucket = (row / TREE_BUCKET_STEP) * TREE_BUCKET_STEP;
                    if bucket != tree_scroll_row() {
                        tree_scroll_row.set(bucket);
                    }
                },

            if !selected_ids().is_empty() {
                {
                    let sel_count = selected_ids().len();
                    let sel_ids_del: Vec<Uuid> = selected_ids().into_iter().collect();
                    let sel_ids_dup: Vec<Uuid> = selected_ids().into_iter().collect();
                    let sel_ids_move: Vec<Uuid> = selected_ids().into_iter().collect();
                    let all_row_ids: Vec<Uuid> = rows_memo.read().iter().map(|r| r.id).collect();
                    let all_selected = !all_row_ids.is_empty() && all_row_ids.iter().all(|id| selected_ids().contains(id));
                    rsx! {
                        div { class: "sidebar-multiselect-bar",
                            div { class: "sidebar-multiselect-count",
                                input {
                                    r#type: "checkbox",
                                    class: "tree-checkbox multiselect-master-check",
                                    checked: all_selected,
                                    title: if all_selected { "Deselect all" } else { "Select all" },
                                    onclick: {
                                        let all_row_ids = all_row_ids.clone();
                                        move |evt| {
                                            evt.stop_propagation();
                                            if all_selected {
                                                selected_ids.set(HashSet::new());
                                            } else {
                                                selected_ids.set(all_row_ids.iter().copied().collect());
                                            }
                                        }
                                    },
                                }
                                span { "{sel_count} selected" }
                            }
                            div { class: "sidebar-multiselect-actions",
                                button {
                                    class: "btn-icon",
                                    title: "Move selected items to a folder or collection",
                                    onclick: move |evt| {
                                        evt.stop_propagation();
                                        on_event.call(SidebarEvent::batch(
                                            SidebarAction::BatchMove,
                                            sel_ids_move.clone(),
                                            None,
                                        ));
                                    },
                                    super::icons::ActionIcon { name: "folder", size: 14 }
                                }
                                button {
                                    class: "btn-icon",
                                    title: "Duplicate selected items",
                                    onclick: move |evt| {
                                        evt.stop_propagation();
                                        on_event.call(SidebarEvent::batch(
                                            SidebarAction::BatchDuplicate,
                                            sel_ids_dup.clone(),
                                            None,
                                        ));
                                        selected_ids.set(HashSet::new());
                                    },
                                    super::icons::ActionIcon { name: "copy", size: 14 }
                                }
                                button {
                                    class: "btn-icon",
                                    title: "Delete selected items",
                                    onclick: move |evt| {
                                        evt.stop_propagation();
                                        on_event.call(SidebarEvent::batch(
                                            SidebarAction::BatchDelete,
                                            sel_ids_del.clone(),
                                            None,
                                        ));
                                        selected_ids.set(HashSet::new());
                                    },
                                    super::icons::ActionIcon { name: "delete", size: 14 }
                                }
                                button {
                                    class: "btn-icon",
                                    title: "Clear selection (Esc)",
                                    onclick: move |evt| {
                                        evt.stop_propagation();
                                        selected_ids.set(HashSet::new());
                                    },
                                    super::icons::ActionIcon { name: "close", size: 13 }
                                }
                            }
                        }
                    }
                }
            }

            if empty {
                div {
                    class: "empty-state",
                    oncontextmenu: move |evt| {
                        evt.prevent_default();
                        evt.stop_propagation();
                        let coords = evt.client_coordinates();
                        ctx_menu.set(Some(ContextMenuState {
                            x: coords.x,
                            y: coords.y,
                            kind: TreeRowKind::Collection,
                            id: Uuid::nil(),
                            collection_id: Uuid::nil(),
                        }));
                    },
                    p {
                        if search().trim().is_empty() {
                            "No collections yet."
                        } else {
                            "No items match \"{search}\"."
                        }
                    }
                    if !search().trim().is_empty() {
                        span { class: "tree-search-hint",
                            "Tip: Use folder: or req: to filter (e.g. folder:auth or req:users)"
                        }
                    }
                    button {
                        class: "btn btn-ghost",
                        onclick: move |_| on_event.call(SidebarEvent::new(
                            SidebarAction::NewCollection,
                            None,
                            None,
                        )),
                        "Create collection"
                    }
                }
            } else {
                div {
                    class: if !selected_ids().is_empty() { "tree multi-selecting" } else { "tree" },
                    tabindex: "0",
                    onkeydown: move |evt| {
                        let all_rows = rows_memo.read();
                        if !selected_ids().is_empty() {
                            if let Some(action) = tree_key_action(&evt) {
                                match action {
                                    TreeKeyAction::Delete => {
                                        evt.prevent_default();
                                        evt.stop_propagation();
                                        let ids: Vec<Uuid> = selected_ids().into_iter().collect();
                                        on_event.call(SidebarEvent::batch(
                                            SidebarAction::BatchDelete,
                                            ids,
                                            None,
                                        ));
                                        selected_ids.set(HashSet::new());
                                        return;
                                    }
                                    TreeKeyAction::Duplicate => {
                                        evt.prevent_default();
                                        evt.stop_propagation();
                                        let ids: Vec<Uuid> = selected_ids().into_iter().collect();
                                        on_event.call(SidebarEvent::batch(
                                            SidebarAction::BatchDuplicate,
                                            ids,
                                            None,
                                        ));
                                        selected_ids.set(HashSet::new());
                                        return;
                                    }
                                    _ => {}
                                }
                            }
                        }
                        let Some(action) = tree_key_action(&evt) else {
                            return;
                        };
                        evt.prevent_default();
                        evt.stop_propagation();
                        match action {
                            TreeKeyAction::NavDown => {
                                let next_row = if let Some(sel) = focused_row() {
                                    if let Some(pos) = all_rows.iter().position(|r| r.id == sel.id) {
                                        all_rows.get(pos + 1).cloned()
                                    } else {
                                        all_rows.first().cloned()
                                    }
                                } else {
                                    all_rows.first().cloned()
                                };
                                if let Some(row) = next_row {
                                    if let Some(pos) = all_rows.iter().position(|r| r.id == row.id) {
                                        tree_scroll_row.set(pos.saturating_sub(6));
                                    }
                                    focused_row.set(Some(TreeSelection {
                                        id: row.id,
                                        collection_id: row.collection_id,
                                        kind: row.kind,
                                    }));
                                    let rid = row.id;
                                    let script = format!(
                                        r#"setTimeout(() => {{
                                            const el = document.getElementById("tree-row-" + {id});
                                            if (el) el.scrollIntoView({{ behavior: 'smooth', block: 'nearest' }});
                                        }}, 10);"#,
                                        id = serde_json::to_string(&rid.to_string()).unwrap_or_else(|_| "\"\"".into())
                                    );
                                    spawn(async move {
                                        let _ = document::eval(&script).await;
                                    });
                                }
                            }
                            TreeKeyAction::NavUp => {
                                let prev_row = if let Some(sel) = focused_row() {
                                    if let Some(pos) = all_rows.iter().position(|r| r.id == sel.id) {
                                        if pos > 0 {
                                            all_rows.get(pos - 1).cloned()
                                        } else {
                                            None
                                        }
                                    } else {
                                        all_rows.first().cloned()
                                    }
                                } else {
                                    all_rows.first().cloned()
                                };
                                if let Some(row) = prev_row {
                                    if let Some(pos) = all_rows.iter().position(|r| r.id == row.id) {
                                        tree_scroll_row.set(pos.saturating_sub(6));
                                    }
                                    focused_row.set(Some(TreeSelection {
                                        id: row.id,
                                        collection_id: row.collection_id,
                                        kind: row.kind,
                                    }));
                                    let rid = row.id;
                                    let script = format!(
                                        r#"setTimeout(() => {{
                                            const el = document.getElementById("tree-row-" + {id});
                                            if (el) el.scrollIntoView({{ behavior: 'smooth', block: 'nearest' }});
                                        }}, 10);"#,
                                        id = serde_json::to_string(&rid.to_string()).unwrap_or_else(|_| "\"\"".into())
                                    );
                                    spawn(async move {
                                        let _ = document::eval(&script).await;
                                    });
                                }
                            }
                            TreeKeyAction::NavRight => {
                                if let Some(sel) = focused_row() {
                                    let opens = all_rows.iter().any(|r| r.id == sel.id && (r.has_examples || matches!(r.kind, TreeRowKind::Collection | TreeRowKind::Folder)));
                                    if opens {
                                        if !expanded().contains(&sel.id) {
                                            let mut set = expanded();
                                            set.insert(sel.id);
                                            expanded.set(set);
                                            on_event.call(SidebarEvent::new(
                                                SidebarAction::ToggleExpand,
                                                Some(sel.id),
                                                Some(sel.collection_id),
                                            ));
                                        } else if let Some(pos) = all_rows.iter().position(|r| r.id == sel.id) {
                                            if let Some(child) = all_rows.get(pos + 1) {
                                                focused_row.set(Some(TreeSelection {
                                                    id: child.id,
                                                    collection_id: child.collection_id,
                                                    kind: child.kind.clone(),
                                                }));
                                            }
                                        }
                                    }
                                }
                            }
                            TreeKeyAction::NavLeft => {
                                if let Some(sel) = focused_row() {
                                    if !matches!(sel.kind, TreeRowKind::Example { .. }) && expanded().contains(&sel.id) {
                                        let mut set = expanded();
                                        set.remove(&sel.id);
                                        expanded.set(set);
                                        on_event.call(SidebarEvent::new(
                                            SidebarAction::ToggleExpand,
                                            Some(sel.id),
                                            Some(sel.collection_id),
                                        ));
                                    } else if let Some(parent_id) = paste_target_parent_id(&collections.read(), sel.id) {
                                        if let Some(parent_row) = all_rows.iter().find(|r| r.id == parent_id) {
                                            focused_row.set(Some(TreeSelection {
                                                id: parent_row.id,
                                                collection_id: parent_row.collection_id,
                                                kind: parent_row.kind.clone(),
                                            }));
                                        }
                                    }
                                }
                            }
                            TreeKeyAction::Delete => {
                                if let Some(sel) = focused_row() {
                                    on_event.call(SidebarEvent::new(
                                        SidebarAction::Delete,
                                        Some(sel.id),
                                        Some(sel.collection_id),
                                    ));
                                }
                            }
                            TreeKeyAction::Duplicate => {
                                if let Some(sel) = focused_row() {
                                    on_event.call(SidebarEvent::new(
                                        SidebarAction::Duplicate,
                                        Some(sel.id),
                                        Some(sel.collection_id),
                                    ));
                                }
                            }
                            TreeKeyAction::Copy => {
                                if let Some(sel) = focused_row() {
                                    on_event.call(SidebarEvent::new(
                                        SidebarAction::Copy,
                                        Some(sel.id),
                                        Some(sel.collection_id),
                                    ));
                                }
                            }
                            TreeKeyAction::Cut => {
                                if let Some(sel) = focused_row() {
                                    on_event.call(SidebarEvent::new(
                                        SidebarAction::Cut,
                                        Some(sel.id),
                                        Some(sel.collection_id),
                                    ));
                                }
                            }
                            TreeKeyAction::Undo => on_event.call(SidebarEvent::new(SidebarAction::UndoTree, None, None)),
                            TreeKeyAction::Paste => {
                                if let Some(sel) = focused_row() {
                                    if let Some(parent) =
                                        paste_target_parent_id(&collections.read(), sel.id)
                                    {
                                        on_event.call(SidebarEvent::new(
                                            SidebarAction::Paste,
                                            Some(parent),
                                            Some(sel.collection_id),
                                        ));
                                    }
                                }
                            }
                            TreeKeyAction::Rename => {
                                if let Some(sel) = focused_row() {
                                    let current = tree_row_name(&collections.read(), sel.id);
                                    renaming_id.set(Some(sel.id));
                                    rename_draft.set(current);
                                }
                            }
                            TreeKeyAction::Open => {
                                if let Some(sel) = focused_row() {
                                    let from_search = !search().trim().is_empty();
                                    if from_search {
                                        reveal_search_selection(
                                            &collections.read(),
                                            &mut expanded,
                                            &mut search,
                                            &mut tree_scroll_row,
                                            sel.id,
                                            &sel.kind,
                                        );
                                    }
                                    if matches!(sel.kind, TreeRowKind::Example { .. }) {
                                        on_event.call(SidebarEvent::new(
                                            SidebarAction::OpenExample,
                                            Some(sel.id),
                                            Some(sel.collection_id),
                                        ));
                                    } else if matches!(sel.kind, TreeRowKind::Request { .. }) {
                                        on_event.call(SidebarEvent::new(
                                            SidebarAction::SelectRequest,
                                            Some(sel.id),
                                            Some(sel.collection_id),
                                        ));
                                    } else if matches!(sel.kind, TreeRowKind::Collection) {
                                        if from_search || open_page != Some(sel.id) {
                                            on_event.call(SidebarEvent::new(
                                                SidebarAction::SelectCollection,
                                                Some(sel.id),
                                                Some(sel.collection_id),
                                            ));
                                        } else {
                                            let mut set = expanded();
                                            if set.contains(&sel.id) {
                                                set.remove(&sel.id);
                                            } else {
                                                set.insert(sel.id);
                                            }
                                            expanded.set(set);
                                            on_event.call(SidebarEvent::new(
                                                SidebarAction::ToggleExpand,
                                                Some(sel.id),
                                                Some(sel.collection_id),
                                            ));
                                        }
                                    } else if matches!(sel.kind, TreeRowKind::Folder) && !from_search {
                                        let mut set = expanded();
                                        if set.contains(&sel.id) {
                                            set.remove(&sel.id);
                                        } else {
                                            set.insert(sel.id);
                                        }
                                        expanded.set(set);
                                        on_event.call(SidebarEvent::new(
                                            SidebarAction::ToggleExpand,
                                            Some(sel.id),
                                            Some(sel.collection_id),
                                        ));
                                    }
                                }
                            }
                        }
                    },
                    if win_start > 0 {
                        div {
                            aria_hidden: "true",
                            style: "height: {win_start as f64 * TREE_ROW_PX}px; flex: none;",
                        }
                    }
                    {
                        let rows_guard = rows_memo.read();
                        let rendered_slice = &rows_guard[..rendered_len];
                        rsx! {
                            for (idx, row) in rendered_slice
                                .iter()
                                .enumerate()
                                .skip(win_start)
                                .take(win_end.saturating_sub(win_start))
                            {
                                {
                                    let row_id = row.id;
                                    let col_id = row.collection_id;
                                    let depth = row.depth as usize;
                                    let has_following_sibling = rendered_slice
                                        .get(idx + 1)
                                        .map(|next| (next.depth as usize) >= depth)
                                        .unwrap_or(false);
                            let name = row.name.clone();
                            let kind = row.kind.clone();
                            let favorite = row.favorite;
                            let row_icon = row.icon.clone();
                            let row_color = row.icon_color.clone();
                            let is_req = matches!(kind, TreeRowKind::Request { .. });
                            let is_col = matches!(kind, TreeRowKind::Collection);
                            let is_folder = matches!(kind, TreeRowKind::Folder);
                            let is_ex = matches!(kind, TreeRowKind::Example { .. });
                            let can_expand = is_col || is_folder || row.has_examples;
                            let row_active = if is_req {
                                active_request_id == Some(row_id)
                            } else {
                                open_page == Some(row_id)
                            };
                            let is_collapsed = !expanded().contains(&row_id);
                            let is_empty_open = (is_col || is_folder)
                                && !query_active
                                && !is_collapsed
                                && rendered_slice.get(idx + 1).is_none_or(|next| next.depth as usize <= depth);
                            let is_drop = drop_target() == Some(row_id);
                            // A request takes no children: what is dropped on it goes above it.
                            let can_drop = !is_ex;
                            let is_renaming = renaming_id() == Some(row_id);
                            let pad = 2 + (depth as i64) * 10;
                            let spec_drift = is_col && drifted_cols.contains(&row_id);
                            let label = if favorite {
                                format!("★ {name}")
                            } else if spec_drift {
                                format!("{name} • spec")
                            } else {
                                name.clone()
                            };
                            let kind_for_ctx = kind.clone();
                            let kind_for_tool = kind.clone();
                            let kind_for_click = kind.clone();

                            let is_selected_multi = selected_ids().contains(&row_id);
                            let mut row_class = String::from("tree-row");
                            if row_active {
                                row_class.push_str(" active");
                            }
                            if is_selected_multi {
                                row_class.push_str(" tree-selected-multi");
                            }
                            if is_drop && can_drop {
                                row_class.push_str(if is_req || (is_folder && drop_above()) { " drop-above" } else { " drop-target" });
                            }
                            if dragging() == Some(row_id) {
                                row_class.push_str(" dragging");
                            } else if dragging().is_some() {
                                row_class.push_str(" drop-row");
                            }
                            if focused_row().map(|s| s.id) == Some(row_id) {
                                row_class.push_str(" tree-selected");
                            }

                            rsx! {
                                div {
                                    key: "{row_id}",
                                    id: "tree-row-{row_id}",
                                    class: "{row_class}",
                                    style: "padding-left: {pad}px;",
                                    draggable: if !is_col && !is_ex { "true" } else { "false" },
                                    ondragstart: move |evt| {
                                        if !is_col && !is_ex {
                                            evt.stop_propagation();
                                            dragging.set(Some(row_id));
                                            let _ = evt.data.data_transfer().set_data(
                                                "text/plain",
                                                &row_id.to_string(),
                                            );
                                        }
                                    },
                                    ondragend: move |_| {
                                        dragging.set(None);
                                        drop_target.set(None);
                                    },
                                    ondragover: move |evt| {
                                        if can_drop {
                                            if let Some(src) = dragging() {
                                                let sel = selected_ids();
                                                let moves_too = sel.contains(&src) && sel.contains(&row_id);
                                                if src != row_id && !moves_too {
                                                    evt.prevent_default();
                                                    let above = is_folder && evt.element_coordinates().y < 5.0;
                                                    if drop_above() != above {
                                                        drop_above.set(above);
                                                    }
                                                    if drop_target() != Some(row_id) {
                                                        drop_target.set(Some(row_id));
                                                    }
                                                }
                                            }
                                        }
                                    },
                                    ondragleave: move |_| {
                                        if drop_target() == Some(row_id) {
                                            drop_target.set(None);
                                        }
                                    },
                                    ondrop: move |evt| {
                                        evt.prevent_default();
                                        evt.stop_propagation();
                                        if can_drop {
                                            if let Some(src) = dragging() {
                                                let sel = selected_ids();
                                                let many = sel.contains(&src) && sel.len() > 1;
                                                if is_req || (is_folder && drop_above()) {
                                                    let ids = if many { sel.into_iter().collect() } else { vec![src] };
                                                    on_event.call(SidebarEvent::batch(SidebarAction::MoveBefore, ids, Some(row_id)));
                                                    if many {
                                                        selected_ids.set(HashSet::new());
                                                    }
                                                } else if many {
                                                    let ids: Vec<Uuid> = sel.into_iter().collect();
                                                    on_event.call(SidebarEvent::batch(
                                                        SidebarAction::BatchMove,
                                                        ids,
                                                        Some(row_id),
                                                    ));
                                                    selected_ids.set(HashSet::new());
                                                } else {
                                                    on_event.call(SidebarEvent {
                                                        action: SidebarAction::MoveItem,
                                                        id: Some(src),
                                                        ids: vec![src],
                                                        collection_id: Some(col_id),
                                                        target_id: Some(row_id),
                                                        name: None,
                                                        sort_mode: None,
                                                    });
                                                }
                                            }
                                        }
                                        dragging.set(None);
                                        drop_target.set(None);
                                    },
                                    oncontextmenu: move |evt| {
                                        evt.prevent_default();
                                        evt.stop_propagation();
                                        let coords = evt.client_coordinates();
                                        let sel = selected_ids();
                                        if !sel.contains(&row_id) {
                                            selected_ids.set(HashSet::new());
                                        }
                                        focused_row.set(Some(TreeSelection {
                                            id: row_id,
                                            collection_id: col_id,
                                            kind: kind_for_ctx.clone(),
                                        }));
                                        ctx_menu.set(Some(ContextMenuState {
                                            x: coords.x,
                                            y: coords.y,
                                            kind: kind_for_ctx.clone(),
                                            id: row_id,
                                            collection_id: col_id,
                                        }));
                                    },
                                    if depth > 0 {
                                        div {
                                            class: "tree-guide-wrap",
                                            "aria-hidden": "true",
                                            for lvl in 0..depth {
                                                {
                                                    let line_x = 10 + (lvl as i64) * 14;
                                                    let is_last_level = lvl == depth - 1;
                                                    if is_last_level {
                                                        let branch_color = type_guide_color(&kind);
                                                        if has_following_sibling {
                                                            rsx! {
                                                                div {
                                                                    key: "branch-{lvl}",
                                                                    style: "display: contents;",
                                                                    span {
                                                                        class: "tree-guide-vertical",
                                                                        style: "left: {line_x}px; background-color: {branch_color};",
                                                                    }
                                                                    span {
                                                                        class: "tree-guide-arm",
                                                                        style: "left: {line_x}px; border-color: {branch_color};",
                                                                    }
                                                                }
                                                            }
                                                        } else {
                                                            rsx! {
                                                                span {
                                                                    key: "elbow-{lvl}",
                                                                    class: "tree-guide-elbow",
                                                                    style: "left: {line_x}px; border-color: {branch_color};",
                                                                }
                                                            }
                                                        }
                                                    } else {
                                                        let anc_color = ancestor_guide_color(lvl);
                                                        rsx! {
                                                            span {
                                                                key: "anc-{lvl}",
                                                                class: "tree-guide-vertical",
                                                                style: "left: {line_x}px; background-color: {anc_color};",
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    div {
                                        class: "tree-main",
                                        ondoubleclick: move |_| {
                                            if is_req {
                                                on_event.call(SidebarEvent::new(
                                                    SidebarAction::PinRequest,
                                                    Some(row_id),
                                                    Some(col_id),
                                                ));
                                            }
                                        },
                                        onclick: move |evt| {
                                                if is_renaming {
                                                    evt.stop_propagation();
                                                    return;
                                                }
                                                evt.stop_propagation();
                                                ctx_menu.set(None);

                                                let is_meta = evt.modifiers().meta() || evt.modifiers().ctrl();
                                                let is_shift = evt.modifiers().shift();
                                                let from_search = !search().trim().is_empty();

                                                if is_meta {
                                                    let mut set = selected_ids();
                                                    if set.contains(&row_id) {
                                                        set.remove(&row_id);
                                                    } else {
                                                        set.insert(row_id);
                                                    }
                                                    last_selected_id.set(Some(row_id));
                                                    selected_ids.set(set);
                                                    focused_row.set(Some(TreeSelection {
                                                        id: row_id,
                                                        collection_id: col_id,
                                                        kind: kind_for_click.clone(),
                                                    }));
                                                    return;
                                                } else if is_shift {
                                                    let mut set = selected_ids();
                                                    if let Some(last_id) = last_selected_id() {
                                                        let rows_ref = rows_memo.read();
                                                        let p1 = rows_ref.iter().position(|r| r.id == last_id);
                                                        let p2 = rows_ref.iter().position(|r| r.id == row_id);
                                                        if let (Some(a), Some(b)) = (p1, p2) {
                                                            let (start, end) = if a < b { (a, b) } else { (b, a) };
                                                            for r in &rows_ref[start..=end] {
                                                                set.insert(r.id);
                                                            }
                                                        } else {
                                                            set.insert(row_id);
                                                        }
                                                    } else {
                                                        set.insert(row_id);
                                                    }
                                                    last_selected_id.set(Some(row_id));
                                                    selected_ids.set(set);
                                                    focused_row.set(Some(TreeSelection {
                                                        id: row_id,
                                                        collection_id: col_id,
                                                        kind: kind_for_click.clone(),
                                                    }));
                                                    return;
                                                } else {
                                                    // Plain click clears multi-selection so clicking a request opens it directly.
                                                    // To toggle multi-selection, user clicks the row's checkbox or uses Cmd/Shift.
                                                    if !selected_ids().is_empty() {
                                                        selected_ids.set(HashSet::new());
                                                    }
                                                    last_selected_id.set(Some(row_id));
                                                }

                                                if from_search && !is_meta && !is_shift {
                                                    reveal_search_selection(
                                                        &collections.read(),
                                                        &mut expanded,
                                                        &mut search,
                                                        &mut tree_scroll_row,
                                                        row_id,
                                                        &kind_for_click,
                                                    );
                                                }

                                                focused_row.set(Some(TreeSelection {
                                                    id: row_id,
                                                    collection_id: col_id,
                                                    kind: kind_for_click.clone(),
                                                }));
                                                if is_req {
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::SelectRequest,
                                                        Some(row_id),
                                                        Some(col_id),
                                                    ));
                                                } else if is_ex {
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::OpenExample,
                                                        Some(row_id),
                                                        Some(col_id),
                                                    ));
                                                } else if is_col {
                                                    // First click opens the collection; on the open one it folds and unfolds.
                                                    let on_page = open_page == Some(row_id);
                                                    if from_search || !on_page {
                                                        let mut set = expanded();
                                                        set.insert(row_id);
                                                        expanded.set(set);
                                                        on_event.call(SidebarEvent::new(
                                                            SidebarAction::SelectCollection,
                                                            Some(row_id),
                                                            Some(col_id),
                                                        ));
                                                    } else {
                                                        let mut set = expanded();
                                                        if set.contains(&row_id) {
                                                            set.remove(&row_id);
                                                        } else {
                                                            set.insert(row_id);
                                                        }
                                                        expanded.set(set);
                                                        on_event.call(SidebarEvent::new(
                                                            SidebarAction::ToggleExpand,
                                                            Some(row_id),
                                                            Some(col_id),
                                                        ));
                                                    }
                                                } else if is_folder && !from_search {
                                                    let mut set = expanded();
                                                    if set.contains(&row_id) {
                                                        set.remove(&row_id);
                                                    } else {
                                                        set.insert(row_id);
                                                    }
                                                    expanded.set(set);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::ToggleExpand,
                                                        Some(row_id),
                                                        Some(col_id),
                                                    ));
                                                }
                                            },
                                        input {
                                            r#type: "checkbox",
                                            class: "tree-checkbox",
                                            checked: is_selected_multi,
                                            title: "Select item",
                                            onclick: move |evt| {
                                                evt.stop_propagation();
                                                let mut set = selected_ids();
                                                if set.contains(&row_id) {
                                                    set.remove(&row_id);
                                                } else {
                                                    set.insert(row_id);
                                                }
                                                last_selected_id.set(Some(row_id));
                                                selected_ids.set(set);
                                            },
                                        }
                                        span {
                                            class: "tree-glyph",
                                            onclick: move |evt| {
                                                if can_expand {
                                                    evt.stop_propagation();
                                                    let mut set = expanded();
                                                    if set.contains(&row_id) {
                                                        set.remove(&row_id);
                                                    } else {
                                                        set.insert(row_id);
                                                    }
                                                    expanded.set(set);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::ToggleExpand,
                                                        Some(row_id),
                                                        Some(col_id),
                                                    ));
                                                }
                                            },
                                            if can_expand {
                                                if is_collapsed {
                                                    super::icons::ActionIcon { name: "chevron-right", size: 14 }
                                                } else {
                                                    super::icons::ActionIcon { name: "chevron-down", size: 14 }
                                                }
                                            }
                                        }
                                        if is_col {
                                            super::icons::CollectionIcon {
                                                icon: row_icon,
                                                color: row_color,
                                                size: 16,
                                            }
                                        } else if is_folder {
                                            span {
                                                class: "tree-icon tree-icon-folder",
                                                title: "Folder",
                                                aria_hidden: "true",
                                            }
                                        } else if let TreeRowKind::Example { status } = kind {
                                            span {
                                                class: "tree-eg {status_class(status)}",
                                                title: "Example, status {status}",
                                                aria_label: "Example, status {status}",
                                                "eg"
                                            }
                                        } else if let TreeRowKind::Request { method, protocol } = kind {
                                            if protocol != RequestProtocol::Http {
                                                span { class: "method-badge method-{protocol.badge_class()}",
                                                    "{protocol.badge_label()}"
                                                }
                                            } else {
                                                span { class: "method-badge method-{method_class(method)}",
                                                    "{method.as_str()}"
                                                }
                                            }
                                        }
                                        if is_renaming {
                                            input {
                                                class: "tree-rename-input",
                                                value: "{rename_draft()}",
                                                autofocus: true,
                                                onclick: move |evt| evt.stop_propagation(),
                                                onmousedown: move |evt| evt.stop_propagation(),
                                                oninput: move |evt| {
                                                    rename_draft.set(evt.value());
                                                },
                                                onkeydown: move |evt| {
                                                    evt.stop_propagation();
                                                    match evt.key() {
                                                        Key::Enter => {
                                                            let raw = rename_draft();
                                                            let next = sanitize_item_name(&raw);
                                                            renaming_id.set(None);
                                                            rename_draft.set(String::new());
                                                            if !next.is_empty() {
                                                                on_event.call(SidebarEvent::rename(
                                                                    row_id, col_id, next,
                                                                ));
                                                            }
                                                        }
                                                        Key::Escape => {
                                                            renaming_id.set(None);
                                                            rename_draft.set(String::new());
                                                        }
                                                        _ => {}
                                                    }
                                                },
                                            }
                                        } else {
                                            {
                                                highlight_tree_label(&label, highlight_term)
                                            }
                                        }
                                    }
                                    if !is_renaming {
                                        if is_col || is_folder {
                                            button {
                                                class: "btn-icon tree-row-tool",
                                                r#type: "button",
                                                title: "Add request",
                                                aria_label: "Add request to {name}",
                                                onclick: move |evt| {
                                                    evt.stop_propagation();
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::NewRequest,
                                                        Some(row_id),
                                                        Some(col_id),
                                                    ));
                                                },
                                                super::icons::ActionIcon { name: "add", size: 14 }
                                            }
                                        }
                                        button {
                                            class: "btn-icon tree-row-tool",
                                            r#type: "button",
                                            title: "View more actions",
                                            aria_label: "More actions for {name}",
                                            aria_haspopup: "menu",
                                            onclick: move |evt| {
                                                evt.stop_propagation();
                                                let at = evt.client_coordinates();
                                                selected_ids.set(HashSet::new());
                                                ctx_menu.set(Some(ContextMenuState {
                                                    x: at.x,
                                                    y: at.y,
                                                    kind: kind_for_tool.clone(),
                                                    id: row_id,
                                                    collection_id: col_id,
                                                }));
                                            },
                                            super::icons::ActionIcon { name: "more", size: 14 }
                                        }
                                    }
                                }
                                if is_empty_open {
                                    div { class: "tree-empty",
                                        if is_col {
                                            strong { "Collection is empty" }
                                            p { "Add a request or folder to structure your API workflow." }
                                        } else {
                                            p { "This folder is empty." }
                                        }
                                        div { class: "tree-empty-tools",
                                            button {
                                                class: "btn btn-ghost btn-sm",
                                                onclick: move |_| on_event.call(SidebarEvent::new(SidebarAction::NewRequest, Some(row_id), Some(col_id))),
                                                "Add Request"
                                            }
                                            button {
                                                class: "btn btn-ghost btn-sm",
                                                onclick: move |_| {
                                                    let mut set = expanded();
                                                    set.insert(row_id);
                                                    expanded.set(set);
                                                    on_event.call(SidebarEvent::new(SidebarAction::NewFolder, Some(row_id), Some(col_id)));
                                                },
                                                "Add Folder"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        }
                        }
                    }
                    if win_end < rendered_len {
                        div {
                            aria_hidden: "true",
                            style: "height: {(rendered_len - win_end) as f64 * TREE_ROW_PX}px; flex: none;",
                        }
                    }
                    if truncated_search {
                        div { class: "tree-search-limit-notice",
                            "Showing first {MAX_SEARCH_RENDER} of {total_matches} matches. Refine query to narrow."
                        }
                    }
                }
            }
            } // .sidebar-collections
            } // collections_open
            } // show_collections
            if show_environments {
                SectionHead {
                    label: "Environments",
                    open: environments_open(),
                    on_toggle: move |_| environments_open.set(!environments_open()),
                    add_title: "New environment",
                    on_add: move |_| on_event.call(SidebarEvent::new(SidebarAction::NewEnvironment, None, None)),
                }
                if environments_open() {
                    div { class: "side-scroll side-envs",
                        if environments.read().is_empty() {
                            p { class: "hint", "No environments yet." }
                        }
                        button {
                            class: "side-row side-env side-env-main",
                            title: "Variables for every request in this workspace",
                            onclick: move |_| on_event.call(SidebarEvent::new(SidebarAction::OpenGlobals, None, None)),
                            super::icons::ActionIcon { name: "globe", size: 13 }
                            span { class: "side-row-label", "Globals" }
                        }
                        for env in environments.read().iter() {
                            {
                                let id = env.id;
                                let is_active = active_env_id == Some(id);
                                rsx! {
                                    div { key: "{id}", class: if open_page == Some(id) { "side-row side-env selected" } else { "side-row side-env" },
                                        button {
                                            class: "side-env-main",
                                            title: "Open {env.name}",
                                            ondoubleclick: move |_| on_event.call(SidebarEvent::new(
                                                SidebarAction::PinRequest,
                                                Some(id),
                                                None,
                                            )),
                                            onclick: move |_| on_event.call(SidebarEvent::new(
                                                SidebarAction::OpenEnvironment,
                                                Some(id),
                                                None,
                                            )),
                                            super::icons::EnvIcon {
                                                icon: env.icon.clone(),
                                                color: env.color.clone(),
                                                tier: super::icons::env_tier(&env.name),
                                                size: 13,
                                            }
                                            span { class: "side-row-label", "{env.name}" }
                                        }
                                        button {
                                            class: if is_active { "btn-icon side-env-check active" } else { "btn-icon side-env-check" },
                                            title: if is_active { "Active environment. Click to use none." } else { "Set as active environment" },
                                            aria_label: "Set active",
                                            aria_pressed: if is_active { "true" } else { "false" },
                                            onclick: move |_| on_event.call(SidebarEvent::new(
                                                SidebarAction::ActivateEnvironment,
                                                (!is_active).then_some(id),
                                                None,
                                            )),
                                            super::icons::ActionIcon { name: "check", size: 13 }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            super::workbench::items::ItemSections { hidden: hidden_sections.clone(), open_page, query: search() }
            if !show_collections && !show_environments {
                div { class: "side-empty",
                    p { "All sections are hidden. Turn one back on from the ⋯ menu." }
                }
            }
            } // Items tab

            if let Some(menu) = ctx_menu() {
                {
                    let mx = menu.x;
                    let my = menu.y;
                    let mid = menu.id;
                    let mcol = menu.collection_id;
                    let mkind = menu.kind.clone();
                    let is_empty_menu = mid.is_nil();
                    rsx! {
                        DismissBackdrop {
                            z_index: 900,
                            on_dismiss: move |_| ctx_menu.set(None),
                        }
                        div {
                            id: "sidebar-ctx-menu",
                            class: "ctx-menu",
                            style: "left: {mx}px; top: {my}px; visibility: hidden;",
                            onclick: move |evt| evt.stop_propagation(),
                            if is_empty_menu {
                                CtxMenuItem {
                                    label: "New Collection",
                                    onclick: move |_| {
                                        ctx_menu.set(None);
                                        on_event.call(SidebarEvent::new(
                                            SidebarAction::NewCollection,
                                            None,
                                            None,
                                        ));
                                    },
                                }
                            } else if selected_ids().len() > 1 {
                                {
                                    let sel_count = selected_ids().len();
                                    let sel_ids_del: Vec<Uuid> = selected_ids().into_iter().collect();
                                    let sel_ids_dup: Vec<Uuid> = selected_ids().into_iter().collect();
                                    let sel_ids_move: Vec<Uuid> = selected_ids().into_iter().collect();
                                    rsx! {
                                        CtxMenuItem {
                                            label: format!("Move ({sel_count} items) to..."),
                                            onclick: move |_| {
                                                ctx_menu.set(None);
                                                on_event.call(SidebarEvent::batch(
                                                    SidebarAction::BatchMove,
                                                    sel_ids_move.clone(),
                                                    None,
                                                ));
                                            },
                                        }
                                        CtxMenuItem {
                                            label: format!("Duplicate ({sel_count} items)"),
                                            shortcut: Some(label_duplicate()),
                                            onclick: move |_| {
                                                ctx_menu.set(None);
                                                on_event.call(SidebarEvent::batch(
                                                    SidebarAction::BatchDuplicate,
                                                    sel_ids_dup.clone(),
                                                    None,
                                                ));
                                                selected_ids.set(HashSet::new());
                                            },
                                        }
                                        CtxMenuItem {
                                            label: format!("Delete ({sel_count} items)"),
                                            shortcut: Some(label_delete()),
                                            danger: true,
                                            onclick: move |_| {
                                                ctx_menu.set(None);
                                                on_event.call(SidebarEvent::batch(
                                                    SidebarAction::BatchDelete,
                                                    sel_ids_del.clone(),
                                                    None,
                                                ));
                                                selected_ids.set(HashSet::new());
                                            },
                                        }
                                        CtxMenuItem {
                                            label: "Clear selection".to_string(),
                                            onclick: move |_| {
                                                ctx_menu.set(None);
                                                selected_ids.set(HashSet::new());
                                            },
                                        }
                                    }
                                }
                            } else {
                                match mkind {
                                    TreeRowKind::Collection => {
                                        rsx! {
                                            CtxMenuItem {
                                                label: "Open Overview",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::SelectCollection,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Run Collection…",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::RunCollection,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "New Request",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::NewRequest,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "New Folder",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::NewFolder,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Rename",
                                                shortcut: Some(label_rename().to_string()),
                                                onclick: move |_| {
                                                    let current = tree_row_name(&collections.read(), mid);
                                                    ctx_menu.set(None);
                                                    renaming_id.set(Some(mid));
                                                    rename_draft.set(current);
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Duplicate",
                                                shortcut: Some(label_duplicate()),
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Duplicate,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Favorite",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Favorite,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Sort Contents: Folders First (A → Z)",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::sort(
                                                        CollectionSortMode::FoldersFirstAsc,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Sort Contents: Name (A → Z)",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::sort(
                                                        CollectionSortMode::NameAsc,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Sort Contents: Name (Z → A)",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::sort(
                                                        CollectionSortMode::NameDesc,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Sort Contents: By Method",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::sort(
                                                        CollectionSortMode::MethodOrder,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Share",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Share,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "View documentation",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(SidebarAction::ViewDocs, Some(mid), Some(mcol)));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Comments",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Comment,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Pin to Overview",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::PinOverview,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Export",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::ExportCollection,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Export Static HTML Docs",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::ExportStaticDoc,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Export Swagger UI Docs",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::ExportSwaggerDoc,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Delete",
                                                shortcut: Some(label_delete()),
                                                danger: true,
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Delete,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                        }
                                    }
                                    TreeRowKind::Folder => {
                                        rsx! {
                                            CtxMenuItem {
                                                label: "New Request",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::NewRequest,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "View documentation",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(SidebarAction::ViewDocs, Some(mid), Some(mcol)));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Comments",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Comment,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "New Folder",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::NewFolder,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Rename",
                                                shortcut: Some(label_rename().to_string()),
                                                onclick: move |_| {
                                                    let current = tree_row_name(&collections.read(), mid);
                                                    ctx_menu.set(None);
                                                    renaming_id.set(Some(mid));
                                                    rename_draft.set(current);
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Duplicate",
                                                shortcut: Some(label_duplicate()),
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Duplicate,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Cut",
                                                shortcut: Some(label_cut()),
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Cut,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Copy",
                                                shortcut: Some(label_copy()),
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Copy,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Paste",
                                                shortcut: Some(label_paste()),
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    if let Some(parent) =
                                                        paste_target_parent_id(&collections.read(), mid)
                                                    {
                                                        on_event.call(SidebarEvent::new(
                                                            SidebarAction::Paste,
                                                            Some(parent),
                                                            Some(mcol),
                                                        ));
                                                    }
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Sort Folder: Folders First (A → Z)",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::sort(
                                                        CollectionSortMode::FoldersFirstAsc,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Sort Folder: Name (A → Z)",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::sort(
                                                        CollectionSortMode::NameAsc,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Sort Folder: Name (Z → A)",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::sort(
                                                        CollectionSortMode::NameDesc,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Sort Folder: By Method",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::sort(
                                                        CollectionSortMode::MethodOrder,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Delete",
                                                shortcut: Some(label_delete()),
                                                danger: true,
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Delete,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                        }
                                    }
                                    TreeRowKind::Example { .. } => {
                                        rsx! {
                                            CtxMenuItem {
                                                label: "Open",
                                                shortcut: Some(label_open().to_string()),
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(SidebarAction::OpenExample, Some(mid), Some(mcol)));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Rename",
                                                shortcut: Some(label_rename().to_string()),
                                                onclick: move |_| {
                                                    let current = tree_row_name(&collections.read(), mid);
                                                    ctx_menu.set(None);
                                                    renaming_id.set(Some(mid));
                                                    rename_draft.set(current);
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Duplicate",
                                                shortcut: Some(label_duplicate()),
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(SidebarAction::Duplicate, Some(mid), Some(mcol)));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Delete",
                                                shortcut: Some(label_delete()),
                                                danger: true,
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(SidebarAction::Delete, Some(mid), Some(mcol)));
                                                },
                                            }
                                        }
                                    }
                                    TreeRowKind::Request { .. } => {
                                        rsx! {
                                            CtxMenuItem {
                                                label: "Open",
                                                shortcut: Some(label_open().to_string()),
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::SelectRequest,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "View documentation",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(SidebarAction::ViewDocs, Some(mid), Some(mcol)));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Comments",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Comment,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Pin to Overview",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::PinOverview,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Rename",
                                                shortcut: Some(label_rename().to_string()),
                                                onclick: move |_| {
                                                    let current = tree_row_name(&collections.read(), mid);
                                                    ctx_menu.set(None);
                                                    renaming_id.set(Some(mid));
                                                    rename_draft.set(current);
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Duplicate",
                                                shortcut: Some(label_duplicate()),
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Duplicate,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Cut",
                                                shortcut: Some(label_cut()),
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Cut,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Copy",
                                                shortcut: Some(label_copy()),
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Copy,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Paste",
                                                shortcut: Some(label_paste()),
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    if let Some(parent) =
                                                        paste_target_parent_id(&collections.read(), mid)
                                                    {
                                                        on_event.call(SidebarEvent::new(
                                                            SidebarAction::Paste,
                                                            Some(parent),
                                                            Some(mcol),
                                                        ));
                                                    }
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Copy ID",
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::CopyId,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
                                            }
                                            CtxMenuItem {
                                                label: "Delete",
                                                shortcut: Some(label_delete()),
                                                danger: true,
                                                onclick: move |_| {
                                                    ctx_menu.set(None);
                                                    on_event.call(SidebarEvent::new(
                                                        SidebarAction::Delete,
                                                        Some(mid),
                                                        Some(mcol),
                                                    ));
                                                },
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

/// Strip display-only favorite markers; never persist ★ in stored names.
fn sanitize_item_name(name: &str) -> String {
    name.trim()
        .trim_start_matches('★')
        .trim()
        .trim_end_matches(" *")
        .trim()
        .to_string()
}

pub fn tree_row_name(collections: &[Collection], id: Uuid) -> String {
    flatten_collections_filtered(collections, &HashSet::new())
        .into_iter()
        .find(|r| r.id == id)
        .map(|r| r.name)
        .unwrap_or_else(|| "Item".into())
}

fn method_class(m: HttpMethod) -> &'static str {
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

fn status_class(status: u16) -> &'static str {
    match status {
        200..=299 => "status-2xx",
        300..=399 => "status-3xx",
        400..=499 => "status-4xx",
        500..=599 => "status-5xx",
        _ => "status-err",
    }
}

fn type_guide_color(kind: &TreeRowKind) -> &'static str {
    match kind {
        TreeRowKind::Example { .. } => "color-mix(in srgb, var(--text-muted) 45%, transparent)",
        TreeRowKind::Collection => "color-mix(in srgb, var(--accent) 45%, transparent)",
        TreeRowKind::Folder => "color-mix(in srgb, var(--warn) 45%, transparent)",
        TreeRowKind::Request { method, protocol } => {
            if *protocol != RequestProtocol::Http {
                match protocol {
                    RequestProtocol::WebSocket => "color-mix(in srgb, var(--proto-ws) 50%, transparent)",
                    RequestProtocol::Grpc => "color-mix(in srgb, var(--proto-grpc) 50%, transparent)",
                    RequestProtocol::Mqtt => "color-mix(in srgb, var(--proto-mqtt) 50%, transparent)",
                    RequestProtocol::Mcp => "color-mix(in srgb, var(--proto-mcp) 50%, transparent)",
                    RequestProtocol::Sse => "color-mix(in srgb, var(--proto-sse) 50%, transparent)",
                    RequestProtocol::GraphqlWs => "color-mix(in srgb, var(--proto-graphql-ws) 50%, transparent)",
                    RequestProtocol::SocketIo => "color-mix(in srgb, var(--proto-socketio) 50%, transparent)",
                    RequestProtocol::Http => "color-mix(in srgb, var(--method-get) 50%, transparent)",
                }
            } else {
                match method {
                    HttpMethod::Get => "color-mix(in srgb, var(--method-get) 50%, transparent)",
                    HttpMethod::Post => "color-mix(in srgb, var(--method-post) 50%, transparent)",
                    HttpMethod::Put => "color-mix(in srgb, var(--method-put) 50%, transparent)",
                    HttpMethod::Patch => "color-mix(in srgb, var(--method-patch) 50%, transparent)",
                    HttpMethod::Delete => "color-mix(in srgb, var(--method-delete) 50%, transparent)",
                    HttpMethod::Head => "color-mix(in srgb, var(--method-head) 50%, transparent)",
                    HttpMethod::Options => "color-mix(in srgb, var(--method-options) 50%, transparent)",
                }
            }
        }
    }
}

fn ancestor_guide_color(level: usize) -> &'static str {
    if level == 0 {
        "color-mix(in srgb, var(--accent) 26%, transparent)"
    } else {
        "color-mix(in srgb, var(--warn) 26%, transparent)"
    }
}

fn highlight_tree_label(label: &str, query: &str) -> Element {
    let q = query.trim();
    if q.is_empty() {
        return rsx! { span { class: "tree-label", "{label}" } };
    }
    // Fast path: ASCII substring matching without heap allocation
    if label.is_ascii() && q.is_ascii() {
        let lower_label = label.to_ascii_lowercase();
        let lower_q = q.to_ascii_lowercase();
        if let Some(idx) = lower_label.find(&lower_q) {
            let end = idx + q.len();
            let before = &label[..idx];
            let matched = &label[idx..end];
            let after = &label[end..];
            return rsx! {
                span { class: "tree-label",
                    "{before}"
                    mark { class: "tree-search-match", "{matched}" }
                    "{after}"
                }
            };
        }
    } else {
        let lower_label = label.to_lowercase();
        let lower_q = q.to_lowercase();
        if let Some(byte_idx) = lower_label.find(&lower_q) {
            let char_start = lower_label[..byte_idx].chars().count();
            let char_len = lower_q.chars().count();
            let mut chars = label.chars();
            let before: String = chars.by_ref().take(char_start).collect();
            let matched: String = chars.by_ref().take(char_len).collect();
            let after: String = chars.collect();
            return rsx! {
                span { class: "tree-label",
                    "{before}"
                    mark { class: "tree-search-match", "{matched}" }
                    "{after}"
                }
            };
        }
    }
    rsx! { span { class: "tree-label", "{label}" } }
}

/// Must equal the `.tree-row` height in postman.css.
const TREE_ROW_PX: f64 = 24.0;
const TREE_VIRTUAL_THRESHOLD: usize = 250;
const TREE_WINDOW_SPAN: usize = 140;
const TREE_BUCKET_STEP: usize = 40;

fn reveal_search_selection(
    collections: &[Collection],
    expanded: &mut Signal<HashSet<Uuid>>,
    search: &mut Signal<String>,
    tree_scroll_row: &mut Signal<usize>,
    row_id: Uuid,
    kind: &TreeRowKind,
) {
    let mut expand = ancestor_ids_for_tree_node(collections, row_id);
    if matches!(kind, TreeRowKind::Collection | TreeRowKind::Folder) && !expand.contains(&row_id) {
        expand.push(row_id);
    }
    let mut set = expanded();
    for id in expand {
        set.insert(id);
    }
    let collapsed = collapsed_except_expanded(collections, &set);
    expanded.set(set);
    search.set(String::new());
    let flat = flatten_collections_filtered(collections, &collapsed);
    if let Some(pos) = flat.iter().position(|r| r.id == row_id) {
        tree_scroll_row.set(pos.saturating_sub(6));
    }

    let script = format!(
        r#"setTimeout(() => {{
            const el = document.getElementById("tree-row-" + {id});
            if (el) el.scrollIntoView({{ behavior: 'smooth', block: 'nearest' }});
        }}, 30);"#,
        id = serde_json::to_string(&row_id.to_string()).unwrap_or_else(|_| "\"\"".into())
    );
    spawn(async move {
        let _ = document::eval(&script).await;
    });
}

// shortcut: window assumes 24px rows, rename field or a taller row drifts until the next scroll
fn tree_window(len: usize, anchor: usize) -> (usize, usize) {
    if len <= TREE_VIRTUAL_THRESHOLD {
        return (0, len);
    }
    let anchor = anchor.min(len - 1);
    let end = (anchor.saturating_sub(24) + TREE_WINDOW_SPAN).min(len);
    let start = end.saturating_sub(TREE_WINDOW_SPAN);
    (start, end)
}

#[component]
fn SectionHead(
    label: &'static str,
    open: bool,
    on_toggle: EventHandler<()>,
    add_title: &'static str,
    on_add: EventHandler<()>,
) -> Element {
    let chevron = if open { "chevron-down" } else { "chevron-right" };
    rsx! {
        div { class: "side-section-head",
            button {
                class: "side-section-toggle",
                aria_expanded: if open { "true" } else { "false" },
                onclick: move |_| on_toggle.call(()),
                super::icons::ActionIcon { name: chevron, size: 13 }
                span { class: "side-section-label", "{label}" }
            }
            button {
                class: "btn-icon side-section-add",
                title: add_title,
                aria_label: add_title,
                onclick: move |_| on_add.call(()),
                super::icons::ActionIcon { name: "add", size: 13 }
            }
        }
    }
}

#[component]
fn SidebarSearchInput(
    query_active: bool,
    rows: Memo<Vec<crate::core::TreeRow>>,
    mut focused_row: Signal<Option<TreeSelection>>,
    mut expanded: Signal<HashSet<Uuid>>,
    mut search: Signal<String>,
    mut tree_scroll_row: Signal<usize>,
    collections: Signal<Vec<Collection>>,
    on_search: EventHandler<String>,
    on_event: EventHandler<SidebarEvent>,
) -> Element {
    let mut draft = use_signal(|| search.peek().clone());
    let mut seq = use_signal(|| 0u64);

    rsx! {
        input {
            class: "sidebar-search",
            r#type: "search",
            placeholder: "Search",
            aria_label: "Search sidebar",
            title: "Search collections. Use folder: or req: to narrow it. ↑↓ move, Enter opens, Esc clears.",
            value: "{draft}",
            oninput: move |evt: Event<FormData>| {
                let val = evt.value();
                draft.set(val.clone());
                let next_seq = seq() + 1;
                seq.set(next_seq);
                if val.trim().is_empty() {
                    on_search.call(String::new());
                } else {
                    spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                        if seq() == next_seq {
                            on_search.call(val);
                        }
                    });
                }
            },
            onkeydown: move |evt: KeyboardEvent| {
                if evt.key() == Key::Escape {
                    draft.set(String::new());
                    seq.set(seq() + 1);
                    on_search.call(String::new());
                    return;
                }
                let rows_guard = rows.read();
                if !query_active || rows_guard.is_empty() {
                    return;
                }
                let cur_pos = focused_row()
                    .and_then(|sel| rows_guard.iter().position(|r| r.id == sel.id))
                    .unwrap_or(0);
                match evt.key() {
                    Key::ArrowDown => {
                        evt.prevent_default();
                        if let Some(row) = rows_guard.get((cur_pos + 1).min(rows_guard.len() - 1)) {
                            focused_row.set(Some(TreeSelection {
                                id: row.id,
                                collection_id: row.collection_id,
                                kind: row.kind.clone(),
                            }));
                            if let Some(pos) = rows_guard.iter().position(|r| r.id == row.id) {
                                tree_scroll_row.set(pos.saturating_sub(6));
                            }
                        }
                    }
                    Key::ArrowUp => {
                        evt.prevent_default();
                        let pick = if cur_pos == 0 {
                            rows_guard.first()
                        } else {
                            rows_guard.get(cur_pos - 1)
                        };
                        if let Some(row) = pick {
                            focused_row.set(Some(TreeSelection {
                                id: row.id,
                                collection_id: row.collection_id,
                                kind: row.kind.clone(),
                            }));
                            if let Some(pos) = rows_guard.iter().position(|r| r.id == row.id) {
                                tree_scroll_row.set(pos.saturating_sub(6));
                            }
                        }
                    }
                    Key::Enter => {
                        evt.prevent_default();
                        let sel = focused_row().or_else(|| {
                            rows_guard.first().map(|row| TreeSelection {
                                id: row.id,
                                collection_id: row.collection_id,
                                kind: row.kind.clone(),
                            })
                        });
                        let Some(sel) = sel else {
                            return;
                        };
                        reveal_search_selection(
                            &collections.read(),
                            &mut expanded,
                            &mut search,
                            &mut tree_scroll_row,
                            sel.id,
                            &sel.kind,
                        );
                        draft.set(String::new());
                        on_search.call(String::new());
                        match sel.kind {
                            TreeRowKind::Request { .. } => {
                                on_event.call(SidebarEvent::new(
                                    SidebarAction::SelectRequest,
                                    Some(sel.id),
                                    Some(sel.collection_id),
                                ));
                            }
                            TreeRowKind::Example { .. } => {
                                on_event.call(SidebarEvent::new(
                                    SidebarAction::OpenExample,
                                    Some(sel.id),
                                    Some(sel.collection_id),
                                ));
                            }
                            TreeRowKind::Collection => {
                                on_event.call(SidebarEvent::new(
                                    SidebarAction::SelectCollection,
                                    Some(sel.id),
                                    Some(sel.collection_id),
                                ));
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tree_window;

    #[test]
    fn short_tree_renders_every_row() {
        assert_eq!(tree_window(10, 0), (0, 10));
    }

    #[test]
    fn long_tree_keeps_a_window_around_the_anchor() {
        let (start, end) = tree_window(500, 200);
        assert!(start <= 200 && end > 200);
        assert!(end - start <= super::TREE_WINDOW_SPAN);
        assert_eq!(tree_window(500, 0).0, 0);
    }
}
