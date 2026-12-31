//! One window for every import: paste, files, folders and drag and drop. Shows what was found
//! before anything changes.

use std::path::{Path, PathBuf};

use dioxus::html::HasFileData;
use dioxus::prelude::*;

use super::state::WorkbenchState;
use crate::core::{import_auto_bundle, import_bruno_dir, ImportBundle};
use crate::ui::icons::ActionIcon;
use crate::ui::{ModalShell, SelectMenu, SelectOption, ToastLevel};

const TYPES: [&str; 5] = ["json", "yaml", "yml", "har", "bru"];
/// Files looked at in one folder.
const MOST: usize = 500;

/// One source and what it holds.
#[derive(Clone, PartialEq)]
struct Source {
    name: String,
    result: Result<Vec<Part>, String>,
    format: String,
}

#[derive(Clone, PartialEq)]
struct Part {
    on: bool,
    kind: Kind,
    name: String,
    about: String,
    /// The same thing is already here.
    exists: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Collection(usize),
    Environment(usize),
    Globals,
    Vault,
}

/// Everything under a folder that can be imported. A Bruno collection is one source.
fn scan(folder: &Path, found: &mut Vec<PathBuf>, depth: usize) {
    if found.len() >= MOST || depth > 12 {
        return;
    }
    if folder.join("bruno.json").is_file() || folder.join("collection.bru").is_file() {
        found.push(folder.to_path_buf());
        return;
    }
    let mut all: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect();
    all.sort();
    for p in all {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if name.starts_with('.') || matches!(name, "node_modules" | "target" | "dist") {
            continue;
        }
        if p.is_dir() {
            scan(&p, found, depth + 1);
        } else if found.len() < MOST && p.extension().and_then(|e| e.to_str()).is_some_and(|e| TYPES.contains(&e.to_ascii_lowercase().as_str())) {
            found.push(p);
        }
    }
}

fn read(path: &Path) -> Result<ImportBundle, String> {
    if path.is_dir() {
        return import_bruno_dir(path).map_err(|e| e.to_string());
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 200 * 1024 * 1024) {
        return Err("The file is larger than 200 MB".into());
    }
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    import_auto_bundle(&text).map_err(|e| e.to_string())
}

/// Reads sources; files in a chosen folder that are something else are left out quietly.
fn load(paths: Vec<PathBuf>) -> Vec<(String, Result<ImportBundle, String>)> {
    let mut out = Vec::new();
    for p in paths {
        let short = |x: &Path| x.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| x.display().to_string());
        if !p.is_dir() {
            out.push((short(&p), read(&p)));
            continue;
        }
        let mut found = Vec::new();
        scan(&p, &mut found, 0);
        let before = out.len();
        for f in &found {
            let name = f.strip_prefix(&p).ok().filter(|r| !r.as_os_str().is_empty()).map(|r| r.display().to_string()).unwrap_or_else(|| short(f));
            match read(f) {
                Err(_) if !f.is_dir() => {}
                r => out.push((name, r)),
            }
        }
        if out.len() == before {
            out.push((short(&p), Err(format!("None of the {} files in this folder is a known format", found.len()))));
        }
    }
    out
}

fn describe(st: WorkbenchState, name: String, result: &Result<ImportBundle, String>) -> Source {
    let bundle = match result {
        Ok(b) => b,
        Err(e) => return Source { name, result: Err(e.clone()), format: String::new() },
    };
    let (cols, envs) = (st.collections.peek(), st.environments.peek());
    let same = |a: &str, b: &str| !a.trim().is_empty() && a.trim().eq_ignore_ascii_case(b.trim());
    let mut parts = Vec::new();
    for (i, c) in bundle.collections.iter().enumerate() {
        let n = c.request_count();
        parts.push(Part { on: true, kind: Kind::Collection(i), name: c.name.clone(), about: format!("{n} {}", if n == 1 { "request" } else { "requests" }), exists: cols.iter().any(|x| x.id == c.id || same(&x.name, &c.name)) });
    }
    for (i, e) in bundle.environments.iter().enumerate() {
        let empty = e.values.iter().filter(|v| v.effective().is_empty()).count();
        let mut about = format!("{} variables", e.values.len());
        if empty > 0 {
            about.push_str(&format!(", {empty} without a value in the file"));
        }
        parts.push(Part { on: true, kind: Kind::Environment(i), name: e.name.clone(), about, exists: envs.iter().any(|x| x.id == e.id || same(&x.name, &e.name)) });
    }
    if !bundle.globals.is_empty() {
        parts.push(Part { on: true, kind: Kind::Globals, name: "Global variables".into(), about: format!("{} variables", bundle.globals.len()), exists: false });
    }
    if !bundle.vault_secrets.is_empty() {
        parts.push(Part { on: true, kind: Kind::Vault, name: "Vault secrets".into(), about: format!("{} secrets", bundle.vault_secrets.len()), exists: false });
    }
    let result = if parts.is_empty() { Err("Nothing to import was found".into()) } else { Ok(parts) };
    Source { name, result, format: bundle.source_format.clone() }
}

/// The chosen parts of all sources. With `copy`, what is already here is left alone.
fn chosen(sources: &[(Source, Option<ImportBundle>)], copy: bool) -> ImportBundle {
    let mut out = ImportBundle::default();
    for (s, bundle) in sources {
        let (Ok(parts), Some(b)) = (&s.result, bundle) else { continue };
        let mut one = ImportBundle { source_format: b.source_format.clone(), ..Default::default() };
        for p in parts.iter().filter(|p| p.on) {
            match p.kind {
                Kind::Collection(i) => one.collections.push(if copy && p.exists { b.collections[i].duplicate() } else { b.collections[i].clone() }),
                Kind::Environment(i) => {
                    let mut e = b.environments[i].clone();
                    if copy && p.exists {
                        e.id = uuid::Uuid::new_v4();
                        e.name = format!("{} Copy", e.name);
                    }
                    one.environments.push(e);
                }
                Kind::Globals => one.globals = b.globals.clone(),
                Kind::Vault => one.vault_secrets = b.vault_secrets.clone(),
            }
        }
        if !one.is_empty() {
            out.merge(one);
        }
    }
    out
}

/// Address on a line of its own, to fetch the document behind it.
fn address(text: &str) -> Option<String> {
    let t = text.trim();
    ((t.starts_with("http://") || t.starts_with("https://")) && !t.contains(char::is_whitespace)).then(|| t.to_string())
}

async fn fetch(url: String) -> Result<ImportBundle, String> {
    let work = async move {
        let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30)).build().map_err(|e| e.to_string())?;
        let res = client.get(&url).header("Accept", "application/json, application/yaml, */*").send().await.map_err(|e| format!("Could not load the address: {e}"))?;
        if !res.status().is_success() {
            return Err(format!("The address answered {}", res.status()));
        }
        let text = res.text().await.map_err(|e| e.to_string())?;
        import_auto_bundle(&text).map_err(|e| e.to_string())
    };
    crate::core::live::runtime().spawn(work).await.map_err(|e| e.to_string())?
}

#[component]
pub fn ImportDialog(text: String, on_close: EventHandler<()>) -> Element {
    let mut st = use_context::<WorkbenchState>();
    let mut paste = use_signal(|| text.clone());
    let mut sources = use_signal(Vec::<(Source, Option<ImportBundle>)>::new);
    let mut busy = use_signal(|| false);
    let mut over = use_signal(|| false);
    let mut copy = use_signal(|| false);
    let mut add = move |found: Vec<(String, Result<ImportBundle, String>)>| {
        for (name, r) in found {
            let shown = describe(st, name, &r);
            sources.with_mut(|s| {
                // The same source again takes the place of the first.
                s.retain(|o| o.0.name != shown.name);
                s.push((shown, r.ok()));
            });
        }
    };
    let mut add_paths = move |paths: Vec<PathBuf>| {
        if paths.is_empty() {
            return;
        }
        busy.set(true);
        spawn(async move {
            let found = tokio::task::spawn_blocking(move || load(paths)).await.unwrap_or_default();
            add(found);
            busy.set(false);
        });
    };
    let mut read_text = move || {
        let text = paste();
        if text.trim().is_empty() {
            return;
        }
        busy.set(true);
        spawn(async move {
            let (name, r) = match address(&text) {
                Some(url) => (url.clone(), fetch(url).await),
                None => ("Pasted text".to_string(), tokio::task::spawn_blocking(move || import_auto_bundle(&text).map_err(|e| e.to_string())).await.unwrap_or_else(|e| Err(e.to_string()))),
            };
            add(vec![(name, r)]);
            busy.set(false);
        });
    };
    use_effect(move || {
        if !paste.peek().trim().is_empty() {
            read_text();
        }
    });
    let pick_files = move |_| async move {
        let files = rfd::AsyncFileDialog::new().set_title("Import files").add_filter("API files", &TYPES).pick_files().await.unwrap_or_default();
        add_paths(files.iter().map(|f| f.path().to_path_buf()).collect());
    };
    let pick_folder = move |_| async move {
        let folders = rfd::AsyncFileDialog::new().set_title("Import folders").pick_folders().await.unwrap_or_default();
        add_paths(folders.iter().map(|f| f.path().to_path_buf()).collect());
    };
    let list = sources.read();
    let parts = || list.iter().filter_map(|s| s.0.result.as_ref().ok()).flatten();
    let (on, clashes) = (parts().filter(|p| p.on).count(), parts().filter(|p| p.on && p.exists).count());
    let import = move |_| {
        let bundle = chosen(&sources.peek(), copy());
        let summary = st.apply_import_bundle(bundle);
        st.notify(summary, ToastLevel::Success);
        on_close.call(());
    };
    rsx! {
        ModalShell { title: "Import".to_string(), class: "import-window".to_string(), on_close,
            div { class: "modal-body",
                textarea {
                    class: "ws-area",
                    rows: "3",
                    placeholder: "Paste cURL, an address, or the text of a file",
                    aria_label: "Text to import",
                    value: "{paste}",
                    oninput: move |e| paste.set(e.value()),
                    onkeydown: move |e: Event<KeyboardData>| if e.key() == Key::Enter && e.modifiers().meta() { e.prevent_default(); e.stop_propagation(); read_text() },
                }
                div { class: "ws-row",
                    button { class: "btn btn-ghost", r#type: "button", disabled: busy() || paste().trim().is_empty(), onclick: move |_| read_text(), "Read text" }
                    if busy() { span { class: "hint", role: "status", "Reading…" } }
                }
                div {
                    class: if over() { "import-drop over" } else { "import-drop" },
                    ondragover: move |e| { e.prevent_default(); over.set(true) },
                    ondragleave: move |_| over.set(false),
                    ondrop: move |e| {
                        e.prevent_default();
                        over.set(false);
                        add_paths(e.data().files().iter().map(|f| f.path()).collect());
                    },
                    ActionIcon { name: "import", size: 22 }
                    p { "Drop files or folders here" }
                    p { class: "hint", "Postman, OpenAPI, Bruno, Yaak, HAR and environments" }
                    div { class: "ws-row",
                        button { class: "btn btn-ghost", r#type: "button", onclick: pick_files, "Choose files" }
                        button { class: "btn btn-ghost", r#type: "button", onclick: pick_folder, "Choose folders" }
                    }
                }
                for (i, (s, _)) in list.iter().enumerate() {
                    section { key: "{s.name}", class: "import-source",
                        div { class: "ws-row",
                            strong { class: "ws-clip", title: "{s.name}", "{s.name}" }
                            if !s.format.is_empty() { span { class: "ws-tag", "{s.format}" } }
                            button { class: "btn-icon ws-push", r#type: "button", title: "Leave out", aria_label: "Leave out {s.name}", onclick: move |_| { sources.write().remove(i); }, ActionIcon { name: "close", size: 12 } }
                        }
                        match &s.result {
                            Err(e) => rsx! { p { class: "ws-error", "{e}" } },
                            Ok(parts) => rsx! {
                                for (j, p) in parts.iter().cloned().enumerate() {
                                    label { key: "{j}", class: "ws-row import-part",
                                        input { r#type: "checkbox", checked: p.on, onchange: move |e| { let on = e.checked(); if let Ok(parts) = &mut sources.write()[i].0.result { parts[j].on = on } } }
                                        ActionIcon { name: match p.kind { Kind::Collection(_) => "folder", Kind::Environment(_) => "globe", Kind::Globals => "variable", Kind::Vault => "vault" }, size: 13 }
                                        span { class: "ws-clip", "{p.name}" }
                                        span { class: "hint", "{p.about}" }
                                        if p.exists { span { class: "ws-tag warn ws-push", "Already here" } }
                                    }
                                }
                            },
                        }
                    }
                }
                if clashes > 0 {
                    div { class: "ws-row wrap",
                        span { "{clashes} chosen items have the same name as yours." }
                        SelectMenu { aria_label: "For items that are already here".to_string(), value: if copy() { "copy" } else { "update" }, options: vec![SelectOption::new("update", "Update mine"), SelectOption::new("copy", "Import as copies")], on_change: move |v: String| copy.set(v == "copy") }
                    }
                }
            }
            div { class: "modal-actions",
                button { class: "btn btn-ghost", r#type: "button", onclick: move |_| on_close.call(()), "Cancel" }
                button { class: "btn btn-send", r#type: "button", disabled: busy() || on == 0, onclick: import, if on > 0 { "Import {on}" } else { "Import" } }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_gives_its_known_files() {
        let dir = std::env::temp_dir().join(format!("putman-import-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("api/node_modules")).unwrap();
        std::fs::create_dir_all(dir.join("bru")).unwrap();
        std::fs::write(dir.join("api/spec.yaml"), "openapi: 3.0.0\ninfo: {title: Pets, version: '1'}\npaths: {/a: {get: {responses: {}}}}").unwrap();
        std::fs::write(dir.join("api/package.json"), "{\"name\":\"x\"}").unwrap();
        std::fs::write(dir.join("api/node_modules/a.json"), "{}").unwrap();
        std::fs::write(dir.join("bru/bruno.json"), "{\"name\":\"B\",\"version\":\"1\",\"type\":\"collection\"}").unwrap();
        let found = load(vec![dir.clone()]);
        let names: Vec<_> = found.iter().map(|f| (f.0.replace('\\', "/"), f.1.is_ok())).collect();
        assert!(names.contains(&("api/spec.yaml".to_string(), true)) && names.contains(&("bru".to_string(), true)), "{names:?}");
        assert!(!names.iter().any(|n| n.0.contains("node_modules")));
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(address(" https://a.dev/x.json\n").as_deref(), Some("https://a.dev/x.json"));
        assert!(address("curl https://a.dev").is_none());
    }
}
