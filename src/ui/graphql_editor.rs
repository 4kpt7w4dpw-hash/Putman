//! GraphQL body: schema explorer on the left, query and variables on the right.

use std::collections::HashMap;
use std::sync::Mutex;

use dioxus::prelude::*;

use super::code_editor::{EditorSyntax, MultilineCodeField};
use super::icons::ActionIcon;
use super::{SelectMenu, SelectOption};
use crate::core::graphql_schema::{operations, parse_schema, suggest, validate, GraphqlField};
use crate::core::{build_operation_snippet, fetch_introspection_schema, GraphqlSchema, VariableContext};

/// Schemas by address, so another tab with the same API has its schema at once.
static SCHEMAS: Mutex<Option<HashMap<String, GraphqlSchema>>> = Mutex::new(None);

fn remember(url: &str, schema: &GraphqlSchema) {
    let mut all = SCHEMAS.lock().unwrap_or_else(|e| e.into_inner());
    all.get_or_insert_default().insert(url.to_string(), schema.clone());
}

fn remembered(url: &str) -> Option<GraphqlSchema> {
    SCHEMAS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(url).cloned()
}

#[component]
pub fn GraphqlEditor(
    query: String,
    variables: String,
    operation: String,
    url: String,
    headers: Vec<(String, String)>,
    vars: VariableContext,
    /// Query and variables.
    on_change: EventHandler<(String, String)>,
    on_operation: Option<EventHandler<String>>,
) -> Element {
    let mut schema = use_signal(|| remembered(&url));
    let mut loading = use_signal(|| false);
    let mut problem = use_signal(|| None::<String>);
    let mut explorer = use_signal(|| true);
    let mut find = use_signal(String::new);
    let mut root = use_signal(|| "query");
    // Word at the cursor, for the suggestions below the editor.
    let mut cursor = use_signal(|| None::<usize>);

    let ops = operations(&query);
    let named: Vec<_> = ops.iter().filter(|o| !o.1.is_empty()).cloned().collect();
    let current = schema.read();
    let errors = current.as_ref().map(|s| validate(&query, s)).unwrap_or_default();
    let offers = match (current.as_ref(), cursor()) {
        (Some(s), Some(at)) => suggest(&query, at, s),
        _ => Vec::new(),
    };
    let variables_error = crate::core::lint_json_body(&variables).err().filter(|_| !variables.trim().is_empty());
    let load = {
        let (url, headers) = (url.clone(), headers.clone());
        move |_| {
            let (url, headers) = (url.clone(), headers.clone());
            loading.set(true);
            problem.set(None);
            spawn(async move {
                match fetch_introspection_schema(url.clone(), headers).await {
                    Ok(s) => {
                        remember(&url, &s);
                        schema.set(Some(s));
                        explorer.set(true);
                    }
                    Err(e) => problem.set(Some(e)),
                }
                loading.set(false);
            });
        }
    };
    let from_file = move |_| {
        let url = url.clone();
        async move {
            let Some(file) = rfd::AsyncFileDialog::new().add_filter("Schema", &["graphql", "graphqls", "gql", "json"]).pick_file().await else { return };
            match parse_schema(&String::from_utf8_lossy(&file.read().await)) {
                Ok(s) => {
                    remember(&url, &s);
                    schema.set(Some(s));
                    problem.set(None);
                }
                Err(e) => problem.set(Some(e)),
            }
        }
    };
    let look = move || async move {
        let at = document::eval("const e = document.activeElement; return e && e.selectionStart != null ? new TextEncoder().encode(e.value.slice(0, e.selectionStart)).length : null;").join::<Option<usize>>().await;
        cursor.set(at.ok().flatten());
    };
    let pretty = {
        let (query, variables) = (query.clone(), variables.clone());
        move |_| {
            if let Some(v) = crate::core::beautify_json_body(&variables) {
                on_change.call((query.clone(), v));
            }
        }
    };
    let insert = {
        let query = query.clone();
        let variables = variables.clone();
        move |field: GraphqlField| {
            let Some(s) = schema.peek().clone() else { return };
            let (q, v) = build_operation_snippet(root(), &field, &s);
            // The first operation replaces an empty editor, others are added below.
            let text = if query.trim().is_empty() { q } else { format!("{}\n\n{q}", query.trim_end()) };
            let mut all: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&variables).unwrap_or_default();
            for (k, v) in serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&v).unwrap_or_default() {
                all.entry(k).or_insert(v);
            }
            on_change.call((text, serde_json::to_string_pretty(&all).unwrap_or(v)));
        }
    };
    let (q1, v1) = (query.clone(), variables.clone());
    let mut chosen = operation.clone();
    if !named.iter().any(|n| n.1 == chosen) {
        chosen = named.first().map(|n| n.1.clone()).unwrap_or_default();
    }
    rsx! {
        div { class: "gql",
            div { class: "ws-row wrap gql-bar",
                button { class: "btn btn-ghost", r#type: "button", aria_pressed: if explorer() { "true" } else { "false" }, onclick: move |_| explorer.toggle(), "Explorer" }
                button { class: "btn btn-ghost", r#type: "button", disabled: loading(), onclick: load, ActionIcon { name: "refresh", size: 13 } if loading() { "Loading schema…" } else { "Fetch schema" } }
                button { class: "btn btn-ghost", r#type: "button", onclick: from_file, "Import schema" }
                button { class: "btn btn-ghost", r#type: "button", onclick: pretty, "Beautify variables" }
                if let (true, Some(on_operation)) = (named.len() > 1, on_operation) {
                    span { class: "ws-push", "Run" }
                    SelectMenu {
                        aria_label: "Operation to run".to_string(),
                        value: chosen,
                        on_change: move |v: String| on_operation.call(v),
                        options: named.iter().map(|(kind, name)| SelectOption::new(name.clone(), format!("{kind} {name}"))).collect::<Vec<_>>(),
                    }
                }
            }
            if let Some(e) = problem() { p { class: "ws-error", role: "alert", "{e}" } }
            div { class: "gql-parts",
                if explorer() {
                    div { class: "gql-explorer",
                        if let Some(s) = current.as_ref() {
                            div { class: "segmented",
                                for (key, label) in [("query", "Queries"), ("mutation", "Mutations"), ("subscription", "Subscriptions"), ("types", "Types")] {
                                    if key == "types" || !s.root_fields(key).is_empty() {
                                        button { key: "{key}", r#type: "button", class: if root() == key { "segment active" } else { "segment" }, onclick: move |_| root.set(key), "{label}" }
                                    }
                                }
                            }
                            input { r#type: "text", placeholder: "Find a field or type", aria_label: "Find in schema", value: "{find}", oninput: move |e| find.set(e.value()) }
                            div { class: "gql-tree",
                                {
                                    let needle = find().trim().to_lowercase();
                                    let hit = |n: &str| needle.is_empty() || n.to_lowercase().contains(&needle);
                                    if root() == "types" {
                                        let types: Vec<_> = s.types.iter().filter(|t| !t.name.starts_with("__") && hit(&t.name)).take(200).cloned().collect();
                                        rsx! {
                                            for t in types {
                                                details { key: "{t.name}",
                                                    summary { "{t.name} " span { class: "hint", {t.kind.to_lowercase().replace('_', " ")} } }
                                                    for f in t.fields { div { key: "{f.name}", class: "gql-leaf", title: "{f.description}", "{f.name} " span { class: "hint", "{f.return_type}" } } }
                                                    for v in t.enum_values { div { key: "{v}", class: "gql-leaf", "{v}" } }
                                                }
                                            }
                                        }
                                    } else {
                                        let fields: Vec<_> = s.root_fields(root()).iter().filter(|f| hit(&f.name)).take(200).cloned().collect();
                                        rsx! {
                                            for f in fields { Branch { key: "{f.name}", field: f, schema: s.clone(), depth: 0, on_insert: insert.clone() } }
                                        }
                                    }
                                }
                            }
                        } else {
                            div { class: "side-empty", p { "Fetch or import the schema to browse its fields and check the query." } }
                        }
                    }
                }
                div { class: "gql-editors", onkeyup: move |_| look(), onclick: move |_| look(),
                    MultilineCodeField {
                        class: "body-editor gql-query".to_string(),
                        value: query.clone(),
                        placeholder: "query {{ viewer {{ login }} }}".to_string(),
                        vars: Some(vars.clone()),
                        numbered: true,
                        on_change: move |text: String| on_change.call((text, v1.clone())),
                    }
                    if !offers.is_empty() {
                        div { class: "ws-row wrap gql-offers", aria_label: "Fields that fit here",
                            for f in offers {
                                button {
                                    key: "{f.name}",
                                    class: "ws-tag",
                                    r#type: "button",
                                    title: "{f.return_type}",
                                    // Keeps the cursor in the editor.
                                    onmousedown: move |e| e.prevent_default(),
                                    onclick: {
                                        let (query, variables, name) = (query.clone(), variables.clone(), f.name.clone());
                                        move |e: MouseEvent| {
                                            e.stop_propagation();
                                            let Some(at) = cursor.take() else { return };
                                            let at = crate::core::snap_to_char_boundary(&query, at.min(query.len()));
                                            let start = query[..at].rfind(|c: char| !c.is_ascii_alphanumeric() && c != '_').map_or(0, |i| i + 1);
                                            on_change.call((format!("{}{name}{}", &query[..start], &query[at..]), variables.clone()));
                                        }
                                    },
                                    "{f.name}"
                                }
                            }
                        }
                    }
                    for (i, (line, text)) in errors.into_iter().enumerate() { p { key: "{i}", class: "ws-error", "Line {line}: {text}" } }
                    label { class: "ws-field-label", "Variables" }
                    MultilineCodeField {
                        class: "body-editor gql-variables".to_string(),
                        value: variables.clone(),
                        placeholder: "{}".to_string(),
                        vars: Some(vars.clone()),
                        syntax: EditorSyntax::Json,
                        on_change: move |text: String| on_change.call((q1.clone(), text)),
                    }
                    if let Some((line, col, msg)) = variables_error { p { class: "ws-error", "Variables, line {line}, column {col}: {msg}" } }
                }
            }
        }
    }
}

/// A field of the explorer. Opens to show the fields of its result.
#[component]
fn Branch(field: GraphqlField, schema: GraphqlSchema, depth: usize, on_insert: EventHandler<GraphqlField>) -> Element {
    let mut open = use_signal(|| false);
    let inner = schema.find_type(&field.return_type).map(|t| t.fields.clone()).unwrap_or_default();
    let expands = !inner.is_empty() && depth < 6;
    let args = field.args.iter().map(|a| format!("{}: {}", a.name, a.type_name)).collect::<Vec<_>>().join(", ");
    let chevron = if open() { "chevron-down" } else { "chevron-right" };
    let whole = field.clone();
    rsx! {
        div { class: "gql-branch",
            div { class: "ws-row", title: "{field.description}",
                if expands { button { class: "btn-icon", r#type: "button", aria_label: "Show fields", aria_expanded: if open() { "true" } else { "false" }, onclick: move |_| open.toggle(), ActionIcon { name: chevron, size: 12 } } }
                span { class: "ws-clip", "{field.name}" if !args.is_empty() { span { class: "hint", " ({args})" } } }
                span { class: "hint ws-push", "{field.return_type}" }
                if depth == 0 { button { class: "btn-icon", r#type: "button", title: "Add to query", aria_label: "Add {field.name} to query", onclick: move |_| on_insert.call(whole.clone()), ActionIcon { name: "add", size: 13 } } }
            }
            if open() { div { class: "gql-inner", for f in inner { Branch { key: "{f.name}", field: f, schema: schema.clone(), depth: depth + 1, on_insert } } } }
        }
    }
}
