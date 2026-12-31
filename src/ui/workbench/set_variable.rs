//! Right-click on selected text: turn it into a variable, or edit it in place.

use dioxus::prelude::*;

use super::state::WorkbenchState;
use crate::core::cloud_sync::looks_like_secret_key;
use crate::core::VarResolveScope;
use crate::ui::var_hover::VarEditEvent;
use crate::ui::{DismissBackdrop, SelectMenu, SelectOption, ToastLevel};

#[derive(Clone, PartialEq)]
struct Picked {
    text: String,
    x: f64,
    y: f64,
    /// The text sits in a field that can be edited, so it can be replaced.
    editable: bool,
    hidden: bool,
}

const LISTEN: &str = r#"
    if (window.__putmanPickText) document.removeEventListener('contextmenu', window.__putmanPickText, true);
    window.__putmanPickText = (e) => {
        const stage = e.target.closest?.('.workbench-stage');
        if (!stage) return;
        const el = e.target.closest('input, textarea');
        let text = '', editable = false, hidden = false;
        window.__putmanPicked = null;
        if (el) {
            const s = el.selectionStart, n = el.selectionEnd;
            if (s == null || n <= s) return;
            text = el.value.slice(s, n);
            editable = !el.readOnly && !el.disabled;
            hidden = el.type === 'password';
            window.__putmanPicked = { el, s, n };
        } else {
            const sel = window.getSelection();
            if (!sel || sel.isCollapsed || !sel.containsNode(e.target, true)) return;
            text = sel.toString();
        }
        if (!text.trim()) return;
        e.preventDefault();
        e.stopPropagation();
        dioxus.send([text, e.clientX, e.clientY, editable, hidden]);
    };
    document.addEventListener('contextmenu', window.__putmanPickText, true);
    await new Promise(() => {});
"#;

/// Puts `text` in place of the picked text, as if typed: undo works and the field reports it.
fn replace_picked(text: &str) {
    let text = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into());
    document::eval(&format!(
        r#"
        const p = window.__putmanPicked;
        if (p && p.el.isConnected) {{
            p.el.focus();
            p.el.setSelectionRange(p.s, p.n);
            const text = {text};
            if (!document.execCommand(text ? 'insertText' : 'delete', false, text)) {{
                p.el.setRangeText(text, p.s, p.n, 'end');
                p.el.dispatchEvent(new Event('input', {{ bubbles: true }}));
            }}
        }}
        "#
    ));
}

/// `apiKey` for "api key", so the suggestion is usable inside braces.
fn clean_name(name: &str) -> String {
    name.trim().chars().filter(|c| !matches!(c, '{' | '}')).collect::<String>().trim().to_string()
}

fn encode(text: &str) -> String {
    // encodeURIComponent keeps exactly these.
    let keep = |b: u8| b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b);
    text.bytes().map(|b| if keep(b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[component]
pub fn SetVariableMenu(st: WorkbenchState) -> Element {
    let mut picked = use_signal(|| None::<Picked>);
    let mut naming = use_signal(|| false);
    let mut name = use_signal(String::new);
    let mut value = use_signal(String::new);
    let mut scope = use_signal(|| VarResolveScope::Environment);

    use_future(move || async move {
        let mut events = document::eval(LISTEN);
        while let Ok((text, x, y, editable, hidden)) = events.recv::<(String, f64, f64, bool, bool)>().await {
            naming.set(false);
            name.set(String::new());
            value.set(text.clone());
            scope.set(if hidden {
                VarResolveScope::Vault
            } else if st.active_env_id.peek().is_some() {
                VarResolveScope::Environment
            } else {
                VarResolveScope::Collection
            });
            picked.set(Some(Picked { text, x, y, editable, hidden }));
        }
    });
    use_effect(move || {
        let _ = naming();
        if let Some(p) = picked() {
            document::eval(&crate::ui::floating_menu_place_script("set-variable-menu", p.x, p.y));
        }
    });

    let Some(p) = picked() else { return rsx! {} };
    let close = move || {
        let mut picked = picked;
        picked.set(None);
    };
    let text = p.text.clone();
    let cut = p.text.clone();
    let encoded = encode(&p.text);
    let decoded = decode(&p.text).filter(|d| *d != p.text);
    let editable = p.editable;

    let save = move || {
        let name = clean_name(&name.peek());
        if name.is_empty() {
            return;
        }
        let to = *scope.peek();
        super::var_edit::apply(st, VarEditEvent::Create { name: name.clone(), scope: to, value: value.peek().clone() });
        let token = if to == VarResolveScope::Vault { format!("{{{{vault:{name}}}}}") } else { format!("{{{{{name}}}}}") };
        if editable {
            replace_picked(&token);
        }
        st.notify(format!("Saved {token}"), ToastLevel::Success);
        close();
    };
    let risky = scope() != VarResolveScope::Vault && looks_like_secret_key(&name());

    rsx! {
        DismissBackdrop { z_index: 960, on_dismiss: move |_| close() }
        div {
            id: "set-variable-menu",
            class: if naming() { "context-menu set-variable naming" } else { "context-menu set-variable" },
            role: if naming() { "dialog" } else { "menu" },
            style: "left: {p.x}px; top: {p.y}px;",
            onkeydown: move |evt| {
                if evt.key() == Key::Escape {
                    evt.stop_propagation();
                    close();
                }
            },
            if naming() {
                label { class: "set-variable-field",
                    span { "Name" }
                    input {
                        r#type: "text",
                        value: "{name}",
                        placeholder: "Enter variable name",
                        onmounted: move |_| {
                            document::eval("setTimeout(() => document.querySelector('#set-variable-menu input')?.focus(), 30);");
                        },
                        oninput: move |evt: Event<FormData>| name.set(evt.value()),
                        onkeydown: move |evt| {
                            if evt.key() == Key::Enter {
                                save();
                            }
                        },
                    }
                }
                label { class: "set-variable-field",
                    span { "Value" }
                    input {
                        r#type: if p.hidden { "password" } else { "text" },
                        value: "{value}",
                        oninput: move |evt: Event<FormData>| value.set(evt.value()),
                    }
                }
                div { class: "set-variable-field",
                    span { "Scope" }
                    SelectMenu {
                        value: scope().label().to_string(),
                        aria_label: "Scope".to_string(),
                        on_change: move |v: String| {
                            let all = [VarResolveScope::Environment, VarResolveScope::Collection, VarResolveScope::Global, VarResolveScope::Vault];
                            if let Some(s) = all.into_iter().find(|s| s.label() == v) {
                                scope.set(s);
                            }
                        },
                        options: vec![
                            SelectOption::new("environment", "Environment"),
                            SelectOption::new("collection", "Collection"),
                            SelectOption::new("global", "Globals"),
                            SelectOption::new("vault", "Vault"),
                        ],
                    }
                }
                if scope() == VarResolveScope::Environment && (st.active_env_id)().is_none() {
                    p { class: "hint", "No environment is active, so this goes to globals." }
                }
                if risky {
                    p { class: "hint set-variable-warn",
                        "This looks like a secret. "
                        button { class: "link-btn", onclick: move |_| scope.set(VarResolveScope::Vault), "Keep it in the Vault" }
                    }
                }
                button {
                    class: "btn btn-send",
                    disabled: clean_name(&name()).is_empty(),
                    onclick: move |_| save(),
                    "Set variable"
                }
            } else {
                button { class: "menu-item", onclick: move |_| naming.set(true), "Set as variable" }
                div { class: "menu-sep" }
                if editable && !p.hidden {
                    button {
                        class: "menu-item",
                        onclick: move |_| {
                            crate::ui::copy_to_clipboard(&cut);
                            replace_picked("");
                            close();
                        },
                        "Cut"
                    }
                }
                if !p.hidden {
                    button {
                        class: "menu-item",
                        onclick: move |_| {
                            crate::ui::copy_to_clipboard(&text);
                            close();
                        },
                        "Copy"
                    }
                }
                if editable {
                    button {
                        class: "menu-item",
                        onclick: move |_| {
                            spawn(async move {
                                let text = document::eval("return await navigator.clipboard.readText();").await;
                                match text.ok().and_then(|v| v.as_str().map(str::to_string)) {
                                    Some(text) => replace_picked(&text),
                                    None => st.notify("Could not read the clipboard. Paste with the keyboard instead.", ToastLevel::Warn),
                                }
                                close();
                            });
                        },
                        "Paste"
                    }
                    div { class: "menu-sep" }
                    button {
                        class: "menu-item",
                        onclick: move |_| {
                            replace_picked(&encoded);
                            close();
                        },
                        "EncodeURIComponent"
                    }
                    if let Some(decoded) = decoded {
                        button {
                            class: "menu-item",
                            onclick: move |_| {
                                replace_picked(&decoded);
                                close();
                            },
                            "DecodeURIComponent"
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encoding_matches_the_browser() {
        assert_eq!(encode("a b&c=ế!"), "a%20b%26c%3D%E1%BA%BF!");
        assert_eq!(decode("a%20b%26c%3D%E1%BA%BF!").as_deref(), Some("a b&c=ế!"));
        assert_eq!(decode("50%"), None);
        assert_eq!(decode("%zz"), None);
    }

    #[test]
    fn names_lose_braces_and_outer_spaces() {
        assert_eq!(clean_name(" {{host}} "), "host");
        assert_eq!(clean_name("{{}}"), "");
    }
}
