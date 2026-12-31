//! Vault: secrets that stay on this computer. Values are masked until shown.

use dioxus::prelude::*;

use crate::storage::JsonStore;
use crate::ui::icons::ActionIcon;
use crate::ui::workbench::state::WorkbenchState;
use crate::ui::ToastLevel;

#[derive(Clone, PartialEq)]
struct Secret {
    name: String,
    /// `None` when the keychain did not return it.
    value: Option<String>,
    in_keychain: bool,
}

fn secrets(st: WorkbenchState) -> Vec<Secret> {
    let vault = &st.vars.read().vault;
    let mut list: Vec<Secret> = vault
        .entries
        .iter()
        .map(|(name, value)| Secret { name: name.clone(), value: Some(value.clone()), in_keychain: false })
        .collect();
    if crate::secrets::os_keychain_available() {
        let store = crate::secrets::open_default_store();
        list.extend(
            vault
                .keychain_rows(&*store)
                .into_iter()
                .map(|(name, value)| Secret { name, value, in_keychain: true }),
        );
    }
    list.sort_by_key(|s| (s.name.to_lowercase(), s.in_keychain));
    list
}

/// Adds a value to the vault of this computer, replacing one with the same name.
pub fn keep(st: WorkbenchState, name: &str, value: &str) {
    let old = secrets(st).into_iter().find(|s| s.name == name);
    match change(st, old.as_ref(), Some((name.to_string(), value.to_string()))) {
        Ok(()) => st.notify(format!("Use it in requests as {{{{vault:{name}}}}}"), ToastLevel::Success),
        Err(e) => st.notify(format!("Could not save to the vault: {e}"), ToastLevel::Error),
    }
}

/// Replaces `old` with `new`. `None` on either side adds or deletes.
fn change(mut st: WorkbenchState, old: Option<&Secret>, new: Option<(String, String)>) -> Result<(), String> {
    let mut vars = (st.vars)();
    let keychain = crate::secrets::os_keychain_available();
    if let Some((name, value)) = &new {
        // Written before the old name is removed, so a keychain error loses nothing.
        if old.map_or(keychain, |o| o.in_keychain) {
            vars.vault.store_in_keychain(&*crate::secrets::open_default_store(), name, value)?;
        } else {
            vars.vault.set(name.clone(), value.clone());
        }
    }
    if let Some(old) = old.filter(|o| new.as_ref().is_none_or(|(name, _)| *name != o.name)) {
        if old.in_keychain {
            vars.vault.delete_from_keychain(&*crate::secrets::open_default_store(), &old.name)?;
        } else {
            vars.vault.entries.remove(&old.name);
        }
    }
    save(&vars.vault, st)?;
    st.vars.set(vars);
    Ok(())
}

/// Each workspace has its own vault file.
fn save(vault: &crate::core::vault::VaultStore, st: WorkbenchState) -> Result<(), String> {
    let store = JsonStore::open_path(&(st.data_root)()).map_err(|e| e.to_string())?;
    vault.save(store.root()).map_err(|e| e.to_string())
}

#[component]
pub fn VaultPage(st: WorkbenchState) -> Element {
    let mut filter = use_signal(String::new);
    let mut new_name = use_signal(String::new);
    let mut new_value = use_signal(String::new);
    let mut error = use_signal(String::new);
    let list = use_memo(move || secrets(st));
    let needle = filter().trim().to_lowercase();
    let keychain = crate::secrets::os_keychain_available();
    let in_file = list.read().iter().filter(|s| !s.in_keychain).count();
    let shown: Vec<Secret> = list().into_iter().filter(|s| s.name.to_lowercase().contains(&needle)).collect();

    let add = use_callback(move |_: ()| {
        let name = new_name().trim().to_string();
        if name.is_empty() {
            return;
        }
        if list.peek().iter().any(|s| s.name == name) {
            error.set(format!("“{name}” already exists."));
            return;
        }
        match change(st, None, Some((name, new_value()))) {
            Ok(()) => {
                new_name.set(String::new());
                new_value.set(String::new());
                error.set(String::new());
            }
            Err(e) => error.set(e),
        }
    });

    rsx! {
        div { class: "vars-page-inner vault-page",
            div { class: "vault-head",
                div { class: "vault-title",
                    h4 { "Vault" }
                    p { class: "srv-hint",
                        if keychain { "Secrets are kept in this computer's keychain. " } else { "Secrets are kept in a file on this computer. " }
                        "They are never synced. Use one with "
                        code { "{{{{vault:name}}}}" }
                        "."
                    }
                }
                input {
                    class: "vault-filter",
                    placeholder: "Search secrets",
                    aria_label: "Search secrets",
                    value: "{filter}",
                    oninput: move |evt: Event<FormData>| filter.set(evt.value()),
                }
            }
            if keychain && in_file > 0 {
                div { class: "vault-note",
                    span { "{in_file} secrets are still in vault.json." }
                    button {
                        class: "btn btn-tag",
                        r#type: "button",
                        onclick: move |_| {
                            let mut vars = (st.vars)();
                            let moved = vars.vault.migrate_entries_to_keychain(&*crate::secrets::open_default_store());
                            match moved.and_then(|_| save(&vars.vault, st)) {
                                Ok(()) => st.vars.clone().set(vars),
                                Err(e) => error.set(e),
                            }
                        },
                        "Move to keychain"
                    }
                }
            }
            if !error().is_empty() {
                p { class: "field-error", role: "alert", "{error}" }
            }
            table { class: "kv-table vault-table",
                thead {
                    tr {
                        th { "Name" }
                        th { "Value" }
                        th { class: "vault-tools", "" }
                    }
                }
                tbody {
                    for secret in shown {
                        SecretRow {
                            key: "{secret.name}-{secret.in_keychain}",
                            st,
                            secret,
                            on_error: move |e: String| error.set(e),
                        }
                    }
                    tr { class: "vault-new",
                        td {
                            input {
                                placeholder: "Add a secret",
                                aria_label: "New secret name",
                                autocapitalize: "off",
                                autocorrect: "off",
                                spellcheck: "false",
                                value: "{new_name}",
                                oninput: move |evt: Event<FormData>| new_name.set(evt.value()),
                                onkeydown: move |evt: Event<KeyboardData>| {
                                    if evt.key() == Key::Enter {
                                        add.call(());
                                    }
                                },
                            }
                        }
                        td {
                            input {
                                r#type: "password",
                                placeholder: "Value",
                                aria_label: "New secret value",
                                value: "{new_value}",
                                oninput: move |evt: Event<FormData>| new_value.set(evt.value()),
                                onkeydown: move |evt: Event<KeyboardData>| {
                                    if evt.key() == Key::Enter {
                                        add.call(());
                                    }
                                },
                            }
                        }
                        td { class: "vault-tools",
                            button {
                                class: "btn btn-tag",
                                r#type: "button",
                                disabled: new_name().trim().is_empty(),
                                onclick: move |_| add.call(()),
                                "Add"
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn SecretRow(st: WorkbenchState, secret: Secret, on_error: EventHandler<String>) -> Element {
    let mut visible = use_signal(|| false);
    let mut confirm = use_signal(|| false);
    let name = secret.name.clone();
    let reference = format!("{{{{vault:{name}}}}}");
    let current = secret.clone();
    let commit = use_callback(move |(name, value): (String, Option<String>)| {
        let secret = &current;
        let name = name.trim().to_string();
        if name == secret.name && value == secret.value {
            return;
        }
        let taken = name != secret.name && secrets(st).iter().any(|s| s.name == name);
        let result = if name.is_empty() {
            Err("A secret needs a name.".to_string())
        } else if taken {
            Err(format!("“{name}” already exists."))
        } else if let Some(value) = value {
            change(st, Some(secret), Some((name, value)))
        } else {
            // Renaming without the value would replace it with nothing.
            Err(format!("The value of “{}” could not be read, so it was not renamed.", secret.name))
        };
        on_error.call(result.err().unwrap_or_default());
    });
    let (name_value, value_name) = (secret.value.clone(), secret.name.clone());
    let old = secret.clone();
    let unreadable = secret.value.is_none();
    let shown_value = secret.value.clone().unwrap_or_default();
    rsx! {
        tr {
            td {
                input {
                    aria_label: "Secret name",
                    autocapitalize: "off",
                    autocorrect: "off",
                    spellcheck: "false",
                    value: "{secret.name}",
                    onchange: move |evt: Event<FormData>| commit.call((evt.value(), name_value.clone())),
                }
            }
            td {
                input {
                    r#type: if visible() { "text" } else { "password" },
                    aria_label: "Value of {name}",
                    placeholder: if unreadable { "Could not be read from the keychain" } else { "" },
                    value: "{shown_value}",
                    onchange: move |evt: Event<FormData>| commit.call((value_name.clone(), Some(evt.value()))),
                }
            }
            td { class: "vault-tools",
                if confirm() {
                    button { class: "btn btn-tag", r#type: "button", onclick: move |_| confirm.set(false), "Cancel" }
                    button {
                        class: "btn btn-ghost danger",
                        r#type: "button",
                        onclick: move |_| on_error.call(change(st, Some(&old), None).err().unwrap_or_default()),
                        "Delete"
                    }
                } else {
                    button {
                        class: "btn-icon",
                        r#type: "button",
                        title: if visible() { "Hide value" } else { "Show value" },
                        aria_label: if visible() { "Hide value" } else { "Show value" },
                        aria_pressed: if visible() { "true" } else { "false" },
                        onclick: move |_| visible.toggle(),
                        ActionIcon { name: "eye", size: 14 }
                    }
                    button {
                        class: "btn-icon",
                        r#type: "button",
                        title: "Copy reference {reference}",
                        aria_label: "Copy reference",
                        onclick: move |_| {
                            crate::ui::copy_to_clipboard(&reference);
                            st.notify("Reference copied", ToastLevel::Success);
                        },
                        ActionIcon { name: "braces", size: 14 }
                    }
                    button {
                        class: "btn-icon",
                        r#type: "button",
                        title: "Delete {name}",
                        aria_label: "Delete {name}",
                        onclick: move |_| confirm.set(true),
                        ActionIcon { name: "close", size: 14 }
                    }
                }
            }
        }
    }
}
