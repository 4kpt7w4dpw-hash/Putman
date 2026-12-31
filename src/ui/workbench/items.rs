//! Workspace items in the UI: loading, saving, the sidebar sections and which page shows an item.

use std::path::PathBuf;
use std::time::Duration;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use uuid::Uuid;

use super::state::WorkbenchState;
use crate::core::items::{self, Item, ItemBody, ItemKind};
use crate::ui::icons::ActionIcon;
use crate::ui::sidebar::{SidebarAction, SidebarEvent};
use crate::ui::{DismissBackdrop, ToastLevel};

/// Wait for a pause in typing before writing the file.
const SETTLE: Duration = Duration::from_millis(400);

/// Pages about the whole workspace. Each has one fixed id, like an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Overview,
    Agent,
    Network,
    Catalog,
    Insights,
    Reports,
    Governance,
    Integrations,
    Usage,
    Browser,
    Notifications,
    PullRequests,
    Sharing,
    SharedVault,
    Monitors,
    Docs,
}

impl Tool {
    pub const ALL: [Self; 16] = [
        Self::Overview,
        Self::Agent,
        Self::Network,
        Self::Catalog,
        Self::Insights,
        Self::Reports,
        Self::Governance,
        Self::Integrations,
        Self::Usage,
        Self::Browser,
        Self::Notifications,
        Self::PullRequests,
        Self::Sharing,
        Self::SharedVault,
        Self::Monitors,
        Self::Docs,
    ];

    pub fn id(self) -> Uuid {
        Uuid::from_u128(0x5c4e_d01e_0000_4000_8000_0000_0001_0000 + self as u128)
    }

    pub fn from_id(id: Uuid) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == id)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Agent => "Agent Mode",
            Self::Network => "API Network",
            Self::Catalog => "Service catalog",
            Self::Insights => "Insights",
            Self::Reports => "Reports",
            Self::Governance => "Governance",
            Self::Integrations => "Integrations",
            Self::Usage => "Plan and usage",
            Self::Browser => "Browser",
            Self::Notifications => "Notifications",
            Self::PullRequests => "Pull requests",
            Self::Sharing => "Shared links",
            Self::SharedVault => "Shared vault",
            Self::Monitors => "Monitors",
            Self::Docs => "Documentation",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Overview => "About this workspace, pinned items and recent changes",
            Self::Agent => "Ask an AI model to read and change this workspace",
            Self::Network => "Collections shared with the team or taken from the web",
            Self::Catalog => "Every service this workspace calls",
            Self::Insights => "Traffic, errors and response times per endpoint",
            Self::Reports => "Runs, documentation and test coverage",
            Self::Governance => "API rules and leaked secrets",
            Self::Integrations => "Send results to Slack, Teams or a webhook",
            Self::Usage => "What this workspace uses",
            Self::Browser => "Browse a website and record its requests",
            Self::Notifications => "Comments, mentions and failed runs",
            Self::PullRequests => "Review changes before they reach the main branch",
            Self::Sharing => "Links to documentation, collections and responses",
            Self::SharedVault => "Secrets the team may ask for",
            Self::Docs => "Read, write and publish the documentation of a collection",
            Self::Monitors => "Check an API on a schedule and get told when it fails",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Overview => "layers",
            Self::Agent => "sparkles",
            Self::Network => "globe",
            Self::Catalog => "server",
            Self::Insights => "activity",
            Self::Reports => "chart-bar",
            Self::Governance => "shield",
            Self::Integrations => "puzzle",
            Self::Usage => "card",
            Self::Browser => "external",
            Self::Notifications => "bell",
            Self::PullRequests => "workflow",
            Self::Sharing => "share",
            Self::SharedVault => "key",
            Self::Monitors => "heart-pulse",
            Self::Docs => "book-open",
        }
    }
}

pub fn root_of(st: WorkbenchState) -> PathBuf {
    PathBuf::from(&*st.data_root.peek())
}

/// Name shown to other people on comments and items.
pub fn me(st: WorkbenchState) -> String {
    st.server_account.peek().as_ref().map_or_else(|| "You".into(), |a| a.name.clone())
}

pub fn open(st: WorkbenchState, id: Uuid) {
    super::runs::open_page(st, id);
}

pub fn open_tool(st: WorkbenchState, tool: Tool) {
    open(st, tool.id());
}

/// Opens a saved request the way a click in the sidebar does.
pub fn open_request(mut st: WorkbenchState, id: Uuid) {
    st.ask.set(Some(SidebarEvent::new(SidebarAction::SelectRequest, Some(id), None)));
}

/// Shows a request tab that is already open.
pub fn focus_tab(mut st: WorkbenchState, id: Uuid) {
    let mut tabs = (st.open_tabs)();
    let cur = (st.draft)();
    if let Some(slot) = tabs.iter_mut().find(|t| t.id == cur.id) {
        *slot = cur;
    }
    let Some(next) = tabs.iter().find(|t| t.id == id).cloned() else { return };
    st.open_tabs.set(tabs);
    let shown = st.responses.peek().get(&id).cloned();
    st.response.set(shown);
    st.active_request_id.set(crate::core::find_request_across(&st.collections.peek(), id).map(|_| id));
    st.draft.set(next);
    st.editing_collection_id.set(None);
    st.hide_stage_pages();
}

/// Opens a call of the history in its own tab. The tab takes the id of the entry: opening it again
/// returns to that tab, and saving never overwrites the request it was sent from.
pub fn open_history(mut st: WorkbenchState, entry: crate::core::HistoryEntry) {
    let mut tabs = (st.open_tabs)();
    let cur = (st.draft)();
    if let Some(slot) = tabs.iter_mut().find(|t| t.id == cur.id) {
        *slot = cur;
    }
    let next = tabs.iter().find(|t| t.id == entry.id).cloned().unwrap_or_else(|| {
        let mut d = entry.draft;
        d.id = entry.id;
        tabs.push(d.clone());
        d
    });
    st.open_tabs.set(tabs);
    let shown = st.responses.peek().get(&next.id).cloned();
    st.response.set(shown);
    st.draft.set(next);
    st.active_request_id.set(None);
    st.editing_collection_id.set(None);
    st.hide_stage_pages();
}

/// Reads the items again, for example after a sync. Edits not written yet win.
pub fn reload(mut st: WorkbenchState) {
    let root = root_of(st);
    if root.as_os_str().is_empty() {
        return;
    }
    let mut fresh = items::load(&root);
    for id in st.items_dirty.peek().iter() {
        if let Some(mine) = st.items.peek().iter().find(|i| i.id == *id) {
            fresh.retain(|i| i.id != *id);
            fresh.push(mine.clone());
        }
    }
    if fresh != *st.items.peek() {
        st.items.set(fresh);
    }
}

pub fn get(st: WorkbenchState, id: Uuid) -> Option<Item> {
    st.items.read().iter().find(|i| i.id == id).cloned()
}

/// All items `pick` accepts, with their id and name.
pub fn list<T>(st: WorkbenchState, pick: impl Fn(&ItemBody) -> Option<&T>) -> Vec<(Uuid, String, T)>
where
    T: Clone + 'static,
{
    st.items.read().iter().filter_map(|i| Some((i.id, i.name.clone(), pick(&i.body)?.clone()))).collect()
}

fn write(mut st: WorkbenchState, id: Uuid) {
    st.items_dirty.write().remove(&id);
    let Some(item) = st.items.peek().iter().find(|i| i.id == id).cloned() else { return };
    match items::save(&root_of(st), &item) {
        Ok(()) => super::server_sync::note_saved(st, true),
        Err(e) => st.notify(format!("Could not save {}: {e}", item.name), ToastLevel::Error),
    }
}

/// Changes an item and saves it once the user pauses.
pub fn edit(mut st: WorkbenchState, id: Uuid, change: impl FnOnce(&mut Item)) {
    let at = chrono::Utc::now();
    let changed = st.items.with_mut(|all| {
        let Some(item) = all.iter_mut().find(|i| i.id == id) else { return false };
        change(item);
        item.updated_at = at;
        true
    });
    if !changed {
        return;
    }
    st.items_dirty.write().insert(id);
    let has_tab = st.page_tabs.peek().iter().any(|(p, _)| *p == id);
    st.pin_page(has_tab.then_some(id));
    spawn_forever(async move {
        tokio::time::sleep(SETTLE).await;
        let last = st.items.peek().iter().find(|i| i.id == id).map(|i| i.updated_at);
        if last == Some(at) {
            write(st, id);
        }
    });
}

/// Writes what is still waiting, for example before the workspace changes.
pub fn flush(st: WorkbenchState) {
    let waiting: Vec<Uuid> = st.items_dirty.peek().iter().copied().collect();
    waiting.into_iter().for_each(|id| write(st, id));
}

pub fn add(mut st: WorkbenchState, name: impl Into<String>, body: ItemBody) -> Uuid {
    let item = Item { owner: me(st), ..Item::new(name, body) };
    let id = item.id;
    st.items.write().push(item);
    write(st, id);
    id
}

/// New item of a kind, opened in its own tab.
pub fn create(mut st: WorkbenchState, kind: ItemKind) -> Uuid {
    let base = format!("New {}", kind.label().to_lowercase());
    let taken: Vec<String> = st.items.peek().iter().map(|i| i.name.clone()).collect();
    let name = (1..)
        .map(|n| if n == 1 { base.clone() } else { format!("{base} {n}") })
        .find(|n| !taken.contains(n))
        .unwrap_or(base);
    let id = add(st, name, kind.empty_body());
    st.page_tabs.write().push((id, false));
    open(st, id);
    id
}

pub fn duplicate(st: WorkbenchState, id: Uuid) {
    if let Some(item) = get(st, id) {
        open(st, add(st, format!("{} copy", item.name), item.body));
    }
}

pub fn delete(mut st: WorkbenchState, id: Uuid) {
    if let Err(e) = items::remove(&root_of(st), id) {
        st.notify(format!("Could not delete: {e}"), ToastLevel::Error);
        return;
    }
    st.items_dirty.write().remove(&id);
    st.items.write().retain(|i| i.id != id);
    st.close_page(id);
    super::server_sync::note_saved(st, true);
}

/// The one item of a kind that exists once per workspace.
pub fn single<T: Clone + Default + 'static>(st: WorkbenchState, pick: impl Fn(&ItemBody) -> Option<&T>) -> T {
    st.items.read().iter().find_map(|i| pick(&i.body)).cloned().unwrap_or_default()
}

/// Edits that item, creating it the first time.
pub fn edit_single(st: WorkbenchState, name: &str, empty: ItemBody, change: impl FnOnce(&mut ItemBody)) {
    let kind = std::mem::discriminant(&empty);
    let found = st.items.peek().iter().find(|i| std::mem::discriminant(&i.body) == kind).map(|i| i.id);
    let id = found.unwrap_or_else(|| add(st, name, empty));
    edit(st, id, |i| change(&mut i.body));
}

// ------------------------------------------------------------------ Sidebar

/// Sections for every kind that has items.
#[component]
pub fn ItemSections(hidden: Vec<String>, open_page: Option<Uuid>, query: String) -> Element {
    let st = use_context::<WorkbenchState>();
    let needle = query.trim().to_lowercase();
    let all = st.items.read();
    let sections: Vec<(ItemKind, Vec<(Uuid, String)>)> = ItemKind::ALL
        .into_iter()
        .filter(|k| !hidden.iter().any(|h| h == k.key()))
        .map(|k| {
            let rows = all
                .iter()
                .filter(|i| i.kind() == Some(k) && (needle.is_empty() || i.name.to_lowercase().contains(&needle)))
                .map(|i| (i.id, i.name.clone()))
                .collect();
            (k, rows)
        })
        .filter(|(_, rows): &(_, Vec<_>)| !rows.is_empty())
        .collect();
    rsx! {
        for (kind, rows) in sections {
            ItemSection { key: "{kind.key()}", kind, rows, open_page }
        }
        if !hidden.iter().any(|h| h == TOOLS) { ToolSection { open_page, needle } }
    }
}

/// Section of the sidebar with the pages of [`Tool`], as kept in the list of hidden sections.
pub const TOOLS: &str = "tools";

#[component]
fn ToolSection(open_page: Option<Uuid>, needle: String) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut open_section = use_signal(|| false);
    let rows: Vec<Tool> = Tool::ALL.into_iter().filter(|t| needle.is_empty() || t.title().to_lowercase().contains(&needle)).collect();
    if rows.is_empty() {
        return rsx! {};
    }
    let open = open_section() || !needle.is_empty();
    let chevron = if open { "chevron-down" } else { "chevron-right" };
    rsx! {
        div { class: "side-section-head",
            button {
                class: "side-section-toggle", aria_expanded: if open { "true" } else { "false" }, onclick: move |_| open_section.toggle(),
                ActionIcon { name: chevron, size: 13 }
                span { class: "side-section-label", "Tools" }
            }
        }
        if open {
            div { class: "side-scroll side-envs",
                for t in rows {
                    div { key: "{t.title()}", class: if open_page == Some(t.id()) { "side-row side-env selected" } else { "side-row side-env" },
                        button {
                            class: "side-env-main", title: t.hint(), onclick: move |_| open_tool(st, t),
                            ActionIcon { name: t.icon(), size: 14 }
                            span { class: "side-row-label", "{t.title()}" }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn ItemSection(kind: ItemKind, rows: Vec<(Uuid, String)>, open_page: Option<Uuid>) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut open_section = use_signal(|| true);
    let mut menu = use_signal(|| None::<Uuid>);
    let mut renaming = use_signal(|| None::<(Uuid, String)>);
    let mut confirm = use_signal(|| false);
    let chevron = if open_section() { "chevron-down" } else { "chevron-right" };
    let add_title = format!("New {}", kind.label().to_lowercase());
    rsx! {
        div { class: "side-section-head",
            button {
                class: "side-section-toggle",
                aria_expanded: if open_section() { "true" } else { "false" },
                onclick: move |_| open_section.toggle(),
                ActionIcon { name: chevron, size: 13 }
                span { class: "side-section-label", "{kind.plural()}" }
            }
            button {
                class: "btn-icon side-section-add",
                title: "{add_title}",
                aria_label: "{add_title}",
                onclick: move |_| {
                    create(st, kind);
                },
                ActionIcon { name: "add", size: 13 }
            }
        }
        if open_section() {
            div { class: "side-scroll side-envs",
                for (id, name) in rows {
                    div { key: "{id}", class: if open_page == Some(id) { "side-row side-env selected" } else { "side-row side-env" },
                        if renaming().is_some_and(|(r, _)| r == id) {
                            input {
                                class: "side-item-rename",
                                r#type: "text",
                                aria_label: "Name",
                                autofocus: true,
                                value: "{name}",
                                onmounted: move |e| async move {
                                    let _ = e.set_focus(true).await;
                                },
                                oninput: move |e| renaming.set(Some((id, e.value()))),
                                onkeydown: move |e| match e.key() {
                                    Key::Enter => {
                                        e.stop_propagation();
                                        if let Some((_, text)) = renaming.take().filter(|(_, t)| !t.trim().is_empty()) {
                                            edit(st, id, |i| i.name = text.trim().to_string());
                                        }
                                    }
                                    Key::Escape => renaming.set(None),
                                    _ => {}
                                },
                                onblur: move |_| renaming.set(None),
                            }
                        } else {
                            button {
                                class: "side-env-main",
                                title: "Open {name}",
                                ondoubleclick: move |_| {
                                    let mut st = st;
                                    st.pin_page(Some(id));
                                },
                                onclick: move |_| open(st, id),
                                ActionIcon { name: kind.icon(), size: 13 }
                                span { class: "side-row-label", "{name}" }
                            }
                            div { class: "sidebar-sort-wrap",
                                button {
                                    class: "btn-icon side-env-check",
                                    title: "More actions",
                                    aria_label: "More actions",
                                    onclick: move |e| {
                                        e.stop_propagation();
                                        confirm.set(false);
                                        menu.set(Some(id));
                                    },
                                    ActionIcon { name: "more", size: 13 }
                                }
                                if menu() == Some(id) {
                                    DismissBackdrop { z_index: 890, on_dismiss: move |_| menu.set(None) }
                                    div { class: "sidebar-sort-popover side-item-menu",
                                        button {
                                            class: "menu-item",
                                            onclick: {
                                                let name = name.clone();
                                                move |_| {
                                                    menu.set(None);
                                                    renaming.set(Some((id, name.clone())));
                                                }
                                            },
                                            "Rename"
                                        }
                                        button {
                                            class: "menu-item",
                                            onclick: move |_| {
                                                menu.set(None);
                                                duplicate(st, id);
                                            },
                                            "Duplicate"
                                        }
                                        button {
                                            class: "menu-item danger",
                                            onclick: move |_| {
                                                if confirm() {
                                                    menu.set(None);
                                                    delete(st, id);
                                                } else {
                                                    confirm.set(true);
                                                }
                                            },
                                            if confirm() { "Delete for good?" } else { "Delete" }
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

// ------------------------------------------------------------------ Shared parts of pages

/// Frame of an item page: name, actions, content.
#[component]
pub fn ItemPage(id: Uuid, #[props(default = VNode::empty())] actions: Element, children: Element) -> Element {
    let st = use_context::<WorkbenchState>();
    let Some(item) = get(st, id) else { return rsx! {} };
    let icon = item.kind().map_or("box", ItemKind::icon);
    rsx! {
        div { class: "item-page ws-page",
            div { class: "item-page-head",
                ActionIcon { name: icon, size: 15 }
                input {
                    class: "env-page-name",
                    r#type: "text",
                    aria_label: "Name",
                    value: "{item.name}",
                    oninput: move |e| edit(st, id, |i| i.name = e.value()),
                }
                {actions}
            }
            {children}
        }
    }
}

/// Frame of a workspace-wide page.
#[component]
pub fn ToolPage(
    tool: Tool,
    #[props(default = VNode::empty())] actions: Element,
    /// The page has its own scrolling parts and takes the whole space.
    #[props(default)]
    fill: bool,
    children: Element,
) -> Element {
    rsx! {
        div { class: "item-page ws-page",
            div { class: "item-page-head",
                ActionIcon { name: tool.icon(), size: 15 }
                span { class: "item-page-name", "{tool.title()}" }
                {actions}
            }
            if fill { {children} } else { div { class: "ws-body", {children} } }
        }
    }
}

#[component]
pub fn Field(label: String, #[props(default)] hint: String, children: Element) -> Element {
    rsx! {
        label { class: "ws-field",
            span { class: "ws-field-label", "{label}" }
            {children}
            if !hint.is_empty() {
                span { class: "hint", "{hint}" }
            }
        }
    }
}

/// Buttons that switch between parts of a page.
#[component]
pub fn PageSwitch(value: String, options: Vec<(String, String)>, on_change: EventHandler<String>) -> Element {
    rsx! {
        div { class: "segmented", role: "tablist",
            for (key, label) in options {
                button {
                    key: "{key}",
                    class: if key == value { "segment active" } else { "segment" },
                    role: "tab",
                    aria_selected: if key == value { "true" } else { "false" },
                    onclick: move |_| on_change.call(key.clone()),
                    "{label}"
                }
            }
        }
    }
}

/// Editable list of name and value pairs. An empty row waits at the end.
#[component]
pub fn PairTable(
    pairs: Vec<(String, String)>,
    #[props(default = "Key".to_string())] key_label: String,
    #[props(default = "Value".to_string())] value_label: String,
    on_change: EventHandler<Vec<(String, String)>>,
) -> Element {
    let mut rows = pairs.clone();
    rows.push(Default::default());
    let last = rows.len() - 1;
    let set = move |mut all: Vec<(String, String)>| {
        while all.last().is_some_and(|(k, v)| k.is_empty() && v.is_empty()) {
            all.pop();
        }
        on_change.call(all);
    };
    rsx! {
        table { class: "ws-pairs",
            thead { tr { th { "{key_label}" } th { "{value_label}" } th {} } }
            tbody {
                for (i, (k, v)) in rows.iter().cloned().enumerate() {
                    tr { key: "{i}",
                        td {
                            input {
                                r#type: "text",
                                aria_label: "{key_label}",
                                placeholder: "{key_label}",
                                value: "{k}",
                                oninput: {
                                    let rows = rows.clone();
                                    move |e: Event<FormData>| {
                                        let mut all = rows.clone();
                                        all[i].0 = e.value();
                                        set(all);
                                    }
                                },
                            }
                        }
                        td {
                            input {
                                r#type: "text",
                                aria_label: "{value_label}",
                                placeholder: "{value_label}",
                                value: "{v}",
                                oninput: {
                                    let rows = rows.clone();
                                    move |e: Event<FormData>| {
                                        let mut all = rows.clone();
                                        all[i].1 = e.value();
                                        set(all);
                                    }
                                },
                            }
                        }
                        td { class: "ws-pairs-x",
                            if i != last {
                                button {
                                    class: "btn-icon",
                                    title: "Remove",
                                    aria_label: "Remove",
                                    onclick: {
                                        let rows = rows.clone();
                                        move |_| {
                                            let mut all = rows.clone();
                                            all.remove(i);
                                            set(all);
                                        }
                                    },
                                    ActionIcon { name: "close", size: 12 }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Which page shows an item.
#[component]
pub fn ItemRouter(id: Uuid, kind: ItemKind) -> Element {
    match kind {
        ItemKind::Spec => rsx! { super::spec_page::SpecPage { id } },
        ItemKind::Flow => rsx! { super::flow_page::FlowPage { id } },
        ItemKind::Kafka => rsx! { super::kafka_page::KafkaPage { id } },
        ItemKind::Package => rsx! { super::package_page::PackagePage { id } },
        ItemKind::Mock => rsx! { super::mock_page::MockPage { id } },
        ItemKind::Simulation => rsx! { super::mock_page::SimulationPage { id } },
        ItemKind::Dataset => rsx! { super::data_page::DatasetPage { id } },
        ItemKind::DataRequest => rsx! { super::data_page::DataRequestPage { id } },
        ItemKind::AiRequest => rsx! { super::ai_request_page::AiRequestPage { id } },
    }
}

#[component]
pub fn ToolRouter(tool: Tool) -> Element {
    match tool {
        Tool::Browser => rsx! { super::browse_page::BrowsePage {} },
        Tool::Overview => rsx! { super::home::OverviewPage {} },
        Tool::Sharing => rsx! { super::team_pages::SharingPage {} },
        Tool::SharedVault => rsx! { super::team_pages::SharedVaultPage {} },
        Tool::PullRequests => rsx! { super::team_pages::PullsPage {} },
        Tool::Notifications => rsx! { super::team_pages::NotificationsPage {} },
        Tool::Docs => rsx! { super::docs_page::DocsPage {} },
        Tool::Monitors => rsx! { super::monitors::MonitorsPage {} },
        Tool::Integrations => rsx! { super::integrations::IntegrationsPage {} },
        Tool::Insights => rsx! { super::insights::InsightsPage {} },
        Tool::Catalog => rsx! { super::insights::CatalogPage {} },
        Tool::Reports => rsx! { super::insights::ReportsPage {} },
        Tool::Governance => rsx! { super::governance_page::GovernancePage {} },
        Tool::Network => rsx! { super::network_page::NetworkPage {} },
        Tool::Usage => rsx! { super::team_pages::UsagePage {} },
        Tool::Agent => rsx! { super::agent::AgentPage {} },
    }
}
