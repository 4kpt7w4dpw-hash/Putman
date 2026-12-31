//! Collection page → Tools: features Postman has no page for (pinned environment, OpenAPI file,
//! documentation export, CRUD generator).

use dioxus::prelude::*;
use uuid::Uuid;

use super::{SelectMenu, SelectOption};
use crate::core::{
    generate_crud_folder, mark_collection_spec_synced, reconcile_openapi3_collection, Collection,
    Environment,
};
use crate::ui::loading::Spinner;

#[component]
pub fn CollectionTools(collection: Collection, environments: Vec<Environment>, on_change: EventHandler<Collection>) -> Element {
    let mut exporting_docs = use_signal(|| false);
    let mut exporting_swagger = use_signal(|| false);
    let mut copied_docs = use_signal(|| false);
    let mut copied_swagger = use_signal(|| false);
    let mut status_toast = use_signal(String::new);
    let mut crud_base_url = use_signal(|| "{{baseUrl}}".to_string());
    let mut crud_resource = use_signal(String::new);
    let mut crud_id_param = use_signal(|| "id".to_string());
    let mut crud_status = use_signal(String::new);
    let mut live_col = use_signal(|| collection.clone());
    if *live_col.peek() != collection {
        live_col.set(collection.clone());
    }

    rsx! {
        div { class: "col-editor-section",
            label { class: "col-field-label", "Pinned environment" }
            p { class: "hint",
                "When this collection is selected, switch to the pinned environment automatically."
            }
            SelectMenu {
                class: "input-select".to_string(),
                value: collection.pinned_environment_id.map(|id| id.to_string()).unwrap_or_default(),
                on_change: move |val: String| {
                    let mut c = live_col.peek().clone();
                    c.pinned_environment_id = if val.is_empty() {
                        None
                    } else if let Ok(id) = Uuid::parse_str(&val) {
                        Some(id)
                    } else {
                        c.pinned_environment_id
                    };
                    live_col.set(c.clone());
                    on_change.call(c);
                },
                options: std::iter::once(SelectOption::new("", "None (use global env)"))
                    .chain(environments.iter().map(|e| SelectOption::new(e.id.to_string(), e.name.clone())))
                    .collect::<Vec<_>>(),
            }

            label { class: "col-field-label", "OpenAPI spec (local)" }
            p { class: "hint",
                "Watch `openapi.yaml` on disk. Sidebar shows • spec when the file changed since last sync."
            }
            input {
                class: "input-text",
                value: "{collection.openapi_spec_path}",
                placeholder: "/path/to/openapi.yaml",
                oninput: move |evt| {
                    let mut c = live_col.peek().clone();
                    c.openapi_spec_path = evt.value();
                    live_col.set(c.clone());
                    on_change.call(c);
                }
            }
            button {
                class: "btn btn-secondary btn-sm",
                style: "margin-top: 8px;",
                disabled: collection.openapi_spec_path.trim().is_empty(),
                onclick: move |_| {
                    let mut c = live_col.peek().clone();
                    let path = c.openapi_spec_path.trim().to_string();
                    if path.is_empty() {
                        return;
                    }
                    match std::fs::read_to_string(&path) {
                        Ok(text) => {
                            match reconcile_openapi3_collection(&mut c, &text) {
                                Ok((added, _preserved)) => {
                                    mark_collection_spec_synced(&mut c);
                                    live_col.set(c.clone());
                                    on_change.call(c);
                                    if added > 0 {
                                        status_toast.set(format!("synced spec — {added} request(s) added"));
                                    } else {
                                        status_toast.set("spec in sync".into());
                                    }
                                }
                                Err(e) => status_toast.set(format!("openapi sync: {e:?}")),
                            }
                        }
                        Err(e) => status_toast.set(format!("read spec: {e}")),
                    }
                },
                "Sync from OpenAPI"
            }
            if !status_toast().is_empty() {
                p { class: "hint", "{status_toast()}" }
            }

            div { class: "col-doc-export-card", style: "margin-top: 16px; padding: 14px 16px; background: var(--bg-surface-elevated); border: var(--glass-border); border-radius: var(--radius-md); display: flex; justify-content: space-between; align-items: center;",
                div {
                    h4 { class: "col-doc-export-title",
                        super::icons::ActionIcon { name: "globe", size: 15 }
                        span { "Zero-Cloud Interactive Documentation" }
                    }
                    p { class: "hint", style: "margin: 0;", "Export standalone, single-file HTML documentation with interactive cURL, Python, TS, and Rust code samples. Zero Postman cloud required." }
                }
                div { class: "col-doc-export-actions",
                    button {
                        class: "btn btn-primary",
                        style: "white-space: nowrap;",
                        disabled: exporting_docs(),
                        onclick: move |_| {
                            if exporting_docs() {
                                return;
                            }
                            exporting_docs.set(true);
                            let collection = live_col.peek().clone();
                            spawn(async move {
                                let html = crate::core::generate_static_doc_html(&collection);
                                let safe_name: String = collection
                                    .name
                                    .chars()
                                    .map(|ch| if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' { ch.to_ascii_lowercase() } else { '-' })
                                    .collect();
                                let filename = format!("{safe_name}-docs.html");
                                let script = format!(
                                    r#"
                                    const blob = new Blob([{}], {{ type: 'text/html' }});
                                    const url = URL.createObjectURL(blob);
                                    const a = document.createElement('a');
                                    a.href = url;
                                    a.download = {};
                                    document.body.appendChild(a);
                                    a.click();
                                    document.body.removeChild(a);
                                    URL.revokeObjectURL(url);
                                    "#,
                                    serde_json::to_string(&html).unwrap_or_else(|_| "\"\"".into()),
                                    serde_json::to_string(&filename).unwrap_or_else(|_| "\"docs.html\"".into())
                                );
                                let _ = document::eval(&script).await;
                                exporting_docs.set(false);
                            });
                        },
                        if exporting_docs() {
                            Spinner { class: "spinner-sm".to_string() }
                            span { style: "margin-left: 6px;", "Exporting…" }
                        } else {
                            "Export HTML Docs"
                        }
                    }
                    button {
                        class: if copied_docs() { "btn btn-ghost btn-copy-curl copied" } else { "btn btn-ghost" },
                        r#type: "button",
                        title: "Copy static HTML documentation to clipboard",
                        onclick: move |_| {
                            let collection = live_col.peek().clone();
                            let html = crate::core::generate_static_doc_html(&collection);
                            crate::ui::copy_to_clipboard(&html);
                            copied_docs.set(true);
                            spawn(async move {
                                tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
                                copied_docs.set(false);
                            });
                        },
                        if copied_docs() {
                            super::icons::ActionIcon { name: "check", size: 14 }
                            span { "Copied" }
                        } else {
                            super::icons::ActionIcon { name: "copy", size: 14 }
                            span { "Copy HTML" }
                        }
                    }
                    button {
                        class: "btn btn-secondary",
                        style: "white-space: nowrap;",
                        disabled: exporting_swagger(),
                        onclick: move |_| {
                            if exporting_swagger() {
                                return;
                            }
                            exporting_swagger.set(true);
                            let collection = live_col.peek().clone();
                            spawn(async move {
                                if let Ok(html) = crate::core::generate_swagger_ui_html(&collection) {
                                    let safe_name: String = collection
                                        .name
                                        .chars()
                                        .map(|ch| if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' { ch.to_ascii_lowercase() } else { '-' })
                                        .collect();
                                    let filename = format!("{safe_name}-swagger.html");
                                    let script = format!(
                                        r#"
                                        const blob = new Blob([{}], {{ type: 'text/html' }});
                                        const url = URL.createObjectURL(blob);
                                        const a = document.createElement('a');
                                        a.href = url;
                                        a.download = {};
                                        document.body.appendChild(a);
                                        a.click();
                                        document.body.removeChild(a);
                                        URL.revokeObjectURL(url);
                                        "#,
                                        serde_json::to_string(&html).unwrap_or_else(|_| "\"\"".into()),
                                        serde_json::to_string(&filename).unwrap_or_else(|_| "\"swagger.html\"".into())
                                    );
                                    let _ = document::eval(&script).await;
                                }
                                exporting_swagger.set(false);
                            });
                        },
                        if exporting_swagger() {
                            Spinner { class: "spinner-sm".to_string() }
                            span { style: "margin-left: 6px;", "Exporting…" }
                        } else {
                            "Export Swagger UI"
                        }
                    }
                    button {
                        class: if copied_swagger() { "btn btn-ghost btn-copy-curl copied" } else { "btn btn-ghost" },
                        r#type: "button",
                        title: "Copy Swagger UI HTML to clipboard",
                        onclick: move |_| {
                            let collection = live_col.peek().clone();
                            if let Ok(html) = crate::core::generate_swagger_ui_html(&collection) {
                                crate::ui::copy_to_clipboard(&html);
                                copied_swagger.set(true);
                                spawn(async move {
                                    tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
                                    copied_swagger.set(false);
                                });
                                copied_swagger.set(true);
                            }
                        },
                        if copied_swagger() {
                            super::icons::ActionIcon { name: "check", size: 14 }
                            span { "Copied" }
                        } else {
                            super::icons::ActionIcon { name: "copy", size: 14 }
                            span { "Copy Swagger" }
                        }
                    }
                }
            }

            div {
                class: "col-doc-export-card",
                style: "margin-top: 16px; padding: 14px 16px; background: var(--bg-surface-elevated); border: var(--glass-border); border-radius: var(--radius-md); display: flex; flex-direction: column; gap: 10px;",
                div {
                    h4 { class: "col-doc-export-title",
                        super::icons::ActionIcon { name: "plus", size: 15 }
                        span { "Generate REST CRUD Requests" }
                    }
                    p { class: "hint", style: "margin: 0;",
                        "Create a folder with GET, GET /:id, POST, PUT /:id, PATCH /:id, and DELETE /:id from a resource pattern."
                    }
                }
                div { style: "display: grid; grid-template-columns: 2fr 1.5fr 1fr; gap: 8px;",
                    div { class: "settings-field",
                        label { "Base URL" }
                        input {
                            class: "input-text",
                            placeholder: "{{baseUrl}}",
                            value: "{crud_base_url()}",
                            oninput: move |evt| crud_base_url.set(evt.value()),
                        }
                    }
                    div { class: "settings-field",
                        label { "Resource path" }
                        input {
                            class: "input-text",
                            placeholder: "users or v1/users",
                            value: "{crud_resource()}",
                            oninput: move |evt| crud_resource.set(evt.value()),
                        }
                    }
                    div { class: "settings-field",
                        label { "ID param" }
                        input {
                            class: "input-text",
                            placeholder: "id",
                            value: "{crud_id_param()}",
                            oninput: move |evt| crud_id_param.set(evt.value()),
                        }
                    }
                }
                div { style: "display: flex; align-items: center; justify-content: space-between; gap: 10px;",
                    span { class: "hint", style: "margin: 0; font-family: var(--font-mono);",
                        {
                            let b = crud_base_url().trim().trim_end_matches('/').to_string();
                            let b = if b.is_empty() { "{{baseUrl}}".to_string() } else { b };
                            let r = crud_resource().trim().trim_matches('/').to_string();
                            let r = if r.is_empty() { "items".to_string() } else { r };
                            let p = crud_id_param().trim().trim_matches(|c| matches!(c, ':' | '{' | '}' | '/')).to_string();
                            let p = if p.is_empty() { "id".to_string() } else { p };
                            format!("{b}/{r}  ·  {b}/{r}/:{p}")
                        }
                    }
                    button {
                        class: "btn btn-primary btn-sm",
                        r#type: "button",
                        onclick: move |_| {
                            let folder = generate_crud_folder(
                                &crud_base_url(),
                                &crud_resource(),
                                &crud_id_param(),
                            );
                            let name = folder.name.clone();
                            let count = folder.items.len();
                            let mut c = live_col.peek().clone();
                            c.add_folder(folder);
                            live_col.set(c.clone());
                            on_change.call(c);
                            crud_status.set(format!("Added folder «{name}» with {count} CRUD requests"));
                        },
                        "Generate CRUD Folder"
                    }
                }
                if !crud_status().is_empty() {
                    p { class: "hint", style: "margin: 0;", "{crud_status()}" }
                }
            }
        }
    }
}
