//! Cookie manager: cookies grouped by domain, each edited as one `Set-Cookie` line.

use std::collections::BTreeMap;

use dioxus::prelude::*;

use crate::core::{Cookie, CookieJar};
use crate::ui::icons::ActionIcon;
use crate::ui::workbench::state::WorkbenchState;
use crate::ui::ModalShell;

/// Accepts a host or a pasted address.
fn clean_domain(raw: &str) -> Option<String> {
    let text = raw.trim().to_lowercase();
    let host = text.split_once("://").map_or(text.as_str(), |(_, rest)| rest);
    let host = host.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    let host = match host.rsplit_once(':') {
        Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) && !h.contains(':') => h,
        _ => host,
    };
    let host = host.trim_start_matches('.');
    (!host.is_empty() && !host.contains(char::is_whitespace)).then(|| host.to_string())
}

fn as_line(c: &Cookie) -> String {
    format!("{}={}; Path={}; Domain={}", c.name, c.value, c.path, c.domain)
}

/// Replaces `old` with the cookie written in `line`.
fn save_line(jar: &mut CookieJar, domain: &str, old: Option<&Cookie>, line: &str) -> Result<(), String> {
    let mut parsed = CookieJar::default();
    parsed.store_from_set_cookie(domain, &[line.trim().to_string()]);
    let Some(new) = parsed.cookies.pop() else {
        return Err("Write the cookie as name=value; Path=/".into());
    };
    if let Some(old) = old {
        jar.delete_cookie(&old.domain, &old.name, &old.path);
    }
    jar.upsert(new);
    Ok(())
}

#[derive(Clone, PartialEq)]
struct Editing {
    domain: String,
    old: Option<Cookie>,
    line: String,
}

#[component]
pub fn CookieManager(st: WorkbenchState) -> Element {
    let mut cookies = st.cookies;
    let mut show = st.show_cookies;
    let mut new_domain = use_signal(String::new);
    // Domains added here stay listed until they get a cookie or the dialog closes.
    let mut added = use_signal(Vec::<String>::new);
    let mut editing = use_signal(|| None::<Editing>);
    let mut error = use_signal(String::new);
    let mut confirm_clear = use_signal(|| false);

    let mut groups: BTreeMap<String, Vec<Cookie>> = added().into_iter().map(|d| (d, Vec::new())).collect();
    for c in &cookies.read().cookies {
        groups.entry(c.domain.clone()).or_default().push(c.clone());
    }
    let any = !cookies.read().cookies.is_empty();

    let mut add_domain = move || match clean_domain(&new_domain()) {
        Some(domain) => {
            if !added.peek().contains(&domain) {
                added.write().push(domain.clone());
            }
            new_domain.set(String::new());
            error.set(String::new());
            editing.set(Some(Editing { line: "name=value; Path=/".into(), domain, old: None }));
        }
        None => error.set("Enter a domain such as example.com.".into()),
    };
    let mut save = move || {
        let Some(e) = editing() else { return };
        let mut jar = cookies();
        match save_line(&mut jar, &e.domain, e.old.as_ref(), &e.line) {
            Ok(()) => {
                cookies.set(jar);
                editing.set(None);
                error.set(String::new());
                st.clone().persist();
            }
            Err(e) => error.set(e),
        }
    };

    rsx! {
        ModalShell {
            title: "Cookies".to_string(),
            on_close: move |_| {
                show.set(false);
                st.clone().persist();
            },
            div { class: "modal-body cookie-manager",
                div { class: "cookie-add",
                    input {
                        placeholder: "Type a domain name",
                        aria_label: "Domain name",
                        autocapitalize: "off",
                        autocorrect: "off",
                        spellcheck: "false",
                        value: "{new_domain}",
                        oninput: move |evt: Event<FormData>| new_domain.set(evt.value()),
                        onkeydown: move |evt: Event<KeyboardData>| {
                            if evt.key() == Key::Enter {
                                add_domain();
                            }
                        },
                    }
                    button {
                        class: "btn btn-tag",
                        r#type: "button",
                        disabled: new_domain().trim().is_empty(),
                        onclick: move |_| add_domain(),
                        "Add domain"
                    }
                }
                if !error().is_empty() {
                    p { class: "field-error", role: "alert", "{error}" }
                }
                div { class: "cookie-domains",
                    if groups.is_empty() {
                        p { class: "srv-hint", "No cookies yet. Cookies from responses show up here." }
                    }
                    for (domain, list) in groups {
                        div { key: "{domain}", class: "cookie-domain",
                            div { class: "cookie-domain-head",
                                strong { "{domain}" }
                                span { class: "srv-hint",
                                    if list.len() == 1 { "1 cookie" } else { "{list.len()} cookies" }
                                }
                                button {
                                    class: "btn-icon",
                                    r#type: "button",
                                    title: "Delete all cookies of {domain}",
                                    aria_label: "Delete all cookies of {domain}",
                                    onclick: {
                                        let domain = domain.clone();
                                        move |_| {
                                            cookies.write().cookies.retain(|c| c.domain != domain);
                                            added.write().retain(|d| *d != domain);
                                            if editing.peek().as_ref().is_some_and(|e| e.domain == domain) {
                                                editing.set(None);
                                            }
                                            st.clone().persist();
                                        }
                                    },
                                    ActionIcon { name: "close", size: 13 }
                                }
                            }
                            div { class: "cookie-chips",
                                for c in list {
                                    {
                                        let is_open = editing().is_some_and(|e| e.old.as_ref() == Some(&c));
                                        let (open_c, del_c) = (c.clone(), c.clone());
                                        rsx! {
                                            span {
                                                key: "{c.name} {c.path}",
                                                class: if is_open { "cookie-chip active" } else { "cookie-chip" },
                                                button {
                                                    r#type: "button",
                                                    title: "{c.name} ({c.path})",
                                                    onclick: move |_| {
                                                        error.set(String::new());
                                                        editing.set(Some(Editing {
                                                            domain: open_c.domain.clone(),
                                                            line: as_line(&open_c),
                                                            old: Some(open_c.clone()),
                                                        }));
                                                    },
                                                    "{c.name}"
                                                }
                                                button {
                                                    r#type: "button",
                                                    title: "Delete {c.name}",
                                                    aria_label: "Delete {c.name}",
                                                    onclick: move |_| {
                                                        cookies.write().delete_cookie(&del_c.domain, &del_c.name, &del_c.path);
                                                        if is_open {
                                                            editing.set(None);
                                                        }
                                                        st.clone().persist();
                                                    },
                                                    ActionIcon { name: "close", size: 11 }
                                                }
                                            }
                                        }
                                    }
                                }
                                button {
                                    class: "cookie-new",
                                    r#type: "button",
                                    onclick: {
                                        let domain = domain.clone();
                                        move |_| {
                                            error.set(String::new());
                                            editing.set(Some(Editing {
                                                domain: domain.clone(),
                                                old: None,
                                                line: "name=value; Path=/".into(),
                                            }));
                                        }
                                    },
                                    ActionIcon { name: "add", size: 12 }
                                    "Add cookie"
                                }
                            }
                            if let Some(e) = editing().filter(|e| e.domain == domain) {
                                div { class: "cookie-edit",
                                    textarea {
                                        rows: "3",
                                        aria_label: "Cookie",
                                        spellcheck: "false",
                                        value: "{e.line}",
                                        oninput: move |evt: Event<FormData>| {
                                            if let Some(e) = editing.write().as_mut() {
                                                e.line = evt.value();
                                            }
                                        },
                                    }
                                    div { class: "srv-actions",
                                        button {
                                            class: "btn btn-tag",
                                            r#type: "button",
                                            onclick: move |_| {
                                                editing.set(None);
                                                error.set(String::new());
                                            },
                                            "Cancel"
                                        }
                                        button { class: "btn btn-send", r#type: "button", onclick: move |_| save(), "Save" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if any {
                div { class: "modal-actions",
                    if confirm_clear() {
                        span { class: "srv-hint", "Delete every cookie?" }
                        button { class: "btn btn-tag", r#type: "button", onclick: move |_| confirm_clear.set(false), "Cancel" }
                        button {
                            class: "btn btn-ghost danger",
                            r#type: "button",
                            onclick: move |_| {
                                cookies.write().clear();
                                editing.set(None);
                                confirm_clear.set(false);
                                st.clone().persist();
                            },
                            "Delete all"
                        }
                    } else {
                        button { class: "btn btn-ghost", r#type: "button", onclick: move |_| confirm_clear.set(true), "Delete all cookies" }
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
    fn domains_are_cleaned() {
        assert_eq!(clean_domain(" https://API.example.com:8443/v1?x=1 ").as_deref(), Some("api.example.com"));
        assert_eq!(clean_domain(".example.com").as_deref(), Some("example.com"));
        assert_eq!(clean_domain("two words"), None);
        assert_eq!(clean_domain("https://"), None);
    }

    #[test]
    fn saving_a_line_replaces_the_old_cookie() {
        let mut jar = CookieJar::default();
        save_line(&mut jar, "example.com", None, "a=1; Path=/").unwrap();
        let old = jar.cookies[0].clone();
        save_line(&mut jar, "example.com", Some(&old), "b=2=3; Path=/api").unwrap();
        assert_eq!(jar.cookies.len(), 1);
        assert_eq!(as_line(&jar.cookies[0]), "b=2=3; Path=/api; Domain=example.com");
        let old = jar.cookies[0].clone();
        assert!(save_line(&mut jar, "example.com", Some(&old), "nothing").is_err());
        assert_eq!(jar.cookies.len(), 1);
    }
}
