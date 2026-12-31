//! Settings: keyboard shortcuts, certificates per host, and the data on this computer.
//! Changes in these panes are saved right away.

use dioxus::prelude::*;

use super::items::Field;
use super::state::WorkbenchState;
use super::team_pages::SureButton;
use crate::core::net_settings::{self, HostCert};
use crate::core::shortcuts::{self, Action};
use crate::core::AppSettings;
use crate::ui::icons::ActionIcon;
use crate::ui::ToastLevel;

fn change(st: WorkbenchState, f: impl FnOnce(&mut AppSettings)) {
    st.app_settings.clone().with_mut(f);
    st.persist_local();
}

// ------------------------------------------------------------------ Shortcuts

/// Name of a key as [`shortcuts`] writes it, from the place of the key on the keyboard.
fn by_place(code: &str) -> Option<String> {
    if let Some(l) = code.strip_prefix("Key") {
        return Some(l.to_ascii_lowercase());
    }
    if let Some(d) = code.strip_prefix("Digit").or_else(|| code.strip_prefix("Numpad")).filter(|d| d.len() == 1) {
        return Some(d.to_string());
    }
    let name = match code {
        "Equal" | "NumpadAdd" => "=",
        "Minus" | "NumpadSubtract" => "-",
        "Comma" => ",",
        "Period" | "NumpadDecimal" => ".",
        "Slash" | "NumpadDivide" => "/",
        "Backslash" => "\\",
        "Semicolon" => ";",
        "Quote" => "'",
        "BracketLeft" => "[",
        "BracketRight" => "]",
        "Backquote" => "`",
        "Space" => "space",
        _ => return None,
    };
    Some(name.to_string())
}

fn key_name(key: &Key, code: &str, plain: bool) -> Option<String> {
    let Key::Character(c) = key else {
        return match key {
            Key::Enter => Some("enter".into()),
            Key::Escape => Some("esc".into()),
            Key::ArrowUp => Some("up".into()),
            Key::ArrowDown => Some("down".into()),
            Key::ArrowLeft => Some("left".into()),
            Key::ArrowRight => Some("right".into()),
            Key::ZoomIn => Some("=".into()),
            Key::ZoomOut => Some("-".into()),
            Key::Shift | Key::Control | Key::Alt | Key::Meta | Key::CapsLock | Key::Fn => None,
            // F1 to F12, Delete, Home and so on.
            other => Some(format!("{other}").to_ascii_lowercase()),
        };
    };
    let one = c.chars().next().filter(|_| c.chars().count() == 1);
    match one {
        Some(l) if l.is_ascii_alphabetic() => Some(l.to_ascii_lowercase().to_string()),
        Some('+') => Some("=".into()),
        Some(' ') => Some("space".into()),
        Some(s) if plain && s.is_ascii() => Some(s.to_string()),
        // Shift and Alt change what a key types, and other alphabets have no a to z.
        _ => by_place(code).or_else(|| one.map(|s| s.to_string())),
    }
}

/// What was pressed as `mod+shift+k`, or nothing while only a modifier is down.
pub fn combo_of(evt: &KeyboardEvent) -> Option<String> {
    let m = evt.modifiers();
    let key = key_name(&evt.key(), &format!("{}", evt.code()), !m.shift() && !m.alt())?;
    let mut out = String::new();
    for (on, name) in [(m.meta() || m.ctrl(), "mod+"), (m.alt(), "alt+"), (m.shift(), "shift+")] {
        if on {
            out.push_str(name);
        }
    }
    Some(out + &key)
}

#[component]
pub fn ShortcutsPane() -> Element {
    let st = use_context::<WorkbenchState>();
    let mut query = use_signal(String::new);
    let mut asking = use_signal(|| None::<Action>);
    let mut wrong = use_signal(|| None::<String>);
    let changed = st.app_settings.read().shortcuts.clone();
    let q = query().trim().to_lowercase();
    let fits = |group: &str, name: &str, keys: &str| q.is_empty() || [group, name, keys].iter().any(|t| t.to_lowercase().contains(&q));
    let rows: Vec<(Action, String, bool)> = Action::ALL
        .into_iter()
        .map(|a| (a, shortcuts::combos(&changed, a).iter().map(|c| shortcuts::label(c)).collect::<Vec<_>>().join("  or  "), changed.contains_key(a.key())))
        .filter(|(a, keys, _)| fits(a.label().0, a.label().1, keys))
        .collect();
    let fixed: Vec<(String, &'static str)> = shortcuts::FIXED.iter().map(|(c, n)| (shortcuts::label(c), *n)).filter(|(c, n)| fits("", n, c)).collect();
    let nothing = rows.is_empty() && fixed.is_empty();
    let any = !changed.is_empty();
    rsx! {
        div { class: "settings-card",
            div { class: "settings-card-head",
                h4 { "Keyboard shortcuts" }
                p { class: "hint", "Click Change, then press the new keys. Changes are saved right away." }
            }
            div { class: "ws-row",
                input { class: "ws-grow", r#type: "search", aria_label: "Search shortcuts", placeholder: "Search by name or keys", value: "{query}", oninput: move |e| query.set(e.value()) }
                if any {
                    SureButton { label: "Restore all", sure: "Restore all shortcuts?", on_yes: move |()| { change(st, |s| s.shortcuts.clear()); asking.set(None); wrong.set(None); } }
                }
            }
            if nothing { p { class: "hint", "No shortcut matches “{query}”." } }
            for (a, keys, own) in rows {
                div { key: "{a.key()}", class: "ws-list-row shortcut-row",
                    div { class: "ws-grow",
                        div { "{a.label().1}" }
                        small { class: "hint", "{a.label().0}" }
                    }
                    if asking() == Some(a) {
                        div {
                            class: "shortcut-ask", tabindex: "0", role: "textbox", aria_label: "Press the new keys for {a.label().1}",
                            onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                            onblur: move |_| { asking.set(None); wrong.set(None); },
                            onkeydown: move |e| {
                                e.prevent_default();
                                e.stop_propagation();
                                let Some(combo) = combo_of(&e) else { return };
                                if combo == "esc" {
                                    asking.set(None);
                                    wrong.set(None);
                                    return;
                                }
                                let problem = shortcuts::problem(&st.app_settings.peek().shortcuts, a, &combo);
                                if problem.is_some() {
                                    wrong.set(problem);
                                    return;
                                }
                                change(st, |s| {
                                    if a.defaults() == [combo.as_str()] { s.shortcuts.remove(a.key()); } else { s.shortcuts.insert(a.key().into(), combo); }
                                });
                                asking.set(None);
                                wrong.set(None);
                            },
                            "Press keys… (Esc to cancel)"
                        }
                    } else {
                        if keys.is_empty() { span { class: "hint", "Off" } } else { kbd { class: "shortcut-keys", "{keys}" } }
                        button { class: "btn btn-ghost btn-sm", r#type: "button", onclick: move |_| { wrong.set(None); asking.set(Some(a)); }, "Change" }
                        if own {
                            button {
                                class: "btn btn-ghost btn-sm", r#type: "button",
                                onclick: move |_| {
                                    // A usual combination may meanwhile belong to something else.
                                    let now = st.app_settings.peek().shortcuts.clone();
                                    match a.defaults().iter().find_map(|c| shortcuts::problem(&now, a, c)) {
                                        Some(p) => st.notify(p, ToastLevel::Warn),
                                        None => change(st, |s| { s.shortcuts.remove(a.key()); }),
                                    }
                                },
                                "Restore"
                            }
                        } else {
                            button { class: "btn btn-ghost btn-sm", r#type: "button", onclick: move |_| change(st, |s| { s.shortcuts.insert(a.key().into(), String::new()); }), "Turn off" }
                        }
                    }
                }
                if asking() == Some(a) {
                    if let Some(w) = wrong() { p { class: "ws-error", role: "alert", "{w}" } }
                }
            }
        }
        if !fixed.is_empty() {
            div { class: "settings-card",
                div { class: "settings-card-head", h4 { "Always the same" } p { class: "hint", "These can not be changed." } }
                for (keys, name) in fixed {
                    div { key: "{name}", class: "ws-list-row shortcut-row", span { class: "ws-grow", "{name}" } kbd { class: "shortcut-keys", "{keys}" } }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ Certificates

/// Text field for a file with a button that picks it.
#[component]
fn FileField(label: String, #[props(default)] hint: String, value: String, on_change: EventHandler<String>) -> Element {
    rsx! {
        Field { label, hint,
            div { class: "ws-row",
                input { class: "ws-grow ws-mono", r#type: "text", value: "{value}", onchange: move |e| on_change.call(e.value().trim().to_string()) }
                button {
                    class: "btn btn-secondary", r#type: "button",
                    onclick: move |_| async move {
                        if let Some(f) = rfd::AsyncFileDialog::new().pick_file().await {
                            on_change.call(f.path().display().to_string());
                        }
                    },
                    "Choose…"
                }
            }
        }
    }
}

#[component]
pub fn HostCertsPane() -> Element {
    let st = use_context::<WorkbenchState>();
    let (certs, ca) = {
        let s = st.app_settings.read();
        (s.host_certs.clone(), s.ca_path.clone())
    };
    let ca_missing = !ca.is_empty() && !std::path::Path::new(&ca).is_file();
    rsx! {
        div { class: "settings-card",
            div { class: "settings-card-head",
                h4 { "Certificate authorities" }
                p { class: "hint", "A PEM file with authorities to trust in addition to the usual ones. Saved right away." }
            }
            FileField { label: "CA file", value: ca.clone(), on_change: move |v: String| change(st, |s| s.ca_path = v) }
            if ca_missing { p { class: "ws-error", role: "alert", "There is no file at {ca}" } }
            if !ca.is_empty() { button { class: "btn btn-ghost", r#type: "button", onclick: move |_| change(st, |s| s.ca_path.clear()), "Do not use it" } }
        }
        div { class: "settings-card",
            div { class: "settings-card-head",
                h4 { "Client certificates per host" }
                p { class: "hint", "The first entry that fits the host is used, before the certificate for all hosts above. For HTTP requests. Saved right away." }
            }
            if certs.is_empty() { p { class: "hint", "No host has its own certificate." } }
            for (i, c) in certs.into_iter().enumerate() {
                HostCertRow { key: "{i}", at: i, cert: c }
            }
            button { class: "btn btn-ghost", r#type: "button", onclick: move |_| change(st, |s| s.host_certs.push(HostCert::default())), ActionIcon { name: "add", size: 13 } "Add certificate" }
        }
    }
}

#[component]
fn HostCertRow(at: usize, cert: HostCert) -> Element {
    let st = use_context::<WorkbenchState>();
    let set = move |f: &dyn Fn(&mut HostCert)| change(st, |s| if let Some(c) = s.host_certs.get_mut(at) { f(c) });
    let problem = net_settings::problem(&cert);
    rsx! {
        div { class: "ai-server",
            div { class: "ws-row",
                input { class: "ws-grow ws-mono", r#type: "text", aria_label: "Host", placeholder: "api.example.com, *.example.com or api.example.com:8443", value: "{cert.host}", onchange: move |e| set(&|c| c.host = e.value().trim().to_string()) }
                SureButton { label: "Remove", sure: "Remove this certificate?", on_yes: move |()| change(st, |s| if at < s.host_certs.len() { s.host_certs.remove(at); }) }
            }
            div { class: "settings-grid-2",
                FileField { label: "Certificate", hint: "PEM or PKCS#12 (.p12, .pfx)", value: cert.cert_path.clone(), on_change: move |v: String| set(&|c| c.cert_path = v.clone()) }
                FileField { label: "Key", hint: "Only when the key is not in the same file", value: cert.key_path.clone(), on_change: move |v: String| set(&|c| c.key_path = v.clone()) }
            }
            Field { label: "Passphrase",
                input { r#type: "password", autocomplete: "off", value: "{cert.passphrase}", onchange: move |e| set(&|c| c.passphrase = e.value()) }
            }
            if let Some(p) = problem { p { class: "ws-error", role: "alert", "{p}" } }
        }
    }
}

// ------------------------------------------------------------------ Data

/// Bytes of a file or of everything in a folder.
fn size_of(path: &std::path::Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(path) else { return 0 };
    if !m.is_dir() {
        return m.len();
    }
    std::fs::read_dir(path).map(|d| d.flatten().map(|e| size_of(&e.path())).sum()).unwrap_or(0)
}

fn show_size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.0} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

#[component]
pub fn DataPane(root: String) -> Element {
    let st = use_context::<WorkbenchState>();
    let folder = root.clone();
    let sizes = use_resource(use_reactive!(|folder| async move {
        tokio::task::spawn_blocking(move || {
            let Ok(dir) = std::fs::read_dir(&folder) else { return Vec::new() };
            let mut all: Vec<(String, u64)> = dir.flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), size_of(&e.path()))).collect();
            all.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
            all
        })
        .await
        .unwrap_or_default()
    }));
    let list = sizes().unwrap_or_default();
    let total = show_size(list.iter().map(|(_, n)| n).sum());
    let (past, kept) = {
        let h = st.history.read();
        (h.len(), h.iter().filter(|e| e.response_example.is_some()).count())
    };
    let save_responses = st.app_settings.read().ui.history_save_responses;
    rsx! {
        div { class: "settings-card",
            div { class: "settings-card-head",
                h4 { "On this computer" }
                p { class: "hint", "Everything is kept in one folder. Nothing leaves this computer unless you turn on sync." }
            }
            div { class: "ws-row",
                code { class: "ws-grow ws-clip", title: "{root}", "{root}" }
                button { class: "btn btn-secondary", r#type: "button", onclick: { let root = root.clone(); move |_| crate::core::updater::open_browser_url(&root) }, "Open folder" }
            }
            details {
                summary { "Uses {total}" }
                for (name, n) in list.into_iter().take(20) {
                    div { key: "{name}", class: "ws-list-row", span { class: "ws-grow ws-clip", "{name}" } span { class: "hint", "{show_size(n)}" } }
                }
            }
        }
        div { class: "settings-card",
            div { class: "settings-card-head",
                h4 { "History" }
                p { class: "hint", "{past} requests, {kept} of them with their response." }
            }
            label { class: "ws-check",
                input { r#type: "checkbox", checked: save_responses, onchange: move |e| change(st, |s| s.ui.history_save_responses = e.checked()) }
                "Keep the response of every request in History"
            }
            div { class: "ws-row",
                SureButton {
                    label: "Delete kept responses", sure: "Delete {kept} responses?",
                    on_yes: move |()| {
                        st.history.clone().with_mut(|h| h.iter_mut().for_each(|e| e.response_example = None));
                        st.persist_local();
                        st.notify("The kept responses are gone", ToastLevel::Success);
                    },
                }
                SureButton {
                    label: "Clear history", sure: "Delete {past} requests from History?",
                    on_yes: move |()| {
                        let ids: Vec<_> = st.history.peek().iter().map(|h| h.id).collect();
                        let mut st = st;
                        st.delete_history(&ids);
                    },
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_get_their_plain_name() {
        let c = |s: &str| Key::Character(s.into());
        assert_eq!(key_name(&c("K"), "KeyK", false).as_deref(), Some("k"));
        assert_eq!(key_name(&c("ç"), "KeyC", false).as_deref(), Some("c"));
        assert_eq!(key_name(&c("|"), "Backslash", false).as_deref(), Some("\\"));
        assert_eq!(key_name(&c("+"), "Equal", false).as_deref(), Some("="));
        assert_eq!(key_name(&c("л"), "KeyK", true).as_deref(), Some("k"));
        assert_eq!(key_name(&c(","), "Comma", true).as_deref(), Some(","));
        assert_eq!(key_name(&Key::F5, "F5", true).as_deref(), Some("f5"));
        assert_eq!(key_name(&Key::Shift, "ShiftLeft", false), None);
    }
}
