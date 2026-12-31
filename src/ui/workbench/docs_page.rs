//! Documentation of a collection: read by folder and request, written in place, previewed and published.

use std::collections::HashMap;

use dioxus::prelude::*;
use uuid::Uuid;

use super::items::{self, Tool, ToolPage};
use super::state::WorkbenchState;
use super::team_pages::ShareAsk;
use crate::core::doc_gen::{doc_html, public_values, DocOptions};
use crate::core::{
    find_example_across, find_request_across, generate_snippet_resolved, snippet_languages, update_example_across, BodyMode, CollectionItem, Folder,
    KeyValue, RequestDraft, RequestProtocol, SavedExample, VariableContext,
};
use crate::ui::description_editor::DescriptionEditor;
use crate::ui::icons::ActionIcon;
use crate::ui::{SelectMenu, SelectOption, ToastLevel};

/// Opens the documentation of a collection, at one of its folders or requests.
pub fn open(st: WorkbenchState, collection: Uuid, at: Option<Uuid>) {
    st.docs_at.clone().set(Some((collection, at.unwrap_or(collection))));
    items::open_tool(st, Tool::Docs);
}

fn change_folder(items: &mut [CollectionItem], id: Uuid, f: &mut dyn FnMut(&mut Folder)) -> bool {
    items.iter_mut().any(|i| match i {
        CollectionItem::Folder(x) if x.id == id => {
            f(x);
            true
        }
        CollectionItem::Folder(x) => change_folder(&mut x.items, id, f),
        CollectionItem::Request(_) => false,
    })
}

fn change_request(items: &mut [CollectionItem], id: Uuid, f: &dyn Fn(&mut RequestDraft)) -> bool {
    items.iter_mut().any(|i| match i {
        CollectionItem::Request(r) if r.id == id => {
            f(r);
            true
        }
        CollectionItem::Folder(x) => change_request(&mut x.items, id, f),
        CollectionItem::Request(_) => false,
    })
}

/// Changes notes of a saved request, also in the tab that has it open.
fn edit_request(st: WorkbenchState, id: Uuid, f: impl Fn(&mut RequestDraft)) {
    let (mut cols, mut tabs, mut draft) = (st.collections, st.open_tabs, st.draft);
    cols.with_mut(|all| all.iter_mut().any(|c| change_request(&mut c.items, id, &f)));
    if tabs.peek().iter().any(|t| t.id == id) {
        tabs.with_mut(|all| all.iter_mut().filter(|t| t.id == id).for_each(&f));
    }
    if draft.peek().id == id {
        draft.with_mut(&f);
    }
    let mut st = st;
    st.persist();
}

fn edit_folder(st: WorkbenchState, id: Uuid, text: String) {
    st.collections.clone().with_mut(|all| all.iter_mut().any(|c| change_folder(&mut c.items, id, &mut |f| f.description = text.clone())));
    let mut st = st;
    st.persist();
}

fn find_folder(items: &[CollectionItem], id: Uuid) -> Option<&Folder> {
    items.iter().find_map(|i| match i {
        CollectionItem::Folder(f) if f.id == id => Some(f),
        CollectionItem::Folder(f) => find_folder(&f.items, id),
        CollectionItem::Request(_) => None,
    })
}

/// One line of the tree on the left.
#[derive(Clone, PartialEq)]
struct Line {
    id: Uuid,
    depth: usize,
    name: String,
    /// Method or protocol; empty for a folder.
    tag: String,
    class: String,
    described: bool,
}

fn lines(items: &[CollectionItem], depth: usize, out: &mut Vec<Line>) {
    for i in items {
        match i {
            CollectionItem::Folder(f) => {
                out.push(Line { id: f.id, depth, name: f.name.clone(), tag: String::new(), class: String::new(), described: !f.description.trim().is_empty() });
                lines(&f.items, depth + 1, out);
            }
            CollectionItem::Request(r) => {
                let (tag, class) = if r.protocol == RequestProtocol::Http {
                    (r.method.as_str().to_string(), super::method_class(r.method).to_string())
                } else {
                    (r.protocol.badge_label().to_string(), r.protocol.badge_class().to_string())
                };
                out.push(Line { id: r.id, depth, name: r.name.clone(), tag, class, described: !r.description.trim().is_empty() });
            }
        }
    }
}

#[component]
pub fn DocsPage() -> Element {
    let st = use_context::<WorkbenchState>();
    let mut at = st.docs_at;
    let mut query = use_signal(String::new);
    // The active environment at first; "" shows the names of the variables.
    let mut environment = use_signal(|| (*st.active_env_id.peek()).map(|e| e.to_string()).unwrap_or_default());
    let mut lang = st.snippet_lang;
    let cols = st.collections.read();
    let picked = at().and_then(|(c, n)| cols.iter().find(|x| x.id == c).map(|x| (x, n)));
    let Some((col, node)) = picked.or_else(|| cols.first().map(|c| (c, c.id))) else {
        return rsx! { ToolPage { tool: Tool::Docs, p { class: "ws-empty", "Documentation is made from collections. This workspace has none yet." } } };
    };
    let id = col.id;
    let envs = st.environments.read();
    let env = envs.iter().find(|e| e.id.to_string() == environment());
    let mut all = Vec::new();
    lines(&col.items, 0, &mut all);
    let (total, described) = (all.len(), all.iter().filter(|l| l.described).count());
    let q = query().trim().to_lowercase();
    if !q.is_empty() {
        all.retain(|l| !l.tag.is_empty() && (l.name.to_lowercase().contains(&q) || l.tag.to_lowercase() == q));
    }
    // What the link and the file show: shared values only, nothing that looks like a secret.
    let make = {
        let (col, language) = (col.clone(), lang());
        let environment = env.map(|e| (e.name.clone(), public_values(e)));
        use_callback(move |()| doc_html(&crate::core::collection_without_secrets(&col), &DocOptions { environment: environment.clone(), language: language.clone() }))
    };
    let title = col.name.clone();
    let file = format!("{} documentation.html", col.name);
    let publish = {
        let (title, file) = (title.clone(), file.clone());
        move |_| st.share.clone().set(Some(ShareAsk { kind: "docs", source: id.to_string(), title: title.clone(), content_type: "text/html", content: make.call(()), file_name: file.clone() }))
    };
    let vars = {
        let mut v = VariableContext { collection: col.variables_map(), ..Default::default() };
        if let Some(e) = env {
            v.environment = e.to_map();
        }
        // Read on screen by one person, but often on a shared one.
        for map in [&mut v.collection, &mut v.environment] {
            hide_secrets(map);
        }
        v
    };
    let shown = env.map(|_| vars);
    let folder = find_folder(&col.items, node).cloned();
    let request = find_request_across(std::slice::from_ref(col), node).map(|(_, r)| r.clone());
    rsx! {
        ToolPage {
            tool: Tool::Docs,
            fill: true,
            actions: rsx! {
                div { class: "ws-row ws-push",
                    button {
                        class: "btn btn-ghost", title: "Opens the page in the browser, as others will see it",
                        onclick: move |_| {
                            let path = std::env::temp_dir().join(format!("putman-docs-{id}.html"));
                            match std::fs::write(&path, make.call(())) {
                                Ok(()) => crate::core::open_browser_url(&path.display().to_string()),
                                Err(e) => st.notify(format!("Could not write the preview: {e}"), ToastLevel::Error),
                            }
                        },
                        ActionIcon { name: "eye", size: 13 } "Preview"
                    }
                    button { class: "btn btn-ghost", onclick: move |_| super::team_pages::save_text(st, file.clone(), make.call(())), ActionIcon { name: "export", size: 13 } "Save as file" }
                    button { class: "btn btn-ghost", onclick: move |_| items::open_tool(st, Tool::Sharing), ActionIcon { name: "link", size: 13 } "Links" }
                    button { class: "btn btn-primary", onclick: publish, "Publish" }
                }
            },
            div { class: "ws-row wrap docs-bar",
                SelectMenu {
                    value: id.to_string(), aria_label: "Collection".to_string(),
                    options: cols.iter().map(|c| SelectOption::new(c.id.to_string(), c.name.clone())).collect::<Vec<_>>(),
                    on_change: move |v: String| if let Ok(c) = Uuid::parse_str(&v) { at.set(Some((c, c))) },
                }
                SelectMenu {
                    value: environment(), aria_label: "Environment".to_string(),
                    options: std::iter::once(SelectOption::new("", "No environment")).chain(envs.iter().map(|e| SelectOption::new(e.id.to_string(), e.name.clone()))).collect::<Vec<_>>(),
                    on_change: move |v: String| environment.set(v),
                }
                SelectMenu {
                    value: lang(), aria_label: "Language of the code".to_string(),
                    options: snippet_languages().iter().map(|l| SelectOption::new(*l, *l)).collect::<Vec<_>>(),
                    on_change: move |v: String| lang.set(v),
                }
                span { class: "hint ws-push", "{described} of {total} described" }
            }
            div { class: "docs-split",
                nav { class: "docs-tree", aria_label: "Contents",
                    input { r#type: "search", aria_label: "Search requests", placeholder: "Search requests", value: "{query}", oninput: move |e| query.set(e.value()) }
                    button { class: if node == id { "docs-line active" } else { "docs-line" }, onclick: move |_| at.set(Some((id, id))), ActionIcon { name: "box", size: 13 } span { class: "ws-clip", "{title}" } }
                    for l in all {
                        button {
                            key: "{l.id}",
                            class: if node == l.id { "docs-line active" } else { "docs-line" },
                            style: "padding-left: {8 + (l.depth + 1) * 14}px;",
                            title: "{l.name}",
                            onclick: move |_| at.set(Some((id, l.id))),
                            if l.tag.is_empty() { ActionIcon { name: "folder", size: 13 } } else { span { class: "method-badge method-{l.class}", "{l.tag}" } }
                            span { class: "ws-clip", "{l.name}" }
                        }
                    }
                }
                article { class: "docs-main",
                    if let Some(r) = request {
                        RequestDocs { key: "{node}", request: r, vars: shown }
                    } else if let Some(f) = folder {
                        FolderDocs { key: "{node}", folder: f, collection: id }
                    } else {
                        h2 { key: "{id}", "{col.name}" }
                        DescriptionEditor {
                            id: "{id}", value: col.description.clone(), placeholder: "Describe this collection",
                            on_change: move |t: String| {
                                st.collections.clone().with_mut(|all| all.iter_mut().filter(|c| c.id == id).for_each(|c| c.description = t.clone()));
                                let mut st = st;
                                st.persist();
                            },
                        }
                        Inside { items: col.items.clone(), collection: id }
                    }
                }
            }
        }
    }
}

#[component]
fn FolderDocs(folder: Folder, collection: Uuid) -> Element {
    let st = use_context::<WorkbenchState>();
    let id = folder.id;
    rsx! {
        h2 { "{folder.name}" }
        DescriptionEditor { id: "{id}", value: folder.description.clone(), placeholder: "Describe this folder", on_change: move |t| edit_folder(st, id, t) }
        Inside { items: folder.items.clone(), collection }
    }
}

fn hide_secrets(map: &mut HashMap<String, String>) {
    for (k, v) in map.iter_mut() {
        if crate::core::cloud_sync::looks_like_secret_key(k) || v.starts_with("secret://") {
            *v = "•••".into();
        }
    }
}

/// What a folder holds, as links.
#[component]
fn Inside(items: Vec<CollectionItem>, collection: Uuid) -> Element {
    let mut at = use_context::<WorkbenchState>().docs_at;
    let mut all = Vec::new();
    for i in &items {
        // Only this level.
        match i {
            CollectionItem::Folder(f) => lines(&[CollectionItem::Folder(Folder { items: Vec::new(), ..f.clone() })], 0, &mut all),
            r => lines(std::slice::from_ref(r), 0, &mut all),
        }
    }
    rsx! {
        if all.is_empty() { p { class: "hint", "Nothing in here yet." } }
        for l in all {
            button {
                key: "{l.id}", class: "ws-list-row docs-inside", onclick: move |_| at.set(Some((collection, l.id))),
                if l.tag.is_empty() { ActionIcon { name: "folder", size: 13 } } else { span { class: "method-badge method-{l.class}", "{l.tag}" } }
                span { class: "ws-clip", "{l.name}" }
            }
        }
    }
}

/// Rows of the request a table shows and writes notes to.
#[derive(Clone, Copy, PartialEq)]
enum Rows {
    Path,
    Query,
    Headers,
    Form,
}

impl Rows {
    fn of(self, r: &mut RequestDraft) -> &mut Vec<KeyValue> {
        match self {
            Self::Path => &mut r.path_params,
            Self::Query => &mut r.params,
            Self::Headers => &mut r.headers,
            Self::Form => &mut r.body_urlencoded,
        }
    }
}

#[component]
fn RowDocs(request: Uuid, title: String, which: Rows, rows: Vec<KeyValue>, vars: Option<VariableContext>) -> Element {
    let st = use_context::<WorkbenchState>();
    if rows.iter().all(|r| r.key.trim().is_empty()) {
        return rsx! {};
    }
    let show = |t: &str| vars.as_ref().map_or_else(|| t.to_string(), |v| v.resolve_string(t));
    rsx! {
        h4 { "{title}" }
        table { class: "ws-table docs-rows",
            thead { tr { th { "Key" } th { "Value" } th { "Description" } } }
            tbody {
                for (i, r) in rows.iter().enumerate().filter(|(_, r)| !r.key.trim().is_empty()) {
                    tr { key: "{i}",
                        td { code { "{r.key}" } if !r.enabled { small { class: "hint", " optional" } } }
                        td { class: "ws-mono", "{show(&r.value)}" }
                        td {
                            input {
                                r#type: "text", aria_label: "Description of {r.key}", placeholder: "Describe it", value: "{r.description}",
                                onchange: move |e| edit_request(st, request, |d| if let Some(x) = which.of(d).get_mut(i) { x.description = e.value(); }),
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn RequestDocs(request: RequestDraft, vars: Option<VariableContext>) -> Element {
    let st = use_context::<WorkbenchState>();
    let id = request.id;
    let show = |t: &str| vars.as_ref().map_or_else(|| t.to_string(), |v| v.resolve_string(t));
    let http = request.protocol == RequestProtocol::Http;
    let code = if http { generate_snippet_resolved(&(st.snippet_lang)(), &request, vars.as_ref()) } else { String::new() };
    let body = match request.body_mode {
        BodyMode::None | BodyMode::Urlencoded => String::new(),
        BodyMode::FormData => request.body_formdata.iter().filter(|f| f.enabled && !f.key.is_empty()).map(|f| format!("{}: {}", f.key, if f.is_file { "(file)" } else { &f.value })).collect::<Vec<_>>().join("\n"),
        BodyMode::Graphql => format!("{}\n\n{}", request.graphql_query, request.graphql_variables).trim().to_string(),
        BodyMode::Binary => "(file)".to_string(),
        _ => request.body.clone(),
    };
    let (method, class) = if http { (request.method.as_str(), super::method_class(request.method)) } else { (request.protocol.badge_label(), request.protocol.badge_class()) };
    let form = if request.body_mode == BodyMode::Urlencoded { request.body_urlencoded.clone() } else { Vec::new() };
    rsx! {
        div { class: "ws-row",
            h2 { class: "ws-grow", "{request.name}" }
            button { class: "btn btn-ghost", onclick: move |_| items::open_request(st, id), "Open request" }
        }
        p { class: "docs-url", span { class: "method-badge method-{class}", "{method}" } code { "{show(&request.url)}" } }
        DescriptionEditor { id: "{id}", value: request.description.clone(), placeholder: "Describe this request", on_change: move |t: String| edit_request(st, id, |d| d.description = t.clone()) }
        RowDocs { request: id, title: "Path variables", which: Rows::Path, rows: request.path_params.clone(), vars: vars.clone() }
        RowDocs { request: id, title: "Query parameters", which: Rows::Query, rows: request.params.clone(), vars: vars.clone() }
        RowDocs { request: id, title: "Headers", which: Rows::Headers, rows: request.headers.clone(), vars: vars.clone() }
        RowDocs { request: id, title: "Body (urlencoded)", which: Rows::Form, rows: form, vars: vars.clone() }
        if !body.trim().is_empty() { h4 { "Body" } pre { class: "ws-output", "{show(&body)}" } }
        if http {
            div { class: "ws-row",
                h4 { class: "ws-grow", "Code" }
                button { class: "btn btn-ghost btn-sm", onclick: { let code = code.clone(); move |_| { crate::ui::copy_to_clipboard(&code); st.notify("Code copied", ToastLevel::Success); } }, "Copy" }
            }
            pre { class: "ws-output", "{code}" }
        }
        if !request.examples.is_empty() { h4 { "Examples" } }
        for e in request.examples.clone() {
            ExampleDocs { key: "{e.id}", example: e }
        }
    }
}

#[component]
fn ExampleDocs(example: SavedExample) -> Element {
    let st = use_context::<WorkbenchState>();
    let id = example.id;
    rsx! {
        details { class: "docs-example",
            summary { span { class: if example.status < 400 { "ws-dot ok" } else { "ws-dot err" } } "{example.status} {example.name}" }
            DescriptionEditor {
                id: "{id}", value: example.description.clone(), placeholder: "Describe this example",
                on_change: move |t: String| {
                    let mut st = st;
                    st.collections.with_mut(|cols| {
                        let found = find_example_across(cols, id).map(|(_, _, e)| e.clone());
                        if let Some(mut e) = found {
                            e.description = t.clone();
                            update_example_across(cols, e);
                        }
                    });
                    st.after_tree_change();
                    st.persist();
                },
            }
            pre { class: "ws-output", "{example.body}" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Collection;

    #[test]
    fn notes_reach_nested_folders_and_requests() {
        let mut inner = Folder::new("inner");
        let r = RequestDraft { name: "r".into(), ..Default::default() };
        let (fid, rid) = (inner.id, r.id);
        inner.items.push(CollectionItem::Request(r));
        let mut outer = Folder::new("outer");
        outer.items.push(CollectionItem::Folder(inner));
        let mut col = Collection::new("c");
        col.items.push(CollectionItem::Folder(outer));
        assert!(change_folder(&mut col.items, fid, &mut |f| f.description = "F".into()));
        assert!(change_request(&mut col.items, rid, &|r| r.description = "R".into()));
        assert!(!change_request(&mut col.items, Uuid::new_v4(), &|_| {}));
        let mut out = Vec::new();
        lines(&col.items, 0, &mut out);
        assert_eq!(out.iter().map(|l| (l.depth, l.described)).collect::<Vec<_>>(), [(0, false), (1, true), (2, true)]);
    }
}
