//! Settings, AI: provider and key, what Agent Mode may do, and the tools it can use.

use dioxus::prelude::*;

use super::agent::key_of;
use super::ai_request_page::{effort_options, provider_options, ModelInput};
use super::items::Field;
use super::state::WorkbenchState;
use crate::core::ai::{self, AiSettings, Provider, ToolServer};
use crate::ui::icons::ActionIcon;
use crate::ui::{SelectMenu, SelectOption, ToastLevel};

fn change(st: WorkbenchState, f: impl FnOnce(&mut AiSettings)) {
    st.app_settings.clone().with_mut(|s| f(&mut s.ai));
    st.persist_local();
}

#[component]
pub fn AiSettingsPane() -> Element {
    let st = use_context::<WorkbenchState>();
    let ai = st.app_settings.read().ai.clone();
    let p = ai.provider();
    let approvals: Vec<SelectOption> = ai::APPROVALS.iter().map(|(k, l)| SelectOption::new(*k, *l)).collect();
    rsx! {
        div { class: "settings-card",
            div { class: "settings-card-head",
                h4 { "Model" }
                p { class: "hint", "Used by Agent Mode, and offered first in new AI requests. Changes here are saved right away." }
            }
            div { class: "settings-grid-2",
                Field { label: "Provider",
                    SelectMenu { value: p.key(), aria_label: "Provider".to_string(), options: provider_options(), on_change: move |v: String| change(st, |a| a.provider = v) }
                }
                Field { label: "Effort", hint: "How much the model thinks before it answers.",
                    SelectMenu { value: ai.effort.clone(), aria_label: "Effort".to_string(), options: effort_options(), on_change: move |v: String| change(st, |a| a.effort = v) }
                }
            }
            Field { label: "Model",
                ModelInput { key: "{p.key()}", provider: p.key(), model: ai.model(p), on_change: move |m: String| change(st, |a| { a.models.insert(p.key().into(), m); }) }
            }
            Field { label: "Address", hint: "Empty uses the usual one.",
                input {
                    key: "{p.key()}", r#type: "text", placeholder: if p == Provider::Custom { "https://gateway.example.com/v1" } else { p.default_url() },
                    value: ai.urls.get(p.key()).cloned().unwrap_or_default(),
                    onchange: move |e| change(st, |a| { a.urls.insert(p.key().into(), e.value().trim().into()); }),
                }
            }
            if p != Provider::Ollama { KeyField { key: "{p.key()}", provider: p.key() } }
        }
        div { class: "settings-card",
            div { class: "settings-card-head",
                h4 { "Agent Mode" }
                p { class: "hint", "What it looks up in this workspace is sent to the provider above. Values that look like secrets are replaced with ••• first." }
            }
            Field { label: "Approval",
                SelectMenu { value: ai.approve.clone(), aria_label: "Approval".to_string(), options: approvals, on_change: move |v: String| change(st, |a| a.approve = v) }
            }
            label { class: "ws-check", input { r#type: "checkbox", checked: ai.may_send, onchange: move |e| change(st, |a| a.may_send = e.checked()) } "It may send requests and run collections" }
            label { class: "ws-check", input { r#type: "checkbox", checked: ai.may_change, onchange: move |e| change(st, |a| a.may_change = e.checked()) } "It may change collections and environments" }
            Field { label: "Instructions", hint: "Added to every new chat, for example naming rules of your team.",
                textarea { rows: 3, value: "{ai.instructions}", onchange: move |e| change(st, |a| a.instructions = e.value()) }
            }
            p { class: "hint", "Changes to tools and instructions apply from the next chat on." }
        }
        div { class: "settings-card",
            div { class: "settings-card-head",
                h4 { "Tool servers (MCP)" }
                p { class: "hint", "Programs on this computer that give Agent Mode more tools. They run with your rights, so add only ones you trust." }
            }
            for (i, s) in ai.servers.iter().cloned().enumerate() {
                Server { key: "{i}", at: i, server: s }
            }
            button { class: "btn btn-ghost", r#type: "button", onclick: move |_| change(st, |a| a.servers.push(ToolServer { name: format!("Server {}", a.servers.len() + 1), command: String::new(), on: true })), ActionIcon { name: "add", size: 13 } "Add server" }
        }
    }
}

#[component]
fn KeyField(provider: String) -> Element {
    let st = use_context::<WorkbenchState>();
    let p = Provider::from_key(&provider);
    let mut typed = use_signal(String::new);
    let kept = st.vars.read().vault.keychain_keys.contains(&p.vault_name()) || st.vars.read().vault.entries.contains_key(&p.vault_name());
    let outside = p.env_name().filter(|n| std::env::var(n).is_ok());
    let hint = match (kept, outside) {
        (true, _) => format!("Kept in the vault as {}. Type a new one to replace it.", p.vault_name()),
        (false, Some(n)) => format!("Taken from {n}. A key saved here is used instead."),
        _ => "Kept in the vault of this computer. It is never synced.".to_string(),
    };
    rsx! {
        Field { label: "Key", hint,
            div { class: "ws-row",
                input { class: "ws-grow", r#type: "password", autocomplete: "off", placeholder: if kept { "••••••••" } else { "" }, value: "{typed}", oninput: move |e| typed.set(e.value()) }
                button {
                    class: "btn btn-secondary", r#type: "button", disabled: typed().trim().is_empty(),
                    onclick: move |_| { super::vault_page::keep(st, &p.vault_name(), typed().trim()); typed.set(String::new()); },
                    "Save key"
                }
                button {
                    class: "btn btn-ghost", r#type: "button",
                    onclick: move |_| {
                        let (url, key) = (st.app_settings.peek().ai.url(p), key_of(st, p));
                        spawn(async move {
                            match ai::models(p, &url, &key).await {
                                Ok(_) => st.notify("The provider accepts the key", ToastLevel::Success),
                                Err(e) => st.notify(e, ToastLevel::Error),
                            }
                        });
                    },
                    "Test"
                }
            }
        }
    }
}

#[component]
fn Server(at: usize, server: ToolServer) -> Element {
    let st = use_context::<WorkbenchState>();
    let mut found = use_signal(|| None::<Result<Vec<String>, String>>);
    let mut busy = use_signal(|| false);
    let set = move |f: &dyn Fn(&mut ToolServer)| change(st, |a| if let Some(s) = a.servers.get_mut(at) { f(s) });
    let command = server.command.clone();
    rsx! {
        div { class: "ai-server",
            div { class: "ws-row",
                input { r#type: "checkbox", aria_label: "Use this server", checked: server.on, onchange: move |e| set(&|s| s.on = e.checked()) }
                input { r#type: "text", aria_label: "Name", value: "{server.name}", oninput: move |e| set(&|s| s.name = e.value()) }
                input { class: "ws-grow ws-mono", r#type: "text", aria_label: "Command", placeholder: "npx -y @modelcontextprotocol/server-filesystem ~/project", value: "{server.command}", oninput: move |e| set(&|s| s.command = e.value()) }
                button {
                    class: "btn btn-ghost", r#type: "button", disabled: busy() || server.command.trim().is_empty(),
                    onclick: move |_| {
                        let command = command.clone();
                        busy.set(true);
                        spawn(async move {
                            let got = tokio::task::spawn_blocking(move || crate::core::agent_tools::of_server(0, &command)).await;
                            let got = got.unwrap_or_else(|e| Err(e.to_string()));
                            found.set(Some(got.map(|t| t.into_iter().map(|t| t.name.trim_start_matches("s0__").to_string()).collect())));
                            busy.set(false);
                        });
                    },
                    if busy() { "Starting…" } else { "Test" }
                }
                button { class: "btn-icon", r#type: "button", title: "Remove", aria_label: "Remove server", onclick: move |_| change(st, |a| if at < a.servers.len() { a.servers.remove(at); }), ActionIcon { name: "delete", size: 13 } }
            }
            match found() {
                Some(Ok(t)) => rsx! { p { class: "hint", "{t.len()} tools: {t.join(\", \")}" } },
                Some(Err(e)) => rsx! { p { class: "ws-error", "{e}" } },
                None => rsx! {},
            }
        }
    }
}
