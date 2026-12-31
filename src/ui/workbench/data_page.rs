//! Datasets (tables kept in the workspace) and data requests (queries against a database).

use dioxus::core::Task;
use dioxus::prelude::*;
use uuid::Uuid;

use super::items::{add, edit, get, list, open, Field, ItemPage};
use super::state::WorkbenchState;
use crate::core::items::{DataRequest, DataSource, Dataset, ItemBody};
use crate::core::table::{self, table_name, Table};
use crate::ui::icons::ActionIcon;
use crate::ui::{ModalShell, SelectMenu, SelectOption, ToastLevel};

/// Rows drawn at once.
const PAGE: usize = 100;

fn edit_dataset(st: WorkbenchState, id: Uuid, change: impl FnOnce(&mut Dataset)) {
    edit(st, id, |i| {
        if let ItemBody::Dataset(d) = &mut i.body {
            change(d);
        }
    });
}

pub fn dataset_from(table: Table, source: String) -> ItemBody {
    ItemBody::Dataset(Dataset { columns: table.columns, rows: table.rows, source, description: String::new() })
}

#[component]
pub fn DatasetPage(id: Uuid) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut page = use_signal(|| 0usize);
    let mut find = use_signal(String::new);
    let mut paste = use_signal(|| None::<String>);
    let mut problem = use_signal(|| None::<String>);
    let Some(ItemBody::Dataset(data)) = get(st, id).map(|i| i.body) else { return rsx! {} };
    let needle = find().trim().to_lowercase();
    let rows: Vec<usize> = (0..data.rows.len())
        .filter(|&i| needle.is_empty() || data.rows[i].iter().any(|v| v.to_lowercase().contains(&needle)))
        .collect();
    let pages = rows.len().div_ceil(PAGE).max(1);
    let at = page().min(pages - 1);
    let shown: Vec<(usize, Vec<String>)> = rows.iter().skip(at * PAGE).take(PAGE).map(|&i| (i, data.rows[i].clone())).collect();
    let mut take = move |text: Result<String, String>, source: String| match text.and_then(|t| Table::parse(&t)) {
        Ok(t) => {
            problem.set(None);
            page.set(0);
            edit_dataset(st, id, |d| {
                (d.columns, d.rows) = (t.columns, t.rows);
                d.source = source;
            });
        }
        Err(e) => problem.set(Some(e)),
    };
    let csv = Table { columns: data.columns.clone(), rows: data.rows.clone() };

    rsx! {
        ItemPage { id,
            actions: rsx! {
                button {
                    class: "btn btn-secondary",
                    onclick: move |_| {
                        spawn(async move {
                            let picked = rfd::AsyncFileDialog::new().add_filter("CSV or JSON", &["csv", "tsv", "json", "txt"]).pick_file().await;
                            if let Some(file) = picked {
                                let text = String::from_utf8(file.read().await).map_err(|_| "The file is not UTF-8 text".to_string());
                                take(text, file.file_name());
                            }
                        });
                    },
                    "Load a file…"
                }
                button { class: "btn btn-secondary", onclick: move |_| paste.set(Some(String::new())), "Paste…" }
                button {
                    class: "btn btn-ghost",
                    onclick: move |_| {
                        let text = csv.to_csv();
                        spawn(async move {
                            if let Some(file) = rfd::AsyncFileDialog::new().set_file_name("dataset.csv").save_file().await {
                                if let Err(e) = file.write(text.as_bytes()).await {
                                    st.notify(format!("Could not save the file: {e}"), ToastLevel::Error);
                                }
                            }
                        });
                    },
                    "Export CSV"
                }
            },
            div { class: "ws-bar",
                input { r#type: "text", placeholder: "Find in rows", aria_label: "Find in rows", value: "{find}", oninput: move |e| { find.set(e.value()); page.set(0); } }
                span { class: "hint", "{data.rows.len()} row(s), {data.columns.len()} column(s)" }
                if !data.source.is_empty() { span { class: "hint ws-clip", "From {data.source}" } }
                if pages > 1 {
                    div { class: "ws-row ws-push",
                        button { class: "btn-icon", disabled: at == 0, title: "Previous rows", aria_label: "Previous rows", onclick: move |_| page.set(at - 1), ActionIcon { name: "chevron-left", size: 13 } }
                        span { "{at + 1} / {pages}" }
                        button { class: "btn-icon", disabled: at + 1 >= pages, title: "Next rows", aria_label: "Next rows", onclick: move |_| page.set(at + 1), ActionIcon { name: "chevron-right", size: 13 } }
                    }
                }
            }
            div { class: "ws-body",
                if let Some(e) = problem() { p { class: "ws-error", role: "alert", "{e}" } }
                input {
                    class: "ws-description",
                    r#type: "text",
                    aria_label: "Description",
                    placeholder: "What is this data for?",
                    value: "{data.description}",
                    oninput: move |e| edit_dataset(st, id, |d| d.description = e.value()),
                }
                div { class: "data-grid-wrap",
                    table { class: "ws-pairs data-grid",
                        thead { tr {
                            th { class: "data-index", "#" }
                            for (c, name) in data.columns.iter().enumerate() {
                                th { key: "{c}",
                                    div { class: "ws-row",
                                        input { r#type: "text", aria_label: "Column name", value: "{name}", oninput: move |e| edit_dataset(st, id, |d| d.columns[c] = e.value()) }
                                        button { class: "btn-icon", title: "Remove column", aria_label: "Remove column",
                                            onclick: move |_| edit_dataset(st, id, |d| {
                                                d.columns.remove(c);
                                                d.rows.iter_mut().filter(|r| c < r.len()).for_each(|r| { r.remove(c); });
                                            }),
                                            ActionIcon { name: "close", size: 11 }
                                        }
                                    }
                                }
                            }
                            th {
                                button { class: "btn-icon", title: "Add column", aria_label: "Add column",
                                    onclick: move |_| edit_dataset(st, id, |d| {
                                        d.columns.push(format!("column{}", d.columns.len() + 1));
                                        let width = d.columns.len();
                                        d.rows.iter_mut().for_each(|r| r.resize(width, String::new()));
                                    }),
                                    ActionIcon { name: "add", size: 13 }
                                }
                            }
                        } }
                        tbody {
                            for (i, row) in shown {
                                tr { key: "{i}",
                                    td { class: "data-index", "{i + 1}" }
                                    for c in 0..data.columns.len() {
                                        td { key: "{c}",
                                            input {
                                                r#type: "text",
                                                aria_label: "Row {i + 1}, {data.columns[c]}",
                                                value: row.get(c).cloned().unwrap_or_default(),
                                                oninput: move |e| edit_dataset(st, id, |d| {
                                                    let width = d.columns.len();
                                                    if let Some(r) = d.rows.get_mut(i) {
                                                        r.resize(width, String::new());
                                                        r[c] = e.value();
                                                    }
                                                }),
                                            }
                                        }
                                    }
                                    td { class: "ws-pairs-x",
                                        button { class: "btn-icon", title: "Remove row", aria_label: "Remove row", onclick: move |_| edit_dataset(st, id, |d| if i < d.rows.len() { d.rows.remove(i); }), ActionIcon { name: "close", size: 12 } }
                                    }
                                }
                            }
                        }
                    }
                }
                button {
                    class: "btn btn-ghost",
                    onclick: move |_| {
                        find.set(String::new());
                        page.set(usize::MAX);
                        edit_dataset(st, id, |d| d.rows.push(vec![String::new(); d.columns.len()]));
                    },
                    ActionIcon { name: "add", size: 13 }
                    "Add row"
                }
                p { class: "hint", "Pick this dataset in the Collection Runner to run once per row. Column names are the variables." }
            }
            if let Some(text) = paste() {
                ModalShell { title: "Paste data", on_close: move |_| paste.set(None),
                    div { class: "ws-body",
                        p { class: "hint", "CSV with a header row, cells copied from a spreadsheet, or a JSON list of objects. It replaces the rows of this dataset." }
                        textarea { class: "ws-area mono", rows: "12", spellcheck: "false", aria_label: "Data", value: "{text}", oninput: move |e| paste.set(Some(e.value())) }
                    }
                    div { class: "modal-actions",
                        button { class: "btn btn-secondary", onclick: move |_| paste.set(None), "Cancel" }
                        button { class: "btn btn-primary", disabled: text.trim().is_empty(), onclick: move |_| take(paste.take().ok_or_else(String::new), "pasted text".into()), "Use data" }
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ Data request

fn edit_query(st: WorkbenchState, id: Uuid, change: impl FnOnce(&mut DataRequest)) {
    edit(st, id, |i| {
        if let ItemBody::DataRequest(d) = &mut i.body {
            change(d);
        }
    });
}

const SOURCES: [(DataSource, &str, &str); 4] = [
    (DataSource::Datasets, "datasets", "Datasets of this workspace"),
    (DataSource::Sqlite, "sqlite", "SQLite file"),
    (DataSource::Postgres, "postgres", "PostgreSQL"),
    (DataSource::Mysql, "mysql", "MySQL or MariaDB"),
];

#[component]
pub fn DataRequestPage(id: Uuid) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut result = use_signal(|| None::<Result<(Table, u128), String>>);
    // Dropping the task ends the database program as well.
    let mut task = use_signal(|| None::<Task>);
    let Some(item) = get(st, id) else { return rsx! {} };
    let ItemBody::DataRequest(req) = item.body else { return rsx! {} };
    let datasets = list(st, |b| if let ItemBody::Dataset(d) = b { Some(d) } else { None });
    let source = SOURCES.iter().find(|s| s.0 == req.source).map_or("datasets", |s| s.1);
    let is_server = matches!(req.source, DataSource::Postgres | DataSource::Mysql);
    let busy = task().is_some();
    let sets: Vec<(String, Dataset)> = datasets.iter().map(|(_, n, d)| (n.clone(), d.clone())).collect();
    let (ask, name) = (req.clone(), item.name.clone());
    let run = move |_| {
        let vars = st.effective_vars_for_request(&st.draft.peek());
        let fill = |s: &String| vars.resolve_string(s);
        let ready = DataRequest {
            source: ask.source,
            host: fill(&ask.host),
            port: fill(&ask.port),
            database: fill(&ask.database),
            user: fill(&ask.user),
            password: fill(&ask.password),
            query: fill(&ask.query),
        };
        let sets = sets.clone();
        result.set(None);
        task.set(Some(spawn(async move {
            let started = std::time::Instant::now();
            let done = table::run(&ready, &sets).await;
            result.set(Some(done.map(|t| (t, started.elapsed().as_millis()))));
            task.set(None);
        })));
    };

    rsx! {
        ItemPage { id,
            actions: rsx! {
                if busy {
                    button { class: "btn btn-secondary", onclick: move |_| if let Some(t) = task.take() { t.cancel() }, "Cancel" }
                } else {
                    button { class: "btn btn-primary", onclick: run, "Run" }
                }
            },
            div { class: "ws-bar",
                SelectMenu {
                    aria_label: "Data source".to_string(),
                    value: source.to_string(),
                    on_change: move |v: String| if let Some(s) = SOURCES.iter().find(|s| s.1 == v) { edit_query(st, id, |d| d.source = s.0) },
                    options: SOURCES.iter().map(|s| SelectOption::new(s.1, s.2)).collect::<Vec<_>>(),
                }
                if req.source == DataSource::Sqlite {
                    input { class: "ws-grow", r#type: "text", placeholder: "Path of the database file", aria_label: "Database file", value: "{req.host}", oninput: move |e| edit_query(st, id, |d| d.host = e.value()) }
                    button {
                        class: "btn btn-ghost",
                        onclick: move |_| {
                            spawn(async move {
                                if let Some(f) = rfd::AsyncFileDialog::new().pick_file().await {
                                    let path = f.path().to_string_lossy().into_owned();
                                    edit_query(st, id, |d| d.host = path);
                                }
                            });
                        },
                        "Browse…"
                    }
                }
                if is_server {
                    input { class: "ws-grow", r#type: "text", placeholder: "Host", aria_label: "Host", value: "{req.host}", oninput: move |e| edit_query(st, id, |d| d.host = e.value()) }
                    input { class: "data-port", r#type: "text", placeholder: if req.source == DataSource::Mysql { "3306" } else { "5432" }, aria_label: "Port", value: "{req.port}", oninput: move |e| edit_query(st, id, |d| d.port = e.value()) }
                    input { r#type: "text", placeholder: "Database", aria_label: "Database", value: "{req.database}", oninput: move |e| edit_query(st, id, |d| d.database = e.value()) }
                    input { r#type: "text", placeholder: "User", aria_label: "User", value: "{req.user}", oninput: move |e| edit_query(st, id, |d| d.user = e.value()) }
                    input { r#type: "password", placeholder: "Password", aria_label: "Password", value: "{req.password}", oninput: move |e| edit_query(st, id, |d| d.password = e.value()) }
                }
            }
            div { class: "ws-pane data-query",
                textarea {
                    class: "ws-area mono",
                    spellcheck: "false",
                    aria_label: "Query",
                    placeholder: "SELECT * FROM users WHERE id = {{{{userId}}}}",
                    value: "{req.query}",
                    oninput: move |e| edit_query(st, id, |d| d.query = e.value()),
                }
                if req.source == DataSource::Datasets {
                    p { class: "hint",
                        if datasets.is_empty() { "Create a dataset first. Each one is a table here." } else { "Tables: " }
                        for (_, n, d) in datasets.iter() {
                            code { class: "ws-tag", title: "{d.columns.join(\", \")}", {table_name(n)} }
                            " "
                        }
                    }
                } else if is_server {
                    p { class: "hint", "Uses the database's own program on this computer (psql or mysql). The password is never synced." }
                }
            }
            div { class: "ws-body",
                match result.read().as_ref() {
                    _ if busy => rsx! { p { class: "hint", "Running…" } },
                    None => rsx! { p { class: "hint", "Run the query to see its rows. Variables are filled in as in a request." } },
                    Some(Err(e)) => rsx! { pre { class: "ws-output err", role: "alert", "{e}" } },
                    Some(Ok((t, ms))) => {
                        let keep = t.clone();
                        let name = name.clone();
                        rsx! {
                            div { class: "ws-row",
                                span { class: "hint", "{t.rows.len()} row(s) in {ms} ms" }
                                if !t.columns.is_empty() {
                                    button {
                                        class: "btn btn-ghost ws-push",
                                        onclick: move |_| open(st, add(st, format!("{name} result"), dataset_from(keep.clone(), format!("query “{name}”")))),
                                        "Save as dataset"
                                    }
                                }
                            }
                            TableView { table: t.clone() }
                        }
                    }
                }
            }
        }
    }
}

/// Read-only table.
#[component]
pub fn TableView(table: Table) -> Element {
    let hidden = table.rows.len().saturating_sub(500);
    rsx! {
        div { class: "data-grid-wrap",
            table { class: "runs-table data-result",
                thead { tr { for (i, c) in table.columns.iter().enumerate() { th { key: "{i}", "{c}" } } } }
                tbody {
                    for (i, r) in table.rows.iter().take(500).enumerate() {
                        tr { key: "{i}", for (j, v) in r.iter().enumerate() { td { key: "{j}", "{v}" } } }
                    }
                }
            }
        }
        if hidden > 0 { p { class: "hint", "{hidden} more row(s) are not drawn. Save the result as a dataset to see them all." } }
    }
}

/// Dataset choice in the Collection Runner: the value is `dataset:<id>`.
#[component]
pub fn DatasetPicker(value: String, on_pick: EventHandler<(String, usize)>) -> Element {
    let st = use_context::<WorkbenchState>();
    let sets = list(st, |b| if let ItemBody::Dataset(d) = b { Some(d) } else { None });
    if sets.is_empty() && !value.starts_with(crate::core::items::DATASET_PREFIX) {
        return rsx! {};
    }
    let counts: Vec<(String, usize)> =
        sets.iter().map(|(i, _, d)| (format!("{}{i}", crate::core::items::DATASET_PREFIX), d.iterations().len())).collect();
    let shown = if counts.iter().any(|(k, _)| *k == value) { value } else { String::new() };
    rsx! {
        Field { label: "Dataset",
            SelectMenu {
                class: "runner-select".to_string(),
                aria_label: "Dataset".to_string(),
                value: shown,
                on_change: move |v: String| {
                    // The runner reads the file, so it must hold the latest edits.
                    super::items::flush(st);
                    let n = counts.iter().find(|(k, _)| *k == v).map_or(1, |(_, n)| *n);
                    on_pick.call((v, n));
                },
                options: std::iter::once(SelectOption::new("", "None, or a file below"))
                    .chain(sets.iter().map(|(i, n, d)| SelectOption::new(format!("{}{i}", crate::core::items::DATASET_PREFIX), format!("{n} ({} rows)", d.rows.len()))))
                    .collect::<Vec<_>>(),
            }
        }
    }
}
