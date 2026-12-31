//! "Workspaces" dialog: sign in to a sync server, open or create workspaces, manage people.

use dioxus::prelude::*;

use crate::core::sync_server::{
    self as api, Account, Invite, Member, Role, ServerError, ServerEvent, ServerSession, ServerWorkspace,
};
use crate::ui::icons::ActionIcon;
use crate::ui::select_menu::{SelectMenu, SelectOption};
use crate::ui::workbench::server_team::{AccessRequests, ApiKeys, EventRow, GroupsPane, TwoFactor, WorkspaceGroups};
use crate::ui::workbench::server_sync::{active_workspace, open_local_workspace, open_workspace, sync_now};
use crate::ui::workbench::state::WorkbenchState;
use crate::ui::{ModalShell, ToastLevel};

#[derive(Clone, Copy, PartialEq)]
enum Pane {
    New,
    Join,
    Groups,
    Workspace,
    Account,
}

fn date(epoch: i64) -> String {
    chrono::DateTime::from_timestamp(epoch, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%b %-d, %Y, %H:%M").to_string())
        .unwrap_or_default()
}

/// Reads the account again after a call changed it. An ended session returns to the sign-in form.
fn refresh_account(mut st: WorkbenchState) {
    st.server_account.set(api::account());
}

fn note_error(mut st: WorkbenchState, mut error: Signal<String>, e: ServerError) {
    if e == ServerError::SignedOut {
        st.server_account.set(None);
    }
    error.set(e.to_string());
}

#[component]
pub fn ServerDialog(st: WorkbenchState) -> Element {
    let mut show = st.show_server;
    let account = (st.server_account)();
    let title = if account.is_some() { "Workspaces" } else { "PutMan Server" };
    rsx! {
        ModalShell {
            title: title.to_string(),
            z_index: 2300,
            on_close: move |_| {
                show.set(false);
                st.server_account_first.clone().set(false);
            },
            if let Some(account) = account {
                Manage { st, account }
            } else {
                SignIn { st }
            }
        }
    }
}

#[component]
fn Field(
    id: &'static str,
    label: &'static str,
    value: Signal<String>,
    #[props(default = "text")] kind: &'static str,
    #[props(default)] placeholder: &'static str,
    #[props(default)] hint: &'static str,
    #[props(default)] focus: bool,
    on_enter: EventHandler<()>,
) -> Element {
    let mut value = value;
    rsx! {
        div { class: "srv-field",
            label { class: "save-label", r#for: id, "{label}" }
            input {
                id,
                r#type: kind,
                placeholder,
                value: "{value}",
                autocapitalize: "off",
                autocorrect: "off",
                spellcheck: "false",
                onmounted: move |evt| async move {
                    if focus {
                        let _ = evt.set_focus(true).await;
                    }
                },
                oninput: move |evt: Event<FormData>| value.set(evt.value()),
                onkeydown: move |evt: Event<KeyboardData>| {
                    if evt.key() == Key::Enter {
                        on_enter.call(());
                    }
                },
            }
            if !hint.is_empty() {
                span { class: "srv-hint", "{hint}" }
            }
        }
    }
}

#[component]
fn SignIn(st: WorkbenchState) -> Element {
    let url = use_signal(|| {
        // Signing in again to an open server workspace: the address is known.
        let settings = st.app_settings.peek();
        let remote = &settings.cloud_sync.remote_url;
        let known = settings.cloud_sync.is_server_workspace();
        if known {
            remote.split("/git/").next().unwrap_or_default().to_string()
        } else {
            String::new()
        }
    });
    let name = use_signal(String::new);
    let email = use_signal(String::new);
    let password = use_signal(String::new);
    let code = use_signal(String::new);
    let one_time = use_signal(String::new);
    let mut needs_code = use_signal(|| false);
    let mut creating = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);

    let submit = use_callback(move |_: ()| {
        if busy() {
            return;
        }
        busy.set(true);
        error.set(String::new());
        spawn(async move {
            let result = if creating() {
                api::register(&url(), &name(), &email(), &password(), &code()).await
            } else {
                api::sign_in(&url(), &email(), &password(), one_time().trim()).await
            };
            busy.set(false);
            match result {
                Ok(account) => {
                    let mut st = st;
                    st.server_account.set(Some(account));
                    sync_now(st);
                }
                Err(ServerError::NeedsCode(why)) => {
                    // The first answer only asks for the code. A second one says the code was wrong.
                    error.set(if needs_code() { why } else { String::new() });
                    needs_code.set(true);
                }
                Err(e) => error.set(e.to_string()),
            }
        });
    });

    let password_hint = if creating() { "At least 10 characters." } else { "" };
    rsx! {
        div { class: "modal-body srv-signin",
            p { class: "srv-hint",
                "Sync collections and environments through your own server. Without it, everything stays on this computer."
            }
            div { class: "srv-switch", role: "tablist",
                for (is_new, label) in [(false, "Sign in"), (true, "Create account")] {
                    button {
                        key: "{label}",
                        role: "tab",
                        r#type: "button",
                        class: if creating() == is_new { "active" },
                        aria_selected: if creating() == is_new { "true" } else { "false" },
                        onclick: move |_| {
                            creating.set(is_new);
                            error.set(String::new());
                        },
                        "{label}"
                    }
                }
            }
            Field { id: "srv-url", label: "Server address", value: url, placeholder: "https://sync.example.com", focus: true, on_enter: submit }
            if creating() {
                Field { id: "srv-name", label: "Your name", value: name, on_enter: submit }
            }
            Field { id: "srv-email", label: "Email", kind: "email", value: email, on_enter: submit }
            Field {
                id: "srv-password",
                label: "Password",
                kind: "password",
                value: password,
                hint: password_hint,
                on_enter: submit,
            }
            if needs_code() && !creating() {
                Field { id: "srv-one-time", label: "Code from your authenticator app", value: one_time, hint: "A recovery code works too.", focus: true, on_enter: submit }
            }
            if creating() {
                Field {
                    id: "srv-code",
                    label: "Setup or invite code",
                    value: code,
                    hint: "The first account uses the setup code from the server log. Everyone else uses an invite code.",
                    on_enter: submit,
                }
            }
            if !error().is_empty() {
                p { class: "field-error", role: "alert", "{error}" }
            }
        }
        div { class: "modal-actions",
            button { class: "btn btn-ghost", r#type: "button", onclick: move |_| st.show_server.clone().set(false), "Cancel" }
            button {
                class: "btn btn-send",
                r#type: "button",
                disabled: busy() || url().trim().is_empty() || email().trim().is_empty() || password().is_empty(),
                onclick: move |_| submit.call(()),
                if busy() {
                    "Connecting…"
                } else if creating() {
                    "Create account"
                } else {
                    "Sign in"
                }
            }
        }
    }
}

#[component]
fn Manage(st: WorkbenchState, account: Account) -> Element {
    let active_id = active_workspace(st).map(|w| w.id);
    let mut selected = use_signal(|| active_workspace(st).map(|w| w.id).unwrap_or_default());
    let mut search = use_signal(String::new);
    let needle = search().trim().to_lowercase();
    let mut pane = use_signal(|| match () {
        _ if *st.server_account_first.peek() => Pane::Account,
        _ if selected.peek().is_empty() => Pane::New,
        _ => Pane::Workspace,
    });
    let error = use_signal(String::new);

    use_hook(|| {
        spawn(async move {
            match api::workspaces().await {
                Ok(_) => refresh_account(st),
                Err(e) => note_error(st, error, e),
            }
        });
    });

    let current = account.workspaces.iter().find(|w| w.id == selected()).cloned();
    rsx! {
        div { class: "modal-body srv-manage",
            div { class: "srv-list",
                span { class: "srv-list-head", "On this computer" }
                button {
                    class: "srv-item",
                    r#type: "button",
                    title: "Open My Workspace",
                    disabled: active_id.is_none(),
                    onclick: move |_| open_local_workspace(st),
                    ActionIcon { name: "layers", size: 14 }
                    span { class: "side-row-label", "My Workspace" }
                    if active_id.is_none() {
                        ActionIcon { name: "check", size: 13 }
                    }
                }
                span { class: "srv-list-head", title: "{account.url}", "On the server" }
                input {
                    class: "srv-search",
                    placeholder: "Search workspaces",
                    aria_label: "Search workspaces",
                    value: "{search}",
                    oninput: move |evt: Event<FormData>| search.set(evt.value()),
                }
                div { class: "srv-list-scroll",
                    if account.workspaces.is_empty() {
                        p { class: "srv-hint", "No workspaces yet." }
                    }
                    for ws in account.workspaces.iter().filter(|w| w.name.to_lowercase().contains(&needle)).cloned() {
                        {
                            let is_selected = pane() == Pane::Workspace && selected() == ws.id;
                            let is_active = active_id.as_ref() == Some(&ws.id);
                            let id = ws.id.clone();
                            rsx! {
                                button {
                                    key: "{ws.id}",
                                    class: if is_selected { "srv-item selected" } else { "srv-item" },
                                    r#type: "button",
                                    title: "{ws.name}",
                                    onclick: move |_| {
                                        selected.set(id.clone());
                                        pane.set(Pane::Workspace);
                                    },
                                    ActionIcon { name: "users", size: 14 }
                                    span { class: "side-row-label", "{ws.name}" }
                                    if is_active {
                                        ActionIcon { name: "check", size: 13 }
                                    }
                                }
                            }
                        }
                    }
                }
                div { class: "srv-list-foot",
                    for (target, icon, label) in [
                        (Pane::New, "add", "New workspace"),
                        (Pane::Join, "arrow-right", "Join with a code"),
                        (Pane::Groups, "users", "Groups"),
                        (Pane::Account, "sliders", "Account"),
                    ] {
                        button {
                            key: "{label}",
                            class: if pane() == target { "srv-item selected" } else { "srv-item" },
                            r#type: "button",
                            onclick: move |_| pane.set(target),
                            ActionIcon { name: icon, size: 14 }
                            span { class: "side-row-label", "{label}" }
                        }
                    }
                }
            }
            div { class: "srv-pane",
                if !error().is_empty() {
                    p { class: "field-error", role: "alert", "{error}" }
                }
                match (pane(), current) {
                    (Pane::Workspace, Some(ws)) => rsx! {
                        WorkspacePane {
                            key: "{ws.id}",
                            st,
                            account: account.clone(),
                            is_open: active_id.as_ref() == Some(&ws.id),
                            ws,
                        }
                    },
                    (Pane::Join, _) => rsx! {
                        JoinPane {
                            st,
                            on_done: move |id: String| {
                                selected.set(id);
                                pane.set(Pane::Workspace);
                            },
                        }
                    },
                    (Pane::Groups, _) => rsx! { GroupsPane { st } },
                    (Pane::Account, _) => rsx! { AccountPane { st, account: account.clone() } },
                    _ => rsx! { NewPane { st } },
                }
            }
        }
    }
}

#[component]
fn NewPane(st: WorkbenchState) -> Element {
    let name = use_signal(String::new);
    let description = use_signal(String::new);
    let mut copy = use_signal(|| true);
    let mut busy = use_signal(|| false);
    let error = use_signal(String::new);
    let count = st.collections.read().len();

    let create = use_callback(move |_: ()| {
        if busy() || name().trim().is_empty() {
            return;
        }
        busy.set(true);
        spawn(async move {
            let made = api::create_workspace(&name(), &description()).await;
            busy.set(false);
            match made {
                Ok(ws) => {
                    refresh_account(st);
                    if let Some(account) = api::account() {
                        open_workspace(st, &account, &ws, copy());
                    }
                }
                Err(e) => note_error(st, error, e),
            }
        });
    });

    rsx! {
        h4 { "New workspace" }
        p { class: "srv-hint", "A workspace on the server that you can share with your team." }
        Field { id: "srv-ws-name", label: "Name", value: name, focus: true, on_enter: create }
        Field { id: "srv-ws-desc", label: "Description (optional)", value: description, on_enter: create }
        if count > 0 {
            label { class: "srv-check",
                input { r#type: "checkbox", checked: copy(), onchange: move |evt| copy.set(evt.checked()) }
                span { "Start with a copy of what is open now ({count} collections and the environments)" }
            }
        }
        p { class: "srv-hint",
            "Values whose names look like passwords, tokens or keys are never uploaded, and neither is the Vault or the “Local” environment."
        }
        if !error().is_empty() {
            p { class: "field-error", role: "alert", "{error}" }
        }
        div { class: "srv-actions",
            button {
                class: "btn btn-send",
                r#type: "button",
                disabled: busy() || name().trim().is_empty(),
                onclick: move |_| create.call(()),
                if busy() { "Creating…" } else { "Create workspace" }
            }
        }
    }
}

#[component]
fn JoinPane(st: WorkbenchState, on_done: EventHandler<String>) -> Element {
    let code = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let error = use_signal(String::new);
    let join = use_callback(move |_: ()| {
        if busy() || code().trim().is_empty() {
            return;
        }
        busy.set(true);
        spawn(async move {
            let joined = api::accept_invite(&code()).await;
            busy.set(false);
            match joined {
                Ok(ws) => {
                    refresh_account(st);
                    on_done.call(ws.id);
                }
                Err(e) => note_error(st, error, e),
            }
        });
    });
    rsx! {
        h4 { "Join a workspace" }
        p { class: "srv-hint", "Ask an owner of the workspace for an invite code." }
        Field { id: "srv-join", label: "Invite code", value: code, focus: true, on_enter: join }
        if !error().is_empty() {
            p { class: "field-error", role: "alert", "{error}" }
        }
        div { class: "srv-actions",
            button {
                class: "btn btn-send",
                r#type: "button",
                disabled: busy() || code().trim().is_empty(),
                onclick: move |_| join.call(()),
                "Join"
            }
        }
    }
}

fn role_options() -> Vec<SelectOption> {
    Role::ALL.iter().map(|r| SelectOption::new(r.label(), r.label())).collect()
}

/// Prefix of the event kind and its label.
const EVENT_KINDS: [(&str, &str); 9] = [
    ("", "All activity"),
    ("workspace.synced", "Synced changes"),
    ("member.", "Members"),
    ("invite.", "Invites"),
    ("workspace.updated", "Workspace details"),
    ("group.", "Groups"),
    ("secret.", "Shared vault"),
    ("link.", "Links"),
    ("pull.", "Pull requests"),
];

/// Every event with the version the previous sync left behind. Events come newest first.
fn with_previous_sync(events: Vec<ServerEvent>) -> Vec<(ServerEvent, String)> {
    let mut out: Vec<(ServerEvent, String)> = Vec::with_capacity(events.len());
    let mut before = String::new();
    for e in events.into_iter().rev() {
        let next = if e.kind == "workspace.synced" { e.detail.clone() } else { before.clone() };
        out.push((e, std::mem::replace(&mut before, next)));
    }
    out.reverse();
    out
}

/// An action that cannot be undone from the app, waiting for a second click.
#[derive(Clone, PartialEq)]
enum Confirm {
    Remove(Member),
    Leave,
    Delete,
}

#[component]
fn WorkspacePane(st: WorkbenchState, account: Account, ws: ServerWorkspace, is_open: bool) -> Element {
    let mut tab = use_signal(|| "Members");
    let mut error = use_signal(String::new);
    let mut members = use_signal(Vec::<Member>::new);
    let mut invites = use_signal(Vec::<Invite>::new);
    let mut events = use_signal(Vec::<ServerEvent>::new);
    let mut event_kind = use_signal(String::new);
    let mut fresh_code = use_signal(|| None::<Invite>);
    let mut invite_role = use_signal(|| Role::Editor);
    let mut invite_email = use_signal(String::new);
    let mut confirm = use_signal(|| None::<Confirm>);
    let name = use_signal(|| ws.name.clone());
    let description = use_signal(|| ws.description.clone());
    let mut listed = use_signal(|| ws.listed);
    let is_owner = ws.role == Role::Owner;
    let ws_id = use_hook(|| ws.id.clone());

    let load = use_callback({
        let ws_id = ws_id.clone();
        move |_: ()| {
            let id = ws_id.clone();
            spawn(async move {
                let loaded = async {
                    members.set(api::members(&id).await?);
                    if is_owner {
                        invites.set(api::invites(&id).await?);
                    }
                    events.set(api::events(&id).await?);
                    Ok(())
                };
                if let Err(e) = loaded.await {
                    note_error(st, error, e);
                }
            });
        }
    });
    use_hook(|| load.call(()));

    let invite = {
        let id = ws_id.clone();
        move |_| {
            let id = id.clone();
            error.set(String::new());
            spawn(async move {
                match api::create_invite(&id, invite_role(), &invite_email()).await {
                    Ok(made) => {
                        fresh_code.set(Some(made));
                        invite_email.set(String::new());
                        load.call(());
                    }
                    Err(e) => note_error(st, error, e),
                }
            });
        }
    };

    let save_details = use_callback({
        let id = ws_id.clone();
        move |_: ()| {
            let id = id.clone();
            error.set(String::new());
            spawn(async move {
                match api::update_workspace(&id, &name(), &description(), listed()).await {
                    Ok(_) => {
                        refresh_account(st);
                        st.notify("Workspace updated", ToastLevel::Success);
                    }
                    Err(e) => note_error(st, error, e),
                }
            });
        }
    });

    let run_confirmed = {
        let (id, me) = (ws_id.clone(), account.id.clone());
        move |_| {
            let Some(what) = confirm.take() else { return };
            let (id, me) = (id.clone(), me.clone());
            error.set(String::new());
            spawn(async move {
                let result = match &what {
                    Confirm::Remove(m) => api::remove_member(&id, &m.id).await,
                    Confirm::Leave => api::remove_member(&id, &me).await,
                    Confirm::Delete => api::delete_workspace(&id).await,
                };
                match result {
                    Ok(()) if matches!(what, Confirm::Remove(_)) => load.call(()),
                    Ok(()) => {
                        let _ = api::workspaces().await;
                        refresh_account(st);
                        if is_open {
                            open_local_workspace(st);
                        }
                    }
                    Err(e) => note_error(st, error, e),
                }
            });
        }
    };

    let mut tabs = vec!["Members", "Groups", "Activity", "Details"];
    if is_owner {
        tabs.insert(1, "Invites");
    }
    let role_label = ws.role.label();
    rsx! {
        div { class: "srv-pane-head",
            div { class: "srv-pane-title",
                h4 { title: "{ws.name}", "{ws.name}" }
                span { class: "srv-hint", "Your role: {role_label}" }
            }
            if is_open {
                button { class: "btn btn-tag", r#type: "button", onclick: move |_| sync_now(st), "Sync now" }
            } else {
                button {
                    class: "btn btn-send",
                    r#type: "button",
                    onclick: {
                        let (account, ws) = (account.clone(), ws.clone());
                        move |_| open_workspace(st, &account, &ws, false)
                    },
                    "Open"
                }
            }
        }
        div { class: "srv-tabs", role: "tablist",
            for label in tabs {
                button {
                    key: "{label}",
                    role: "tab",
                    r#type: "button",
                    class: if tab() == label { "active" },
                    aria_selected: if tab() == label { "true" } else { "false" },
                    onclick: move |_| {
                        tab.set(label);
                        error.set(String::new());
                    },
                    "{label}"
                }
            }
        }
        if !error().is_empty() {
            p { class: "field-error", role: "alert", "{error}" }
        }
        if let Some(what) = confirm() {
            div { class: "srv-confirm", role: "alertdialog",
                span {
                    match &what {
                        Confirm::Remove(m) => format!("Remove {} from this workspace?", m.name),
                        Confirm::Leave => "Leave this workspace? You need a new invite to come back.".to_string(),
                        Confirm::Delete => "Delete this workspace for everyone?".to_string(),
                    }
                }
                button { class: "btn btn-tag", r#type: "button", onclick: move |_| confirm.set(None), "Cancel" }
                button { class: "btn btn-ghost danger", r#type: "button", onclick: run_confirmed,
                    match &what {
                        Confirm::Remove(_) => "Remove",
                        Confirm::Leave => "Leave",
                        Confirm::Delete => "Delete",
                    }
                }
            }
        }
        div { class: "srv-scroll",
            if tab() == "Members" {
                for m in members() {
                    div { key: "{m.id}", class: "srv-row",
                        div { class: "srv-row-main",
                            span { class: "side-row-label",
                                "{m.name}"
                                if m.id == account.id { " (you)" }
                            }
                            span { class: "srv-hint", "{m.email}" }
                        }
                        if !m.groups.is_empty() {
                            span { class: "ws-pill", title: "Has access through a group", "{m.groups}" }
                        }
                        if is_owner && m.id != account.id && m.direct {
                            SelectMenu {
                                value: m.role.label().to_string(),
                                options: role_options(),
                                aria_label: format!("Role of {}", m.name),
                                on_change: {
                                    let (id, user) = (ws_id.clone(), m.id.clone());
                                    move |label: String| {
                                        let (id, user) = (id.clone(), user.clone());
                                        spawn(async move {
                                            if let Err(e) = api::set_role(&id, &user, Role::from_label(&label)).await {
                                                note_error(st, error, e);
                                            }
                                            load.call(());
                                        });
                                    }
                                },
                            }
                            button {
                                class: "btn-icon",
                                r#type: "button",
                                title: "Remove {m.name}",
                                aria_label: "Remove {m.name}",
                                onclick: {
                                    let m = m.clone();
                                    move |_| confirm.set(Some(Confirm::Remove(m.clone())))
                                },
                                ActionIcon { name: "close", size: 14 }
                            }
                        } else {
                            span { class: "srv-hint", {m.role.label()} }
                        }
                    }
                }
            } else if tab() == "Groups" {
                WorkspaceGroups { st, workspace: ws_id.clone(), is_owner }
            } else if tab() == "Invites" {
                AccessRequests { st, workspace: ws_id.clone(), on_change: move |()| load.call(()) }
                div { class: "srv-invite",
                    div { class: "srv-field",
                        label { class: "save-label", r#for: "srv-invite-email", "Email (optional)" }
                        input {
                            id: "srv-invite-email",
                            placeholder: "Only this address can use the code",
                            value: "{invite_email}",
                            oninput: move |evt: Event<FormData>| invite_email.set(evt.value()),
                        }
                    }
                    SelectMenu {
                        value: invite_role().label().to_string(),
                        options: role_options(),
                        aria_label: "Role for the invite".to_string(),
                        on_change: move |label: String| invite_role.set(Role::from_label(&label)),
                    }
                    button { class: "btn btn-send", r#type: "button", onclick: invite, "Create invite" }
                }
                if let Some(made) = fresh_code() {
                    div { class: "srv-code",
                        code { "{made.code}" }
                        button {
                            class: "btn btn-tag",
                            r#type: "button",
                            onclick: move |_| {
                                crate::ui::copy_to_clipboard(&made.code);
                                st.notify("Invite code copied", ToastLevel::Success);
                            },
                            "Copy"
                        }
                        span { class: "srv-hint", "Send it with the server address {account.url}. It works once and is not shown again." }
                    }
                }
                if invites.read().is_empty() {
                    p { class: "srv-hint", "No open invites." }
                }
                for i in invites() {
                    div { key: "{i.id}", class: "srv-row",
                        div { class: "srv-row-main",
                            span { class: "side-row-label",
                                if i.email.is_empty() { "Anyone with the code" } else { "{i.email}" }
                            }
                            span { class: "srv-hint", "{i.role.label()}, expires {date(i.expires_at)}" }
                        }
                        button {
                            class: "btn btn-tag",
                            r#type: "button",
                            onclick: {
                                let (ws, id) = (ws_id.clone(), i.id.clone());
                                move |_| {
                                    let (ws, id) = (ws.clone(), id.clone());
                                    spawn(async move {
                                        if let Err(e) = api::revoke_invite(&ws, &id).await {
                                            note_error(st, error, e);
                                        }
                                        fresh_code.set(None);
                                        load.call(());
                                    });
                                }
                            },
                            "Revoke"
                        }
                    }
                }
            } else if tab() == "Activity" {
                SelectMenu {
                    value: event_kind(),
                    options: EVENT_KINDS.iter().map(|(v, l)| SelectOption::new(*v, *l)).collect::<Vec<_>>(),
                    aria_label: "Filter activity".to_string(),
                    on_change: move |kind: String| event_kind.set(kind),
                }
                for (e, before) in with_previous_sync(events()).into_iter().filter(|(e, _)| e.kind.starts_with(&event_kind())) {
                    EventRow { key: "{e.id}", st, event: e, before, is_open }
                }
            } else {
                if is_owner {
                    Field { id: "srv-edit-name", label: "Name", value: name, on_enter: save_details }
                    Field { id: "srv-edit-desc", label: "Description", value: description, on_enter: save_details }
                    label { class: "ws-check",
                        input { r#type: "checkbox", checked: listed(), onchange: move |e| listed.set(e.checked()) }
                        "Show in the private API Network. People see the name and can ask for access."
                    }
                    div { class: "srv-actions",
                        button {
                            class: "btn btn-send",
                            r#type: "button",
                            disabled: name().trim().is_empty() || (name() == ws.name && description() == ws.description && listed() == ws.listed),
                            onclick: move |_| save_details.call(()),
                            "Save"
                        }
                    }
                } else {
                    p { if ws.description.is_empty() { "No description." } else { "{ws.description}" } }
                }
                div { class: "srv-danger",
                    button { class: "btn btn-ghost danger", r#type: "button", onclick: move |_| confirm.set(Some(Confirm::Leave)), "Leave workspace" }
                    if is_owner {
                        button { class: "btn btn-ghost danger", r#type: "button", onclick: move |_| confirm.set(Some(Confirm::Delete)), "Delete workspace" }
                    }
                }
            }
        }
    }
}

#[component]
fn AccountPane(st: WorkbenchState, account: Account) -> Element {
    let mut sessions = use_signal(Vec::<ServerSession>::new);
    let mut current = use_signal(String::new);
    let mut new = use_signal(String::new);
    let mut error = use_signal(String::new);
    let load = use_callback(move |_: ()| {
        spawn(async move {
            match api::sessions().await {
                Ok(list) => sessions.set(list),
                Err(e) => note_error(st, error, e),
            }
        });
    });
    use_hook(|| load.call(()));
    let change = use_callback(move |_: ()| {
        error.set(String::new());
        spawn(async move {
            match api::change_password(&current(), &new()).await {
                Ok(()) => {
                    current.set(String::new());
                    new.set(String::new());
                    st.notify("Password changed. Other devices were signed out.", ToastLevel::Success);
                    load.call(());
                }
                Err(e) => note_error(st, error, e),
            }
        });
    });
    rsx! {
        div { class: "srv-pane-head",
            div { class: "srv-pane-title",
                h4 { "{account.name}" }
                span { class: "srv-hint", "{account.email} on {account.url}" }
            }
            button {
                class: "btn btn-tag",
                r#type: "button",
                onclick: move |_| {
                    spawn(async move {
                        api::sign_out().await;
                        refresh_account(st);
                    });
                },
                "Sign out"
            }
        }
        if !error().is_empty() {
            p { class: "field-error", role: "alert", "{error}" }
        }
        div { class: "srv-scroll",
            span { class: "save-label", "Signed-in devices" }
            for s in sessions() {
                div { key: "{s.id}", class: "srv-row",
                    div { class: "srv-row-main",
                        span { class: "side-row-label",
                            if s.device.is_empty() { "Unknown device" } else { "{s.device}" }
                            if s.current { " (this one)" }
                        }
                        span { class: "srv-hint", "Last used {date(s.last_used_at)}" }
                    }
                    if !s.current {
                        button {
                            class: "btn btn-tag",
                            r#type: "button",
                            onclick: {
                                let id = s.id.clone();
                                move |_| {
                                    let id = id.clone();
                                    spawn(async move {
                                        if let Err(e) = api::end_session(&id).await {
                                            note_error(st, error, e);
                                        }
                                        load.call(());
                                    });
                                }
                            },
                            "Sign out"
                        }
                    }
                }
            }
            TwoFactor { st }
            ApiKeys { st }
            div { class: "srv-password",
                Field { id: "srv-pw-old", label: "Current password", kind: "password", value: current, on_enter: change }
                Field { id: "srv-pw-new", label: "New password", kind: "password", value: new, hint: "At least 10 characters.", on_enter: change }
                div { class: "srv-actions",
                    button {
                        class: "btn btn-tag",
                        r#type: "button",
                        disabled: current().is_empty() || new().is_empty(),
                        onclick: move |_| change.call(()),
                        "Change password"
                    }
                }
            }
        }
    }
}
