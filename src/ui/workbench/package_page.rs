//! Package Library: script code that several requests share.

use dioxus::prelude::*;
use uuid::Uuid;

use super::items::{edit, get, list, open_request, ItemPage};
use super::state::WorkbenchState;
use crate::core::items::{ItemBody, Package};
use crate::core::Collection;
use crate::runtime::ordered_requests;
use crate::ui::icons::ActionIcon;
use crate::ui::{copy_to_clipboard, DismissBackdrop, ScriptCodeEditor};

/// Hands the packages to the script engine whenever they change.
pub fn publish(st: WorkbenchState) {
    let all = list(st, |b| if let ItemBody::Package(p) = b { Some(p) } else { None });
    crate::core::sandbox::set_packages(all.into_iter().map(|(_, name, p)| (name, p.code)).collect());
}

fn uses(cols: &[Collection], name: &str) -> Vec<(Uuid, String)> {
    let calls = [format!("require(\"{name}\")"), format!("require('{name}')")];
    let has = |s: &str| calls.iter().any(|c| s.contains(c.as_str()));
    cols.iter()
        .flat_map(ordered_requests)
        .filter(|r| has(&r.pre_request_script) || has(&r.test_script))
        .map(|r| (r.id, r.name.clone()))
        .collect()
}

#[component]
pub fn PackagePage(id: Uuid) -> Element {
    let st = use_context::<WorkbenchState>();
    let Some(item) = get(st, id) else { return rsx! {} };
    let ItemBody::Package(p) = item.body else { return rsx! {} };
    let change = move |f: &dyn Fn(&mut Package)| {
        edit(st, id, |i| {
            if let ItemBody::Package(p) = &mut i.body {
                f(p);
            }
        })
    };
    let line = format!("const pkg = require(\"{}\");", item.name);
    let users = uses(&st.collections.read(), &item.name);
    rsx! {
        ItemPage { id,
            div { class: "ws-bar",
                code { class: "ws-mono", "{line}" }
                button { class: "btn-icon", title: "Copy", aria_label: "Copy", onclick: move |_| copy_to_clipboard(&line), ActionIcon { name: "copy", size: 13 } }
                span { class: "hint", "Put this into a script to use the package. Set exports.name = … or module.exports = … below." }
            }
            div { class: "ws-body",
                input { class: "ws-description", r#type: "text", aria_label: "Description", placeholder: "What does this package do?", value: "{p.description}", oninput: move |e| change(&|p| p.description = e.value()) }
                ScriptCodeEditor {
                    class: "body-editor package-code",
                    value: p.code.clone(),
                    vars: Default::default(),
                    placeholder: "exports.checkStatus = function (pm, code) {{\n  pm.test('Status is ' + code, () => pm.response.to.have.status(code));\n}};",
                    on_change: move |c: String| change(&|p| p.code.clone_from(&c)),
                }
                h3 { "Used by" }
                if users.is_empty() { p { class: "hint", "No request loads this package yet. A new name must be changed in the scripts as well." } }
                for (rid, name) in users {
                    button { key: "{rid}", class: "ws-list-row", onclick: move |_| open_request(st, rid), ActionIcon { name: "request", size: 13 } span { class: "ws-clip", "{name}" } }
                }
            }
        }
    }
}

/// Button above a script editor: find a package, or make one, and load it into the script.
#[component]
pub fn PackageMenu(script: String, on_insert: EventHandler<String>) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut open = use_signal(|| false);
    let mut find = use_signal(String::new);
    let needle = find().trim().to_lowercase();
    let all: Vec<(Uuid, String, Package)> = list(st, |b| if let ItemBody::Package(p) = b { Some(p) } else { None })
        .into_iter()
        .filter(|(_, n, p)| needle.is_empty() || n.to_lowercase().contains(&needle) || p.description.to_lowercase().contains(&needle))
        .collect();
    let insert = move |name: &str, script: &str| {
        let call = format!("require(\"{name}\")");
        if !script.contains(&call) {
            // The name of the variable must be a JavaScript name.
            let var: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
            let var = if var.starts_with(|c: char| c.is_ascii_digit()) { format!("_{var}") } else { var };
            on_insert.call(format!("const {var} = {call};\n{script}"));
        }
    };
    rsx! {
        div { class: "sidebar-sort-wrap",
            button { class: "btn btn-ghost", r#type: "button", aria_expanded: if open() { "true" } else { "false" }, onclick: move |_| open.toggle(), ActionIcon { name: "box", size: 13 } "Packages" }
            if open() {
                DismissBackdrop { z_index: 890, on_dismiss: move |_| open.set(false) }
                div { class: "sidebar-sort-popover package-menu",
                    input { r#type: "text", placeholder: "Find a package", aria_label: "Find a package", value: "{find}", oninput: move |e| find.set(e.value()) }
                    if all.is_empty() { p { class: "hint", "No packages. Create one to reuse code in several scripts." } }
                    for (pid, name, p) in all {
                        div { key: "{pid}", class: "ws-row",
                            button {
                                class: "menu-item ws-grow",
                                title: "Load into this script",
                                onclick: {
                                    let (name, script) = (name.clone(), script.clone());
                                    move |_| { insert(&name, &script); open.set(false) }
                                },
                                span { class: "ws-clip", "{name}" }
                                span { class: "hint ws-clip", "{p.description}" }
                            }
                            button { class: "btn-icon", title: "Edit package", aria_label: "Edit package", onclick: move |_| { open.set(false); super::items::open(st, pid) }, ActionIcon { name: "edit", size: 12 } }
                        }
                    }
                    button { class: "menu-item", onclick: move |_| { open.set(false); super::items::create(st, crate::core::items::ItemKind::Package); }, ActionIcon { name: "add", size: 13 } "New package" }
                }
            }
        }
    }
}
