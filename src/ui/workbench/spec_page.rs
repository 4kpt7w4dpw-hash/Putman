//! Editor for OpenAPI documents: text with an outline, a form per operation, and the link to a
//! collection.

use std::collections::BTreeSet;

use dioxus::prelude::*;
use uuid::Uuid;

use super::items::{edit, get, Field, ItemPage, PageSwitch};
use super::state::WorkbenchState;
use crate::core::items::{ItemBody, Spec};
use crate::core::openapi::{self, Change, ChangeKind, OperationForm, ParamForm, ResponseForm};
use crate::core::Collection;
use crate::ui::code_editor::MultilineCodeField;
use crate::ui::icons::ActionIcon;
use crate::ui::{ModalShell, SelectMenu, SelectOption, ToastLevel};

fn edit_spec(st: WorkbenchState, id: Uuid, change: impl FnOnce(&mut Spec)) {
    edit(st, id, |i| {
        if let ItemBody::Spec(s) = &mut i.body {
            change(s);
        }
    });
}

/// Puts the caret on a line of the editor and scrolls it into view.
fn go_to_line(line: usize) {
    let script = format!(
        r#"(() => {{
            const t = document.querySelector('.spec-text textarea');
            if (!t) return;
            const lines = t.value.split('\n');
            const at = lines.slice(0, {line}).join('\n').length + ({line} ? 1 : 0);
            t.focus();
            t.setSelectionRange(at, at + (lines[{line}] || '').length);
            const h = parseFloat(getComputedStyle(t).lineHeight) || 18;
            t.scrollTop = Math.max(0, {line} * h - t.clientHeight / 3);
            t.dispatchEvent(new Event('scroll'));
        }})()"#
    );
    spawn(async move {
        let _ = document::eval(&script).await;
    });
}

/// Follows the `$ref` on the line of the caret.
fn go_to_reference(st: WorkbenchState, text: String) {
    spawn(async move {
        let caret = document::eval("const t = document.querySelector('.spec-text textarea'); return t ? t.value.slice(0, t.selectionStart).split('\\n').length - 1 : -1;").await;
        let line = caret.ok().and_then(|v| v.as_i64()).and_then(|n| usize::try_from(n).ok());
        let target = line.and_then(|n| text.lines().nth(n)).and_then(openapi::ref_on_line);
        match target.as_deref().and_then(|t| openapi::line_of(&text, t)) {
            Some(n) => go_to_line(n),
            None => st.notify("Put the caret on a line with $ref first", ToastLevel::Info),
        }
    });
}

#[component]
pub fn SpecPage(id: Uuid) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut part = use_signal(|| "text".to_string());
    let mut filter = use_signal(String::new);
    let mut picked = use_signal(|| None::<(String, String)>);
    let mut sync = use_signal(|| false);
    let text = use_memo(move || match get(st, id).map(|i| i.body) {
        Some(ItemBody::Spec(s)) => s.text,
        _ => String::new(),
    });
    let parsed = use_memo(move || openapi::parse(&text.read()));
    let Some(ItemBody::Spec(spec)) = get(st, id).map(|i| i.body) else { return rsx! {} };
    let empty = spec.text.trim().is_empty();
    let guard = parsed.read();
    let root = guard.as_ref().ok().filter(|r| r.is_object());
    let needle = filter().trim().to_lowercase();
    let rows: Vec<_> = root.map(openapi::outline).unwrap_or_default().into_iter().filter(|r| needle.is_empty() || r.label.to_lowercase().contains(&needle)).collect();
    let problems = root.map(openapi::problems).unwrap_or_default();
    let errors = problems.iter().filter(|p| p.error).count();
    let linked = spec.collection_id.and_then(|c| st.collections.read().iter().find(|x| x.id == c).map(|x| x.name.clone()));
    let is_json = spec.text.trim_start().starts_with('{');
    let visual = part() == "visual";
    let (to_convert, for_ref) = (spec.text.clone(), spec.text.clone());

    rsx! {
        ItemPage { id,
            actions: rsx! {
                PageSwitch {
                    value: part(),
                    options: [("text", "Code"), ("visual", "Visual"), ("problems", "Problems")].map(|(a, b)| (a.to_string(), b.to_string())).to_vec(),
                    on_change: move |v| part.set(v),
                }
                button { class: "btn btn-primary", disabled: root.is_none(), onclick: move |_| sync.set(true),
                    if linked.is_some() { "Sync with collection" } else { "Create collection" }
                }
            },
            div { class: "ws-bar",
                match guard.as_ref() {
                    _ if empty => rsx! { span { class: "hint", "Empty" } },
                    Err(e) => rsx! { span { class: "ws-tag err", role: "alert", "{e}" } },
                    Ok(_) if errors > 0 => rsx! { button { class: "ws-tag err", onclick: move |_| part.set("problems".into()), "{errors} error(s)" } },
                    Ok(_) => rsx! { span { class: "ws-tag ok", "Valid" } },
                }
                if let Some(c) = &linked { span { class: "hint", "Linked to {c}" } }
                div { class: "ws-row ws-push",
                    if part() == "text" {
                        button { class: "btn btn-ghost", title: "Jump to what the $ref on this line points to", onclick: move |_| go_to_reference(st, for_ref.clone()), "Go to $ref" }
                    }
                    button {
                        class: "btn btn-ghost",
                        disabled: root.is_none(),
                        title: "Comments are not kept",
                        onclick: move |_| match openapi::convert(&to_convert, !is_json) {
                            Ok(t) => edit_spec(st, id, |s| s.text = t),
                            Err(e) => st.notify(e, ToastLevel::Error),
                        },
                        if is_json { "Convert to YAML" } else { "Convert to JSON" }
                    }
                    button {
                        class: "btn btn-ghost",
                        onclick: move |_| {
                            spawn(async move {
                                let Some(f) = rfd::AsyncFileDialog::new().add_filter("OpenAPI", &["yaml", "yml", "json"]).pick_file().await else { return };
                                match String::from_utf8(f.read().await) {
                                    Ok(t) => edit_spec(st, id, |s| s.text = t),
                                    Err(_) => st.notify("The file is not UTF-8 text", ToastLevel::Error),
                                }
                            });
                        },
                        "Load a file…"
                    }
                }
            }
            if empty {
                div { class: "side-empty",
                    p { "Write an OpenAPI document, load one, or start from an example." }
                    button { class: "btn btn-secondary", onclick: move |_| edit_spec(st, id, |s| s.text = openapi::STARTER.into()), "Start from an example" }
                    if !st.collections.read().is_empty() {
                        SelectMenu {
                            aria_label: "Make a spec from a collection".to_string(),
                            value: String::new(),
                            on_change: move |v: String| {
                                let cols = st.collections.peek();
                                let Some(col) = cols.iter().find(|c| c.id.to_string() == v) else { return };
                                match openapi::from_collection(col) {
                                    Ok(t) => edit_spec(st, id, |s| { s.synced_text.clone_from(&t); s.text = t; s.collection_id = Some(col.id); }),
                                    Err(e) => st.notify(e, ToastLevel::Error),
                                }
                            },
                            options: std::iter::once(SelectOption::new("", "Make it from a collection…"))
                                .chain(st.collections.read().iter().map(|c| SelectOption::new(c.id.to_string(), c.name.clone())))
                                .collect::<Vec<_>>(),
                        }
                    }
                }
            }
            div { class: "ws-split",
                div { class: "ws-side",
                    input { class: "spec-filter", r#type: "text", placeholder: "Find in outline", aria_label: "Find in outline", value: "{filter}", oninput: move |e| filter.set(e.value()) }
                    if visual {
                        button { class: "btn btn-ghost", onclick: move |_| picked.set(None), ActionIcon { name: "add", size: 13 } "Add operation" }
                    }
                    for (i, r) in rows.iter().enumerate() {
                        {
                            let first = i == 0 || rows[i - 1].section != r.section;
                            let row = r.clone();
                            let here = visual && picked().is_some_and(|(p, m)| openapi::operation_pointer(&p, &m) == r.pointer);
                            rsx! {
                                div { key: "{r.pointer}",
                                    if first { div { class: "menu-category-header", "{r.section}" } }
                                    button {
                                        class: if here { "ws-list-row on" } else { "ws-list-row" },
                                        title: "{r.label}",
                                        onclick: move |_| {
                                            if visual && !row.method.is_empty() {
                                                picked.set(Some((row.label.clone(), row.method.clone())));
                                                return;
                                            }
                                            part.set("text".into());
                                            if let Some(n) = openapi::line_of(&text.peek(), &row.pointer) {
                                                go_to_line(n);
                                            }
                                        },
                                        if !r.method.is_empty() { span { class: "ws-method method-{r.method.to_lowercase()}", "{r.method}" } }
                                        span { class: "ws-clip", "{r.label}" }
                                    }
                                }
                            }
                        }
                    }
                }
                if part() == "text" {
                    div { class: "spec-text",
                        MultilineCodeField {
                            class: "body-editor",
                            value: spec.text.clone(),
                            numbered: true,
                            vars: Some(Default::default()),
                            on_change: move |t: String| edit_spec(st, id, |s| s.text = t),
                        }
                    }
                } else if visual {
                    div { class: "ws-body",
                        if let Some(root) = root {
                            {
                                let at = picked();
                                let form = at.as_ref().and_then(|(p, m)| openapi::read_operation(root, p, m)).unwrap_or_else(|| OperationForm {
                                    method: "GET".into(),
                                    path: "/".into(),
                                    responses: vec![ResponseForm { status: "200".into(), description: "Success".into(), ..Default::default() }],
                                    ..Default::default()
                                });
                                let key = at.as_ref().map(|(p, m)| format!("{m} {p}")).unwrap_or_default();
                                let at = at.filter(|(p, m)| openapi::read_operation(root, p, m).is_some());
                                rsx! {
                                    OperationEditor {
                                        key: "{key}",
                                        form,
                                        at,
                                        on_save: move |new: OperationForm| {
                                            let old = picked.peek().clone();
                                            let old = old.as_ref().map(|(p, m)| (p.as_str(), m.as_str()));
                                            match openapi::write_operation(&text.peek(), old, &new) {
                                                Ok(t) => {
                                                    edit_spec(st, id, |s| s.text = t);
                                                    picked.set(Some((new.path.trim().to_string(), new.method.clone())));
                                                    st.notify("Operation saved", ToastLevel::Success);
                                                }
                                                Err(e) => st.notify(e, ToastLevel::Error),
                                            }
                                        },
                                        on_remove: move |_| {
                                            let Some((p, m)) = picked.take() else { return };
                                            match openapi::remove_operation(&text.peek(), &p, &m) {
                                                Ok(t) => edit_spec(st, id, |s| s.text = t),
                                                Err(e) => st.notify(e, ToastLevel::Error),
                                            }
                                        },
                                    }
                                }
                            }
                        } else {
                            p { class: "hint", "Fix the errors in the code first." }
                        }
                    }
                } else {
                    div { class: "ws-body",
                        if let Err(e) = guard.as_ref() { p { class: "ws-error", "{e}" } }
                        if problems.is_empty() && root.is_some() { p { class: "hint", "No problems found." } }
                        for (i, p) in problems.iter().cloned().enumerate() {
                            button { key: "{i}", class: "ws-list-row",
                                onclick: move |_| {
                                    part.set("text".into());
                                    go_to_line(openapi::line_of(&text.peek(), &p.pointer).unwrap_or(0));
                                },
                                span { class: if p.error { "ws-dot err" } else { "ws-dot warn" } }
                                span { "{p.message}" }
                            }
                        }
                    }
                }
            }
            if sync() {
                SpecSync { id, spec: spec.clone(), on_close: move |_| sync.set(false) }
            }
        }
    }
}

#[component]
fn OperationEditor(form: OperationForm, at: Option<(String, String)>, on_save: EventHandler<OperationForm>, on_remove: EventHandler<()>) -> Element {
    let mut draft = use_signal(|| form.clone());
    let changed = *draft.read() != form;
    let d = draft();
    rsx! {
        div { class: "ws-row wrap spec-op-head",
            SelectMenu {
                aria_label: "Method".to_string(),
                value: d.method.clone(),
                on_change: move |v: String| draft.write().method = v,
                options: openapi::METHODS.iter().map(|m| SelectOption::new(m.to_uppercase(), m.to_uppercase())).collect::<Vec<_>>(),
            }
            input { class: "ws-grow ws-mono", r#type: "text", aria_label: "Path", placeholder: "/users/{{id}}", value: "{d.path}", oninput: move |e| draft.write().path = e.value() }
            button { class: "btn btn-primary", disabled: at.is_some() && !changed, onclick: move |_| on_save.call(draft()), if at.is_some() { "Save" } else { "Add operation" } }
            if at.is_some() { button { class: "btn btn-ghost", onclick: move |_| on_remove.call(()), "Delete" } }
        }
        p { class: "hint", "Saving writes the document anew, so comments in the YAML are lost." }
        Field { label: "Summary", input { r#type: "text", value: "{d.summary}", oninput: move |e| draft.write().summary = e.value() } }
        Field { label: "Description", textarea { value: "{d.description}", oninput: move |e| draft.write().description = e.value() } }
        div { class: "ws-row",
            Field { label: "Operation ID", input { r#type: "text", value: "{d.operation_id}", oninput: move |e| draft.write().operation_id = e.value() } }
            Field { label: "Tags, separated by commas", input { r#type: "text", value: "{d.tags}", oninput: move |e| draft.write().tags = e.value() } }
        }
        h3 { "Parameters" }
        table { class: "ws-pairs",
            thead { tr { th { "Name" } th { "In" } th { "Type" } th { "Required" } th { "Description" } th {} } }
            tbody {
                for (i, p) in d.parameters.iter().cloned().enumerate() {
                    tr { key: "{i}",
                        if p.reference.is_empty() {
                            td { input { r#type: "text", aria_label: "Name", value: "{p.name}", oninput: move |e| draft.write().parameters[i].name = e.value() } }
                            td { SelectMenu { aria_label: "In".to_string(), value: p.place.clone(), on_change: move |v: String| draft.write().parameters[i].place = v,
                                options: ["query", "path", "header", "cookie"].map(|v| SelectOption::new(v, v)).to_vec() } }
                            td { SelectMenu { aria_label: "Type".to_string(), value: p.kind.clone(), on_change: move |v: String| draft.write().parameters[i].kind = v,
                                options: ["", "string", "integer", "number", "boolean", "array", "object"].map(|v| SelectOption::new(v, if v.is_empty() { "From schema" } else { v })).to_vec() } }
                            td { class: "spec-center", input { r#type: "checkbox", aria_label: "Required", checked: p.required || p.place == "path", disabled: p.place == "path", onchange: move |e| draft.write().parameters[i].required = e.checked() } }
                            td { input { r#type: "text", aria_label: "Description", value: "{p.description}", oninput: move |e| draft.write().parameters[i].description = e.value() } }
                        } else {
                            td { colspan: "5", class: "spec-ref", "{p.name} · {p.reference}" }
                        }
                        td { class: "ws-pairs-x", button { class: "btn-icon", title: "Remove", aria_label: "Remove", onclick: move |_| { draft.write().parameters.remove(i); }, ActionIcon { name: "close", size: 12 } } }
                    }
                }
            }
        }
        button {
            class: "btn btn-ghost",
            onclick: move |_| draft.write().parameters.push(ParamForm { place: "query".into(), kind: "string".into(), ..Default::default() }),
            ActionIcon { name: "add", size: 13 }
            "Add parameter"
        }
        h3 { "Request body" }
        div { class: "ws-row",
            input { r#type: "text", aria_label: "Content type", placeholder: "application/json", value: "{d.body_type}", oninput: move |e| draft.write().body_type = e.value() }
            span { class: "hint", "Schema as JSON or YAML. Leave it empty for no body." }
        }
        textarea { class: "ws-area mono", spellcheck: "false", aria_label: "Body schema", value: "{d.body_schema}", oninput: move |e| draft.write().body_schema = e.value() }
        h3 { "Responses" }
        for (i, r) in d.responses.iter().cloned().enumerate() {
            div { key: "{i}", class: "ws-card mock-answer",
                div { class: "ws-row",
                    input { class: "mock-status", r#type: "text", aria_label: "Status", value: "{r.status}", oninput: move |e| draft.write().responses[i].status = e.value() }
                    if r.reference.is_empty() {
                        input { class: "ws-grow", r#type: "text", aria_label: "Description", placeholder: "Description", value: "{r.description}", oninput: move |e| draft.write().responses[i].description = e.value() }
                        input { r#type: "text", aria_label: "Content type", placeholder: "application/json", value: "{r.content_type}", oninput: move |e| draft.write().responses[i].content_type = e.value() }
                    } else {
                        code { class: "ws-grow", "{r.reference}" }
                    }
                    button { class: "btn-icon", title: "Remove response", aria_label: "Remove response", onclick: move |_| { draft.write().responses.remove(i); }, ActionIcon { name: "delete", size: 13 } }
                }
                if r.reference.is_empty() {
                    textarea { class: "ws-area mono", spellcheck: "false", aria_label: "Response schema", placeholder: "Schema as JSON or YAML", value: "{r.schema}", oninput: move |e| draft.write().responses[i].schema = e.value() }
                }
            }
        }
        button {
            class: "btn btn-ghost",
            onclick: move |_| draft.write().responses.push(ResponseForm { status: "400".into(), description: "Bad request".into(), ..Default::default() }),
            ActionIcon { name: "add", size: 13 }
            "Add response"
        }
    }
}

/// Shows what differs between the spec and its collection, and changes the side the user picks.
#[component]
fn SpecSync(id: Uuid, spec: Spec, on_close: EventHandler<()>) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut to_spec = use_signal(|| false);
    let mut skipped = use_signal(BTreeSet::<String>::new);
    let cols = st.collections.read();
    let col = cols.iter().find(|c| Some(c.id) == spec.collection_id);
    let Some(col) = col else {
        let made = openapi::to_collection(&spec.text);
        return rsx! {
            ModalShell { title: "Create collection", on_close,
                div { class: "ws-body",
                    match &made {
                        Err(e) => rsx! { p { class: "ws-error", "{e}" } },
                        Ok(c) => rsx! {
                            p { "“{c.name}” gets these requests, in one folder per tag. Later changes of the spec can be brought over from here." }
                            SpecPreview { collection: c.clone() }
                        },
                    }
                }
                div { class: "modal-actions",
                    button { class: "btn btn-secondary", onclick: move |_| on_close.call(()), "Cancel" }
                    button {
                        class: "btn btn-primary",
                        disabled: made.is_err(),
                        onclick: move |_| {
                            let Ok(c) = &made else { return };
                            let (mut st, c) = (st, c.clone());
                            let cid = c.id;
                            st.collections.write().push(c);
                            st.persist();
                            edit_spec(st, id, |s| { s.collection_id = Some(cid); s.synced_text = s.text.clone(); });
                            on_close.call(());
                            super::items::open(st, cid);
                        },
                        "Create collection"
                    }
                }
            }
        };
    };
    let changes = openapi::compare(&spec.text, col);
    let (list, problem): (Vec<Change>, Option<String>) = match changes {
        Ok(c) => (c, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let chosen: BTreeSet<String> = list.iter().map(Change::key).filter(|k| !skipped.read().contains(k)).collect();
    let name = col.name.clone();
    let count = chosen.len();
    // From the collection's side an operation missing there is one the spec would lose.
    let word = move |kind: ChangeKind| match (kind, to_spec()) {
        (ChangeKind::Added, false) | (ChangeKind::Removed, true) => ("ws-tag ok", "Add"),
        (ChangeKind::Removed, false) | (ChangeKind::Added, true) => ("ws-tag err", "Remove"),
        (ChangeKind::Changed, _) => ("ws-tag warn", "Change"),
    };
    rsx! {
        ModalShell { title: "Sync spec and collection", on_close,
            div { class: "ws-body",
                PageSwitch {
                    value: if to_spec() { "spec" } else { "collection" },
                    options: vec![("collection".to_string(), format!("Update “{name}”")), ("spec".to_string(), "Update the spec".to_string())],
                    on_change: move |v: String| to_spec.set(v == "spec"),
                }
                p { class: "hint",
                    if to_spec() { "The spec takes over what the collection has. Comments in the YAML are lost." }
                    else { "The collection takes over what the spec has. Scripts, tests, authorization and your values stay." }
                }
                if let Some(e) = problem { p { class: "ws-error", "{e}" } }
                else if list.is_empty() { p { "Both sides match." } }
                for c in list.iter() {
                    {
                        let key = c.key();
                        let (class, label) = word(c.kind);
                        let details = if to_spec() && c.kind == ChangeKind::Changed {
                            c.details.iter().map(|d| if let Some(r) = d.strip_prefix("New") { format!("Removed{r}") } else if let Some(r) = d.strip_prefix("Removed") { format!("New{r}") } else { d.clone() }).collect::<Vec<_>>()
                        } else { c.details.clone() };
                        rsx! {
                            label { key: "{key}", class: "ws-list-row",
                                input { r#type: "checkbox", checked: !skipped.read().contains(&key),
                                    onchange: move |e| skipped.with_mut(|s| if e.checked() { s.remove(&key); } else { s.insert(key.clone()); }) }
                                span { class, "{label}" }
                                span { class: "ws-method", "{c.method}" }
                                span { class: "ws-mono", "{c.path}" }
                                span { class: "ws-push ws-clip", title: details.join("\n"), {details.join(" · ")} }
                            }
                        }
                    }
                }
            }
            div { class: "modal-actions",
                button {
                    class: "btn btn-ghost",
                    title: "Keeps both, but they no longer follow each other",
                    onclick: move |_| { edit_spec(st, id, |s| s.collection_id = None); on_close.call(()); },
                    "Unlink"
                }
                button { class: "btn btn-secondary", onclick: move |_| on_close.call(()), "Cancel" }
                button {
                    class: "btn btn-primary",
                    disabled: count == 0,
                    onclick: move |_| {
                        let mut st = st;
                        let done = if to_spec() {
                            let cols = st.collections.peek();
                            let Some(col) = cols.iter().find(|c| Some(c.id) == spec.collection_id) else { return };
                            let done = openapi::update_from_collection(&spec.text, col, &chosen);
                            drop(cols);
                            done.map(|t| edit_spec(st, id, |s| { s.synced_text.clone_from(&t); s.text = t; }))
                        } else {
                            let done = st.collections.with_mut(|cols| {
                                let col = cols.iter_mut().find(|c| Some(c.id) == spec.collection_id).ok_or("The collection was deleted")?;
                                openapi::apply(&spec.text, col, &chosen)
                            });
                            done.map(|_| {
                                st.persist();
                                edit_spec(st, id, |s| s.synced_text = s.text.clone());
                            })
                        };
                        match done {
                            Ok(()) => on_close.call(()),
                            Err(e) => st.notify(e, ToastLevel::Error),
                        }
                    },
                    "Apply {count} change(s)"
                }
            }
        }
    }
}

#[component]
fn SpecPreview(collection: Collection) -> Element {
    let rows = crate::runtime::ordered_requests_with_folders(&collection);
    rsx! {
        div { class: "ws-list",
            for (folder, r) in rows {
                div { key: "{r.id}", class: "ws-list-row",
                    span { class: "ws-method", "{r.method}" }
                    span { class: "ws-clip", "{r.name}" }
                    span { class: "ws-push", "{folder}" }
                }
            }
        }
    }
}
