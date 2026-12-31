//! Parts of the "Workspaces" dialog: groups, access requests, two-step sign-in, API keys and the
//! changes behind a sync.

use dioxus::prelude::*;

use super::state::WorkbenchState;
use super::team_pages::{act, date, SureButton};
use crate::core::sync_server::{self as api, Role, ServerEvent};
use crate::core::sync_team::{self as team, ApiKey, Group, TotpSetup};
use crate::ui::icons::ActionIcon;
use crate::ui::patch_view::PatchView;
use crate::ui::select_menu::{SelectMenu, SelectOption};
use crate::ui::ToastLevel;

fn roles() -> Vec<SelectOption> {
    Role::ALL.iter().map(|r| SelectOption::new(r.label(), r.label())).collect()
}

// ------------------------------------------------------------------ Groups

/// People grouped into teams. A workspace can give a role to a whole group.
#[component]
pub fn GroupsPane(st: WorkbenchState) -> Element {
    let mut groups = use_signal(|| None::<Vec<Group>>);
    let mut open = use_signal(|| None::<String>);
    let mut name = use_signal(String::new);
    let load = use_callback(move |()| act(st, team::groups(), move |list| groups.set(Some(list))));
    use_hook(|| load.call(()));
    let mut create = move || {
        let text = name.take().trim().to_string();
        if !text.is_empty() {
            act(st, async move { team::create_group(&text).await }, move |()| load.call(()));
        }
    };
    rsx! {
        div { class: "srv-pane-head", div { class: "srv-pane-title", h4 { "Groups" } span { class: "srv-hint", "Give a whole team access to a workspace at once." } } }
        div { class: "srv-scroll",
            div { class: "ws-row",
                input { r#type: "text", class: "grow", placeholder: "New group", aria_label: "New group", value: "{name}", oninput: move |e| name.set(e.value()), onkeydown: move |e: Event<KeyboardData>| if e.key() == Key::Enter { create() } }
                button { class: "btn btn-send", disabled: name().trim().is_empty(), onclick: move |_| create(), "Create" }
            }
            if groups().is_some_and(|g| g.is_empty()) { p { class: "srv-hint", "No groups yet." } }
            for g in groups().unwrap_or_default() {
                div { key: "{g.id}", class: "srv-group",
                    button {
                        class: "srv-row srv-row-button", r#type: "button", aria_expanded: if open().as_ref() == Some(&g.id) { "true" } else { "false" },
                        onclick: { let id = g.id.clone(); move |_| open.set(if open().as_ref() == Some(&id) { None } else { Some(id.clone()) }) },
                        ActionIcon { name: "users", size: 14 }
                        span { class: "srv-row-main side-row-label", "{g.name}" }
                        span { class: "srv-hint", if g.members == 1 { "1 person" } else { "{g.members} people" } }
                    }
                    if open().as_ref() == Some(&g.id) { GroupView { group: g.clone(), st, on_change: move |()| load.call(()) } }
                }
            }
        }
    }
}

#[component]
fn GroupView(group: Group, st: WorkbenchState, on_change: EventHandler<()>) -> Element {
    let id = use_hook(|| CopyValue::new(group.id.clone()));
    let mut members = use_signal(Vec::<team::GroupMember>::new);
    let mut email = use_signal(String::new);
    let load = use_callback(move |()| {
        let id = id.peek().clone();
        act(st, async move { team::group_members(&id).await }, move |list| members.set(list));
    });
    use_hook(|| load.call(()));
    let changed = move |()| {
        load.call(());
        on_change.call(());
    };
    rsx! {
        div { class: "srv-group-body",
            for m in members() {
                div { key: "{m.id}", class: "srv-row",
                    div { class: "srv-row-main", span { class: "side-row-label", "{m.name}" } span { class: "srv-hint", "{m.email}" } }
                    if group.lead {
                        label { class: "ws-check",
                            input { r#type: "checkbox", checked: m.lead, onchange: { let user = m.id.clone(); move |e: Event<FormData>| {
                                let (id, user, on) = (id.peek().clone(), user.clone(), e.checked());
                                act(st, async move { team::set_group_lead(&id, &user, on).await }, changed);
                            } } }
                            "Manages the group"
                        }
                        button { class: "btn-icon", r#type: "button", title: "Remove {m.name}", aria_label: "Remove {m.name}",
                            onclick: { let user = m.id.clone(); move |_| {
                                let (id, user) = (id.peek().clone(), user.clone());
                                act(st, async move { team::remove_from_group(&id, &user).await }, changed);
                            } },
                            ActionIcon { name: "close", size: 13 }
                        }
                    } else if m.lead { span { class: "srv-hint", "Manages the group" } }
                }
            }
            if group.lead {
                div { class: "ws-row",
                    input { r#type: "email", class: "grow", placeholder: "Email of someone with an account", aria_label: "Email", value: "{email}", oninput: move |e| email.set(e.value()) }
                    button { class: "btn btn-tag", disabled: email().trim().is_empty(), onclick: move |_| {
                        let (id, mail) = (id.peek().clone(), email.take());
                        act(st, async move { team::add_to_group(&id, mail.trim()).await }, changed);
                    }, "Add" }
                    SureButton { label: "Delete group", sure: "Delete it?", on_yes: move |()| {
                        let id = id.peek().clone();
                        act(st, async move { team::delete_group(&id).await }, move |()| on_change.call(()));
                    } }
                }
            }
        }
    }
}

/// Groups with access to one workspace.
#[component]
pub fn WorkspaceGroups(st: WorkbenchState, workspace: String, is_owner: bool) -> Element {
    let ws = use_hook(|| CopyValue::new(workspace));
    let mut given = use_signal(|| None::<Vec<Group>>);
    let mut mine = use_signal(Vec::<Group>::new);
    let load = use_callback(move |()| {
        let id = ws.peek().clone();
        act(st, async move { team::workspace_groups(&id).await }, move |list| given.set(Some(list)));
        act(st, team::groups(), move |list| mine.set(list));
    });
    use_hook(|| load.call(()));
    let set = use_callback(move |(group, role): (String, Option<Role>)| {
        let id = ws.peek().clone();
        act(st, async move { team::set_workspace_group(&id, &group, role).await }, move |()| load.call(()));
    });
    let has = given().unwrap_or_default();
    let mut free: Vec<SelectOption> = mine().into_iter().filter(|g| !has.iter().any(|h| h.id == g.id)).map(|g| SelectOption::new(g.id, g.name)).collect();
    free.insert(0, SelectOption::new("", "Add a group"));
    rsx! {
        if given().is_some_and(|g| g.is_empty()) { p { class: "srv-hint", "No group has access." } }
        for g in has {
            div { key: "{g.id}", class: "srv-row",
                div { class: "srv-row-main", span { class: "side-row-label", "{g.name}" } span { class: "srv-hint", if g.members == 1 { "1 person" } else { "{g.members} people" } } }
                if is_owner {
                    SelectMenu { value: g.role.label().to_string(), options: roles(), aria_label: format!("Role of {}", g.name),
                        on_change: { let id = g.id.clone(); move |label: String| set.call((id.clone(), Some(Role::from_label(&label)))) } }
                    button { class: "btn-icon", r#type: "button", title: "Remove {g.name}", aria_label: "Remove {g.name}",
                        onclick: { let id = g.id.clone(); move |_| set.call((id.clone(), None)) }, ActionIcon { name: "close", size: 13 } }
                } else { span { class: "srv-hint", {g.role.label()} } }
            }
        }
        if is_owner && free.len() > 1 {
            SelectMenu { value: String::new(), options: free, aria_label: "Add a group".to_string(),
                on_change: move |id: String| if !id.is_empty() { set.call((id, Some(Role::Viewer))) } }
        }
    }
}

/// People who asked to join a listed workspace.
#[component]
pub fn AccessRequests(st: WorkbenchState, workspace: String, on_change: EventHandler<()>) -> Element {
    let ws = use_hook(|| CopyValue::new(workspace));
    let mut list = use_signal(Vec::<team::AccessRequest>::new);
    let load = use_callback(move |()| {
        let id = ws.peek().clone();
        act(st, async move { team::access_requests(&id).await }, move |l| list.set(l));
    });
    use_hook(|| load.call(()));
    let answer = use_callback(move |(user, role): (String, Option<Role>)| {
        let id = ws.peek().clone();
        act(st, async move { team::answer_access(&id, &user, role).await }, move |()| {
            load.call(());
            on_change.call(());
        });
    });
    rsx! {
        if !list.read().is_empty() { span { class: "srv-list-head", "Asking for access" } }
        for r in list() {
            div { key: "{r.id}", class: "srv-row",
                div { class: "srv-row-main", span { class: "side-row-label", "{r.name}" } span { class: "srv-hint", "{r.email}" } if !r.note.is_empty() { span { class: "srv-hint", "“{r.note}”" } } }
                for role in [Role::Viewer, Role::Editor] {
                    button { key: "{role.label()}", class: "btn btn-tag", onclick: { let id = r.id.clone(); move |_| answer.call((id.clone(), Some(role))) }, "Allow as {role.label()}" }
                }
                button { class: "btn btn-ghost", onclick: { let id = r.id.clone(); move |_| answer.call((id.clone(), None)) }, "Decline" }
            }
        }
    }
}

// ------------------------------------------------------------------ Activity

/// One event. A sync opens to show what it changed.
#[component]
pub fn EventRow(st: WorkbenchState, event: ServerEvent, before: String, is_open: bool) -> Element {
    let mut patch = use_signal(|| None::<Result<String, String>>);
    let is_sync = event.kind == "workspace.synced";
    let sentence = event.sentence();
    let show = {
        let to = event.detail.clone();
        move |_| {
            if patch.peek().is_some() {
                patch.set(None);
                return;
            }
            if !is_open {
                patch.set(Some(Err("Open this workspace to see what changed.".into())));
                return;
            }
            let (from, to) = (before.clone(), to.clone());
            let clone = std::path::Path::new(st.data_root.peek().as_str()).join("cloud");
            spawn(async move {
                let made = tokio::task::spawn_blocking(move || crate::core::cloud_sync::patch_between(&clone, &from, &to)).await;
                patch.set(Some(made.unwrap_or_else(|e| Err(e.to_string())).map_err(|_| "These changes are not on this computer yet. Sync and try again.".to_string())));
            });
        }
    };
    rsx! {
        if is_sync {
            button { class: "srv-row srv-row-button", r#type: "button", title: "Show the changes", aria_expanded: if patch().is_some() { "true" } else { "false" }, onclick: show,
                span { class: "srv-row-main side-row-label", "{sentence}" }
                span { class: "srv-hint", "{date(event.at)}" }
            }
        } else {
            div { class: "srv-row", span { class: "srv-row-main side-row-label", title: "{sentence}", "{sentence}" } span { class: "srv-hint", "{date(event.at)}" } }
        }
        match patch() {
            Some(Ok(p)) if p.trim().is_empty() => rsx! { p { class: "srv-hint", "Nothing changed." } },
            Some(Ok(p)) => rsx! { PatchView { patch: p } },
            Some(Err(e)) => rsx! { p { class: "srv-hint", "{e}" } },
            None => rsx! {},
        }
    }
}

// ------------------------------------------------------------------ Account

#[component]
pub fn TwoFactor(st: WorkbenchState) -> Element {
    let mut is_on = use_signal(|| None::<bool>);
    let mut password = use_signal(String::new);
    let mut code = use_signal(String::new);
    let mut setup = use_signal(|| None::<TotpSetup>);
    let mut recovery = use_signal(Vec::<String>::new);
    use_hook(|| act(st, team::two_factor_is_on(), move |on| is_on.set(Some(on))));
    let Some(on) = is_on() else { return rsx! {} };
    rsx! {
        div { class: "srv-password",
            div { class: "ws-row", span { class: "save-label", "Two-step sign-in" } span { class: "ws-pill", if on { "On" } else { "Off" } } }
            if !recovery.read().is_empty() {
                p { "Keep these recovery codes somewhere safe. Each one signs you in once without the app, and they are not shown again." }
                pre { class: "srv-codes", {recovery().join("\n")} }
                div { class: "ws-row",
                    button { class: "btn btn-tag", onclick: move |_| { crate::ui::copy_to_clipboard(&recovery().join("\n")); st.notify("Recovery codes copied", ToastLevel::Success); }, "Copy" }
                    button { class: "btn btn-send", onclick: move |_| recovery.set(Vec::new()), "I saved them" }
                }
            } else if let Some(s) = setup() {
                p { class: "srv-hint", "Add an account to an authenticator app with this key, then type the code it shows." }
                div { class: "srv-code", code { "{s.secret}" } button { class: "btn btn-tag", onclick: { let k = s.secret.clone(); move |_| crate::ui::copy_to_clipboard(&k) }, "Copy the key" } button { class: "btn btn-tag", title: "For apps that open links", onclick: { let k = s.uri.clone(); move |_| crate::ui::copy_to_clipboard(&k) }, "Copy the link" } }
                div { class: "ws-row",
                    input { r#type: "text", inputmode: "numeric", autocomplete: "one-time-code", placeholder: "6-digit code", aria_label: "6-digit code", value: "{code}", oninput: move |e| code.set(e.value()) }
                    button { class: "btn btn-send", disabled: code().trim().is_empty(), onclick: move |_| {
                        let c = code.take();
                        act(st, async move { team::enable_two_factor(c.trim()).await }, move |codes| { setup.set(None); is_on.set(Some(true)); recovery.set(codes); });
                    }, "Turn on" }
                    button { class: "btn btn-ghost", onclick: move |_| setup.set(None), "Cancel" }
                }
            } else {
                p { class: "srv-hint", if on { "Signing in asks for a code from your authenticator app." } else { "Ask for a code from your phone as well as the password." } }
                div { class: "ws-row",
                    input { r#type: "password", placeholder: "Your password", aria_label: "Your password", value: "{password}", oninput: move |e| password.set(e.value()) }
                    if on {
                        input { r#type: "text", placeholder: "Code", aria_label: "Code", value: "{code}", oninput: move |e| code.set(e.value()) }
                        button { class: "btn btn-ghost danger", disabled: password().is_empty() || code().trim().is_empty(), onclick: move |_| {
                            let (p, c) = (password.take(), code.take());
                            act(st, async move { team::disable_two_factor(&p, c.trim()).await }, move |()| is_on.set(Some(false)));
                        }, "Turn off" }
                    } else {
                        button { class: "btn btn-tag", disabled: password().is_empty(), onclick: move |_| {
                            let p = password.take();
                            act(st, async move { team::start_two_factor(&p).await }, move |s| setup.set(Some(s)));
                        }, "Set up" }
                    }
                }
            }
        }
    }
}

#[component]
pub fn ApiKeys(st: WorkbenchState) -> Element {
    let mut keys = use_signal(Vec::<ApiKey>::new);
    let mut name = use_signal(String::new);
    let mut write = use_signal(|| false);
    let mut days = use_signal(|| "90".to_string());
    let mut fresh = use_signal(|| None::<String>);
    let load = use_callback(move |()| act(st, team::keys(), move |k| keys.set(k)));
    use_hook(|| load.call(()));
    rsx! {
        div { class: "srv-password",
            span { class: "save-label", "API keys" }
            p { class: "srv-hint", "For scripts and CI that read or sync your workspaces. A key cannot change your account." }
            if let Some(key) = fresh() {
                div { class: "srv-code", code { "{key}" }
                    button { class: "btn btn-tag", onclick: move |_| { crate::ui::copy_to_clipboard(&key); st.notify("API key copied", ToastLevel::Success); }, "Copy" }
                    span { class: "srv-hint", "Copy it now. It is not shown again." }
                }
            }
            for k in keys() {
                div { key: "{k.id}", class: "srv-row",
                    div { class: "srv-row-main", span { class: "side-row-label", "{k.name}" }
                        span { class: "srv-hint",
                            if k.write { "Read and write" } else { "Read only" }
                            if k.last_used_at > 0 { ", last used {date(k.last_used_at)}" } else { ", never used" }
                            if k.expires_at > 0 { ", ends {date(k.expires_at)}" }
                        }
                    }
                    SureButton { label: "Delete", sure: "Delete it?", on_yes: { let id = k.id.clone(); move |()| { let id = id.clone(); act(st, async move { team::delete_key(&id).await }, move |()| load.call(())) } } }
                }
            }
            div { class: "ws-row wrap",
                input { r#type: "text", placeholder: "Name of the key", aria_label: "Name of the key", value: "{name}", oninput: move |e| name.set(e.value()) }
                SelectMenu { value: if write() { "write" } else { "read" }, aria_label: "What it can do".to_string(), options: vec![SelectOption::new("read", "Read only"), SelectOption::new("write", "Read and write")], on_change: move |v: String| write.set(v == "write") }
                SelectMenu { value: days(), aria_label: "Ends".to_string(), options: vec![SelectOption::new("30", "Ends in 30 days"), SelectOption::new("90", "Ends in 90 days"), SelectOption::new("365", "Ends in a year"), SelectOption::new("0", "Never ends")], on_change: move |v: String| days.set(v) }
                button { class: "btn btn-tag", disabled: name().trim().is_empty(), onclick: move |_| {
                    let (n, w, d) = (name.take(), write(), days().parse().unwrap_or(90));
                    act(st, async move { team::create_key(n.trim(), w, d).await }, move |key| { fresh.set(Some(key)); load.call(()); });
                }, "Create key" }
            }
        }
    }
}

/// Menu of the avatar in the top bar.
#[component]
pub fn AvatarMenu(st: WorkbenchState, on_close: EventHandler<()>) -> Element {
    use super::items::{open_tool, Tool};
    let account = (st.server_account)();
    let unread = super::team_pages::unread(st);
    let show_account = move || {
        st.server_account_first.clone().set(true);
        st.show_server.clone().set(true);
        on_close.call(());
    };
    rsx! {
        div { class: "avatar-backdrop", onclick: move |_| on_close.call(()) }
        div { class: "avatar-menu", role: "menu", tabindex: "-1", onmounted: move |e| async move { let _ = e.set_focus(true).await; },
            onkeydown: move |e: Event<KeyboardData>| if e.key() == Key::Escape { e.stop_propagation(); on_close.call(()) },
            if let Some(a) = &account {
                div { class: "avatar-who", strong { "{a.name}" } span { class: "srv-hint", "{a.email}" } }
                button { role: "menuitem", onclick: move |_| show_account(), ActionIcon { name: "users", size: 14 } "Profile and devices" }
                button { role: "menuitem", onclick: move |_| show_account(), ActionIcon { name: "lock", size: 14 } "Two-step sign-in" }
            } else {
                button { role: "menuitem", onclick: move |_| show_account(), ActionIcon { name: "users", size: 14 } "Sign in to a server" }
            }
            button { role: "menuitem", onclick: move |_| { open_tool(st, Tool::Notifications); on_close.call(()) }, ActionIcon { name: "bell", size: 14 } "Notifications" if unread > 0 { span { class: "ws-pill ws-push", "{unread}" } } }
            button { role: "menuitem", onclick: move |_| { open_tool(st, Tool::Usage); on_close.call(()) }, ActionIcon { name: "history", size: 14 } "Usage" }
            button { role: "menuitem", onclick: move |_| { st.settings_tab_open.clone().set(true); st.show_vars.clone().set(false); st.show_settings.clone().set(true); on_close.call(()) }, ActionIcon { name: "settings", size: 14 } "Settings" }
            if account.is_some() {
                button { role: "menuitem", onclick: move |_| { on_close.call(()); dioxus::core::spawn_forever(async move { api::sign_out().await; st.server_account.clone().set(api::account()); }); }, ActionIcon { name: "arrow-right", size: 14 } "Sign out" }
            }
        }
    }
}
