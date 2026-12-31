//! Governance: rules, what breaks them, and the secret scanner.

use dioxus::prelude::*;
use uuid::Uuid;

use super::insights::ScoreBoard;
use super::items::{self, PageSwitch, Tool, ToolPage};
use super::state::WorkbenchState;
use crate::core::governance::{self, Finding, Leak, Place, FIELDS, RULES};
use crate::core::items::{CustomRule, Governance, ItemBody};
use crate::core::{Collection, CollectionItem, RequestDraft};
use crate::ui::icons::ActionIcon;
use crate::ui::{SelectMenu, SelectOption, ToastLevel};

fn rules(st: WorkbenchState) -> Governance {
    items::single(st, |b| if let ItemBody::Governance(g) = b { Some(g) } else { None })
}

fn change(st: WorkbenchState, f: impl FnOnce(&mut Governance)) {
    items::edit_single(st, "Governance", ItemBody::Governance(Governance::default()), |b| {
        if let ItemBody::Governance(g) = b {
            f(g);
        }
    });
}

#[component]
pub fn GovernancePage() -> Element {
    let st = use_context::<WorkbenchState>();
    let mut tab = use_signal(|| "issues".to_string());
    let g = rules(st);
    let cols = st.collections.read();
    let found: Vec<(String, Finding)> = cols.iter().flat_map(|c| governance::check(c, &g).into_iter().map(|f| (c.name.clone(), f))).collect();
    let leaks = governance::scan(&cols, &st.environments.read(), &g);
    let tabs = [("issues", format!("Issues ({})", found.len())), ("secrets", format!("Secret scanner ({})", leaks.len())), ("score", "Scores".into()), ("rules", "Rules".into())];
    rsx! {
        ToolPage { tool: Tool::Governance,
            PageSwitch { value: tab(), options: tabs.map(|(k, l)| (k.to_string(), l)).to_vec(), on_change: move |v| tab.set(v) }
            match tab().as_str() {
                "secrets" => rsx! { Leaks { leaks, ignored: g.ignored.len() } },
                "score" => rsx! { ScoreBoard {} },
                "rules" => rsx! { Rules { g } },
                _ => rsx! { Issues { found } },
            }
        }
    }
}

#[component]
fn Issues(found: Vec<(String, Finding)>) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut col = use_signal(String::new);
    let mut rule = use_signal(String::new);
    let mut names: Vec<(String, String)> = found.iter().map(|(c, f)| (f.collection.to_string(), c.clone())).collect();
    names.dedup();
    let mut kinds: Vec<(String, String)> = found.iter().map(|(_, f)| (f.rule.clone(), f.title.clone())).collect();
    kinds.sort();
    kinds.dedup();
    let options = |first: &str, list: Vec<(String, String)>| std::iter::once(SelectOption::new("", first)).chain(list.into_iter().map(|(k, l)| SelectOption::new(k, l))).collect::<Vec<_>>();
    let mut shown: Vec<(String, Finding)> = found.into_iter().filter(|(_, f)| (col().is_empty() || f.collection.to_string() == col()) && (rule().is_empty() || f.rule == rule())).collect();
    shown.sort_by_key(|(_, f)| !f.is_error);
    let total = shown.len();
    rsx! {
        div { class: "ws-row wrap",
            SelectMenu { value: col(), aria_label: "Collection".to_string(), options: options("Every collection", names), on_change: move |v: String| col.set(v) }
            SelectMenu { value: rule(), aria_label: "Rule".to_string(), options: options("Every rule", kinds), on_change: move |v: String| rule.set(v) }
        }
        if shown.is_empty() { p { class: "ws-empty", "Every request keeps the rules." } } else {
            table { class: "ws-table",
                thead { tr { th { "Request" } th { "Collection" } th { "Broken rule" } th {} } }
                tbody {
                    for (i, (c, f)) in shown.into_iter().take(300).enumerate() {
                        tr { key: "{i}",
                            td { button { class: "link-btn", onclick: move |_| items::open_request(st, f.request), "{f.request_name}" } }
                            td { "{c}" }
                            td { "{f.title}" }
                            td { if f.is_error { span { class: "run-verdict fail", "Error" } } else { span { class: "run-verdict stopped", "Warning" } } }
                        }
                    }
                }
            }
            if total > 300 { p { class: "hint", "Showing 300 of {total}. Filter to see the rest." } }
        }
    }
}

/// Name for the vault made from where the secret was.
fn vault_name(l: &Leak) -> String {
    let base = l.field.split('“').nth(1).and_then(|s| s.split('”').next()).unwrap_or(&l.kind);
    let name: String = format!("{} {base}", l.owner.rsplit(" / ").next().unwrap_or_default()).to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    name.split('_').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("_")
}

/// Moves a secret into the vault and puts a variable where it stood.
fn to_vault(mut st: WorkbenchState, l: &Leak) {
    let name = vault_name(l);
    let to = format!("{{{{vault:{name}}}}}");
    let done = match l.place {
        Place::Environment(id) => st.environments.with_mut(|envs| {
            let env = envs.iter_mut().find(|e| e.id == id)?;
            *env = governance::replace_everywhere(env, &l.value, &to)?;
            Some(())
        }),
        Place::Collection(id) => st.collections.with_mut(|cols| {
            let col = cols.iter_mut().find(|c| c.id == id)?;
            // Only the collection itself; its requests are listed on their own.
            let bare = Collection { items: Vec::new(), ..col.clone() };
            let fixed: Collection = governance::replace_everywhere(&bare, &l.value, &to)?;
            *col = Collection { items: std::mem::take(&mut col.items), ..fixed };
            Some(())
        }),
        Place::Request { collection, id } => st.collections.with_mut(|cols| {
            let col = cols.iter_mut().find(|c| c.id == collection)?;
            let r = find_mut(&mut col.items, id)?;
            *r = governance::replace_everywhere(r, &l.value, &to)?;
            Some(())
        }),
    };
    if done.is_none() {
        st.notify("It could not be replaced. Change it by hand.", ToastLevel::Error);
        return;
    }
    super::vault_page::keep(st, &name, &l.value);
    if let Place::Request { id, .. } = l.place {
        // The open tab holds its own copy.
        let fix = |d: &mut RequestDraft| {
            if let Some(new) = (d.id == id).then(|| governance::replace_everywhere(d, &l.value, &to)).flatten() {
                *d = new;
            }
        };
        st.draft.with_mut(fix);
        st.open_tabs.with_mut(|tabs| tabs.iter_mut().for_each(fix));
    }
    st.persist();
}

fn find_mut(items: &mut [CollectionItem], id: Uuid) -> Option<&mut RequestDraft> {
    items.iter_mut().find_map(|i| match i {
        CollectionItem::Request(r) => (r.id == id).then_some(r),
        CollectionItem::Folder(f) => find_mut(&mut f.items, id),
    })
}

#[component]
fn Leaks(leaks: Vec<Leak>, ignored: usize) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut kinds: std::collections::BTreeMap<String, usize> = Default::default();
    for l in &leaks {
        *kinds.entry(l.kind.clone()).or_default() += 1;
    }
    rsx! {
        p { class: "hint", "Passwords, keys and tokens written in requests, variables, scripts and examples. Nothing leaves this computer to find them." }
        div { class: "ws-row wrap", for (k, n) in kinds { span { key: "{k}", class: "ws-pill", "{k}: {n}" } } }
        if leaks.is_empty() { p { class: "ws-empty", "No secrets found." } } else {
            table { class: "ws-table",
                thead { tr { th { "Kind" } th { "Where" } th { "Value" } th {} } }
                tbody {
                    for (i, l) in leaks.into_iter().enumerate() {
                        {
                            let (place, key, masked) = (l.place, l.key.clone(), l.masked());
                            rsx! {
                                tr { key: "{i}",
                                    td { "{l.kind}" }
                                    td {
                                        button { class: "link-btn", onclick: move |_| match place {
                                            Place::Request { id, .. } => items::open_request(st, id),
                                            Place::Collection(id) | Place::Environment(id) => items::open(st, id),
                                        }, "{l.owner}" }
                                        div { class: "hint", "{l.field}" }
                                    }
                                    td { code { "{masked}" } }
                                    td { div { class: "ws-row",
                                        button { class: "btn btn-tag", title: "Keeps the value in your vault and puts a variable here", onclick: { let l = l.clone(); move |_| to_vault(st, &l) }, "Move to vault" }
                                        button { class: "btn btn-ghost", onclick: move |_| { let key = key.clone(); change(st, |g| { g.ignored.insert(key); }) }, "Not a secret" }
                                    } }
                                }
                            }
                        }
                    }
                }
            }
            p { class: "hint", "A secret that was synced or shared before should also be replaced at the service it belongs to." }
        }
        if ignored > 0 { button { class: "link-btn", onclick: move |_| change(st, |g| g.ignored.clear()), "Show {ignored} hidden findings again" } }
    }
}

#[component]
fn Rules(g: Governance) -> Element {
    let st = use_context::<WorkbenchState>();
    rsx! {
        p { class: "hint", "The rules belong to the workspace, so everyone sees the same results." }
        for r in RULES.iter() {
            {
                let on = !g.off.contains(r.key);
                let level = if governance::is_error(&g, r) { "error" } else { "warning" };
                rsx! {
                    div { key: "{r.key}", class: "ws-row rule-row",
                        label { class: "ws-check", input { r#type: "checkbox", checked: on, onchange: move |e| { let on = e.checked(); change(st, |g| { if on { g.off.remove(r.key); } else { g.off.insert(r.key.into()); } }) } }
                            span { "{r.title}" span { class: "hint", " {r.why}" } } }
                        if on { div { class: "ws-push", SelectMenu { value: level, aria_label: format!("Level of {}", r.title), options: vec![SelectOption::new("error", "Error"), SelectOption::new("warning", "Warning")], on_change: move |v: String| change(st, |g| { g.severity.insert(r.key.into(), v); }) } } }
                    }
                }
            }
        }
        h3 { "Your own rules" }
        CustomRules { rules: g.custom.clone(), secrets: false }
        h3 { "Extra secret patterns" }
        CustomRules { rules: g.secret_patterns.clone(), secrets: true }
    }
}

#[component]
fn CustomRules(rules: Vec<CustomRule>, secrets: bool) -> Element {
    let st = use_context::<WorkbenchState>();
    let edit = move |f: &dyn Fn(&mut Vec<CustomRule>)| change(st, |g| f(if secrets { &mut g.secret_patterns } else { &mut g.custom }));
    let pattern_hint = if secrets { "corp_[a-z0-9]{32}" } else { "/v[0-9]+/" };
    rsx! {
        for (i, r) in rules.into_iter().enumerate() {
            {
                let wrong = regex::Regex::new(&r.pattern).is_err();
                let need = if r.required { "must" } else { "not" };
                rsx! {
                    div { key: "{i}", class: "ws-row wrap",
                        input { r#type: "text", placeholder: "Name", aria_label: "Name of the rule", value: "{r.name}", oninput: move |e| { let v = e.value(); edit(&|l| l[i].name = v.clone()) } }
                        if !secrets {
                            SelectMenu { value: r.field.clone(), aria_label: "What is checked".to_string(), options: FIELDS.iter().map(|(k, l)| SelectOption::new(*k, *l)).collect::<Vec<_>>(), on_change: move |v: String| edit(&|l| l[i].field = v.clone()) }
                            SelectMenu { value: need, aria_label: "Condition".to_string(), options: vec![SelectOption::new("must", "must match"), SelectOption::new("not", "must not match")], on_change: move |v: String| edit(&|l| l[i].required = v == "must") }
                        }
                        input { r#type: "text", class: "grow mono", placeholder: pattern_hint, aria_label: "Pattern", aria_invalid: if wrong { "true" } else { "false" }, value: "{r.pattern}", oninput: move |e| { let v = e.value(); edit(&|l| l[i].pattern = v.clone()) } }
                        button { class: "btn-icon", title: "Remove", aria_label: "Remove the rule", onclick: move |_| edit(&|l| { l.remove(i); }), ActionIcon { name: "close", size: 12 } }
                        if wrong { span { class: "field-error", role: "alert", "This is not a valid regular expression." } }
                    }
                }
            }
        }
        button { class: "btn btn-ghost", onclick: move |_| edit(&|l| l.push(CustomRule { name: if secrets { "Company key".into() } else { "My rule".into() }, field: "url".into(), pattern: String::new(), required: true })), ActionIcon { name: "add", size: 13 } "Add" }
    }
}
