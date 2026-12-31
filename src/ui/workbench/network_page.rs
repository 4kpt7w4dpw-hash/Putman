//! API Network: a directory of public APIs, and the workspaces the team lists on its server.

use dioxus::prelude::*;

use super::items::{self, Field, PageSwitch, Tool, ToolPage};
use super::server_sync::{active_workspace, open_elsewhere};
use super::state::WorkbenchState;
use super::team_pages::{act, SignInFirst};
use crate::core::items::{ItemBody, Spec};
use crate::core::public_apis::{self, PublicApi};
use crate::core::sync_team::{self as team, NetworkEntry};
use crate::core::{import_auto_bundle, ImportBundle};
use crate::ui::icons::ActionIcon;
use crate::ui::markdown::Markdown;
use crate::ui::{SelectMenu, SelectOption, ToastLevel};

const PAGE: usize = 60;

#[component]
pub fn NetworkPage() -> Element {
    let st = use_context::<WorkbenchState>();
    let mut tab = use_signal(|| if st.server_account.peek().as_ref().is_some_and(|a| !a.workspaces.is_empty()) { "team" } else { "public" }.to_string());
    rsx! {
        ToolPage { tool: Tool::Network,
            PageSwitch { value: tab(), options: vec![("team".into(), "Private network".into()), ("public".into(), "Public APIs".into())], on_change: move |v| tab.set(v) }
            if tab() == "team" { PrivateNetwork {} } else { PublicNetwork {} }
        }
    }
}

// ------------------------------------------------------------------ Public

#[component]
fn PublicNetwork() -> Element {
    let mut fresh = use_signal(|| false);
    let mut search = use_signal(String::new);
    let mut category = use_signal(String::new);
    let mut shown = use_signal(|| PAGE);
    let mut open = use_signal(|| None::<PublicApi>);
    let list = use_resource(move || async move {
        let folder = crate::storage::JsonStore::base_data_root();
        let fresh = fresh();
        crate::core::live::runtime().spawn(async move { public_apis::load(&folder, fresh).await }).await.map_err(|e| e.to_string())?
    });
    if let Some(api) = open() {
        return rsx! {
            button { class: "link-btn", onclick: move |_| open.set(None), "← All APIs" }
            ApiView { api }
        };
    }
    let guard = list.read();
    let all = match &*guard {
        None => return rsx! { p { class: "hint", role: "status", "Loading the directory. The first time takes a moment." } crate::ui::loading::SkeletonBars { n: 6 } },
        Some(Err(e)) => return rsx! { div { class: "ws-empty", role: "alert", p { "{e}" } button { class: "btn btn-ghost", onclick: move |_| { let mut list = list; list.restart() }, "Try again" } } },
        Some(Ok(l)) => l,
    };
    let mut categories: Vec<&String> = all.iter().flat_map(|a| &a.categories).collect();
    categories.sort();
    categories.dedup();
    let options: Vec<SelectOption> = std::iter::once(SelectOption::new("", "Every category")).chain(categories.into_iter().map(|c| SelectOption::new(c.clone(), c.clone()))).collect();
    let needle = search().trim().to_lowercase();
    let mut found: Vec<&PublicApi> = all
        .iter()
        .filter(|a| category().is_empty() || a.categories.contains(&category()))
        .filter(|a| needle.is_empty() || a.title.to_lowercase().contains(&needle) || a.id.to_lowercase().contains(&needle) || a.description.to_lowercase().contains(&needle))
        .collect();
    // A hit in the name comes before one in the description.
    found.sort_by_key(|a| !needle.is_empty() && !a.title.to_lowercase().contains(&needle) && !a.id.to_lowercase().contains(&needle));
    let count = found.len();
    rsx! {
        div { class: "ws-row wrap",
            input { r#type: "text", class: "ws-search grow", placeholder: "Search public APIs", aria_label: "Search public APIs", value: "{search}", oninput: move |e| { search.set(e.value()); shown.set(PAGE) } }
            SelectMenu { value: category(), options, aria_label: "Category".to_string(), on_change: move |v: String| { category.set(v); shown.set(PAGE) } }
            button { class: "btn-icon", title: "Load the directory again", aria_label: "Load the directory again", onclick: move |_| { let mut list = list; if fresh() { list.restart() } else { fresh.set(true) } }, ActionIcon { name: "refresh", size: 13 } }
        }
        p { class: "hint", "{count} APIs from APIs.guru, a public directory of OpenAPI documents." }
        if count == 0 { p { class: "ws-empty", "No API matches." } }
        div { class: "ws-cards",
            for a in found.into_iter().take(shown()).cloned() {
                {
                    let tags = a.categories.join(", ");
                    let about: String = a.description.lines().next().unwrap_or_default().chars().take(140).collect();
                    rsx! {
                        button { key: "{a.id}", class: "ws-card", onclick: { let a = a.clone(); move |_| open.set(Some(a.clone())) },
                            strong { "{a.title}" }
                            span { class: "hint", "{a.id}" }
                            span { "{about}" }
                            span { class: "hint", "{tags}" }
                        }
                    }
                }
            }
        }
        if count > shown() { button { class: "btn btn-ghost", onclick: move |_| shown += PAGE, "Show more" } }
    }
}

/// One API: what it is, its requests, and a way to bring it into a workspace.
#[component]
fn ApiView(api: PublicApi) -> Element {
    let st = use_context::<WorkbenchState>();
    let address = api.spec.clone();
    let mut spec = use_resource(use_reactive!(|(address,)| async move {
        let work = async move {
            let text = public_apis::get(&address).await?;
            tokio::task::spawn_blocking(move || {
                let bundle = import_auto_bundle(&text).map_err(|e| e.to_string())?;
                Ok::<_, String>((text, bundle))
            })
            .await
            .map_err(|e| e.to_string())?
        };
        crate::core::live::runtime().spawn(work).await.map_err(|e| e.to_string())?
    }));
    let here = active_workspace(st).map(|w| w.id).unwrap_or_default();
    let mut target = use_signal(|| here.clone());
    let spaces: Vec<SelectOption> = std::iter::once(SelectOption::new("", "My Workspace"))
        .chain(st.server_account.read().iter().flat_map(|a| &a.workspaces).filter(|w| w.role.can_edit()).map(|w| SelectOption::new(w.id.clone(), w.name.clone())))
        .collect();
    let import = {
        let (title, here) = (api.title.clone(), here.clone());
        move |as_spec: bool| {
            let Some(Ok((text, bundle))) = spec.peek().clone() else { return };
            let pending = if as_spec { Pending::Spec { name: title.clone(), text } } else { Pending::Collections(bundle) };
            if target() == here {
                finish(st, pending);
            } else {
                st.import_after_switch.clone().set(Some(pending));
                open_elsewhere(st, &target(), None);
            }
        }
    };
    let as_spec = import.clone();
    let ready = matches!(&*spec.read(), Some(Ok(_)));
    let tags = api.categories.join(", ");
    rsx! {
        h2 { "{api.title}" }
        p { class: "hint", "{api.id}, version {api.version}" if !api.updated.is_empty() { ", updated {api.updated}" } if !tags.is_empty() { ". {tags}" } }
        div { class: "ws-row wrap",
            Field { label: "Use it in", SelectMenu { value: target(), options: spaces, aria_label: "Workspace".to_string(), on_change: move |v: String| target.set(v) } }
            button { class: "btn btn-send", disabled: !ready, onclick: move |_| import(false), "Add collection" }
            button { class: "btn btn-ghost", disabled: !ready, onclick: move |_| as_spec(true), "Add specification" }
            if !api.docs.is_empty() { a { class: "btn btn-ghost", href: "{api.docs}", target: "_blank", ActionIcon { name: "external", size: 13 } "Website" } }
        }
        Markdown { text: api.description.clone() }
        h3 { "Requests" }
        match &*spec.read() {
            None => rsx! { crate::ui::loading::SkeletonBars { n: 5 } },
            Some(Err(e)) => rsx! { div { class: "ws-empty", role: "alert", p { "The document of this API could not be read: {e}" } button { class: "btn btn-ghost", onclick: move |_| spec.restart(), "Try again" } } },
            Some(Ok((_, bundle))) => {
                let rows: Vec<(String, String, String)> = bundle.collections.iter().flat_map(crate::core::governance::requests).map(|r| (r.method.as_str().to_string(), r.name.clone(), r.url.clone())).collect();
                let n = rows.len();
                rsx! {
                    table { class: "ws-table", tbody {
                        for (i, (method, name, url)) in rows.into_iter().take(200).enumerate() {
                            tr { key: "{i}", td { span { class: "method-badge method-{method.to_lowercase()}", "{method}" } } td { "{name}" } td { class: "hint", "{url}" } }
                        }
                    } }
                    if n > 200 { p { class: "hint", "Showing 200 of {n}. All of them are added." } }
                }
            }
        }
    }
}

/// Something picked in the directory that goes into a workspace once it is open.
#[derive(Clone)]
pub enum Pending {
    Collections(ImportBundle),
    Spec { name: String, text: String },
}

pub fn finish(mut st: WorkbenchState, p: Pending) {
    match p {
        Pending::Collections(bundle) => {
            let first = bundle.collections.first().map(|c| c.id);
            let text = st.apply_import_bundle(bundle);
            st.notify(text, ToastLevel::Success);
            if let Some(id) = first {
                items::open(st, id);
            }
        }
        Pending::Spec { name, text } => {
            let id = items::add(st, name, ItemBody::Spec(Spec { text, ..Default::default() }));
            items::open(st, id);
        }
    }
}

// ------------------------------------------------------------------ Team

#[component]
fn PrivateNetwork() -> Element {
    let st = use_context::<WorkbenchState>();
    let signed_in = st.server_account.read().is_some();
    let mut search = use_signal(String::new);
    let mut group = use_signal(String::new);
    let mut asking = use_signal(|| None::<String>);
    let mut note = use_signal(String::new);
    let mut list = use_resource(move || async move { if signed_in { team::network().await } else { Ok(Vec::new()) } });
    if !signed_in {
        return rsx! { SignInFirst { what: "The private network lists the workspaces your team shows on its PutMan Server." } };
    }
    let guard = list.read();
    let all = match &*guard {
        None => return rsx! { crate::ui::loading::SkeletonBars { n: 5 } },
        Some(Err(e)) => return rsx! { p { class: "ws-empty", role: "alert", "{e}" } },
        Some(Ok(l)) => l,
    };
    let mut groups: Vec<String> = all.iter().flat_map(|e| e.groups.clone()).collect();
    groups.sort();
    groups.dedup();
    let options: Vec<SelectOption> = std::iter::once(SelectOption::new("", "Every group")).chain(groups.iter().map(|g| SelectOption::new(g.clone(), g.clone()))).collect();
    let needle = search().trim().to_lowercase();
    let found: Vec<NetworkEntry> = all
        .iter()
        .filter(|e| (group().is_empty() || e.groups.contains(&group())) && (e.name.to_lowercase().contains(&needle) || e.description.to_lowercase().contains(&needle)))
        .cloned()
        .collect();
    // Under the first group that has access; a workspace without a group comes last.
    let mut sections: std::collections::BTreeMap<(bool, String), Vec<NetworkEntry>> = Default::default();
    for e in found {
        let name = if group().is_empty() { e.groups.first().cloned() } else { Some(group()) };
        sections.entry((name.is_none(), name.unwrap_or_else(|| "Other workspaces".into()))).or_default().push(e);
    }
    let mut send = move |id: String| {
        let text = note.take();
        asking.set(None);
        act(st, async move { team::ask_access(&id, text.trim()).await }, move |()| {
            st.notify("The owners were asked for access", ToastLevel::Success);
            list.restart();
        });
    };
    rsx! {
        div { class: "ws-row wrap",
            input { r#type: "text", class: "ws-search grow", placeholder: "Search workspaces of the team", aria_label: "Search workspaces of the team", value: "{search}", oninput: move |e| search.set(e.value()) }
            if options.len() > 1 { SelectMenu { value: group(), options, aria_label: "Group".to_string(), on_change: move |v: String| group.set(v) } }
        }
        if sections.is_empty() { p { class: "ws-empty", "Nothing is listed. An owner lists a workspace under Workspaces, Details." } }
        for ((_, name), list) in sections {
            section { key: "{name}",
                h3 { "{name}" }
                div { class: "ws-cards",
                    for e in list {
                        {
                            let id = e.id.clone();
                            rsx! {
                                div { key: "{e.id}", class: "ws-card",
                                    div { class: "ws-card-head", strong { "{e.name}" } if e.role.is_none() { ActionIcon { name: "lock", size: 12 } } }
                                    if !e.description.is_empty() { span { "{e.description}" } }
                                    span { class: "hint", "Owned by {e.owners}" }
                                    if let Some(role) = e.role {
                                        div { class: "ws-row", span { class: "ws-pill", {role.label()} }
                                            button { class: "btn btn-tag ws-push", onclick: move |_| open_elsewhere(st, &id, None), "Open" } }
                                    } else if e.asked {
                                        span { class: "hint", "You asked for access. An owner has to answer." }
                                    } else if asking().as_ref() == Some(&e.id) {
                                        input { r#type: "text", placeholder: "Why you need it (optional)", aria_label: "Why you need it", value: "{note}", oninput: move |e| note.set(e.value()) }
                                        div { class: "ws-row", button { class: "btn btn-send", onclick: move |_| send(id.clone()), "Ask" } button { class: "btn btn-ghost", onclick: move |_| asking.set(None), "Cancel" } }
                                    } else {
                                        div { class: "ws-row", span { class: "hint", "You have no access" } button { class: "btn btn-tag ws-push", onclick: move |_| asking.set(Some(id.clone())), "Ask for access" } }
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
