//! Where the open workspace is kept, in the bottom bar: this computer, a Git folder ("Local View")
//! or a server ("Cloud View"), and how to change it.

use dioxus::prelude::*;

use super::cloud;
use super::items::Field;
use super::state::{PendingWorkspaceSwitch, WorkbenchState};
use super::team_pages::SureButton;
use crate::core::cloud_sync::{status_detail, GitStatus};
use crate::ui::icons::ActionIcon;
use crate::ui::ToastLevel;

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Computer,
    Git,
    Server,
}

fn source(st: WorkbenchState) -> Source {
    let s = st.app_settings.read();
    let c = &s.cloud_sync;
    if c.is_server_workspace() {
        Source::Server
    } else if c.enabled && !(c.remote_url.trim().is_empty() && c.clone_path.trim().is_empty()) {
        Source::Git
    } else {
        Source::Computer
    }
}

/// Last part of an address or a folder, without `.git`.
fn short(place: &str) -> String {
    let p = place.trim().trim_end_matches(['/', '\\']);
    p.rsplit(['/', '\\', ':']).next().unwrap_or(p).trim_end_matches(".git").to_string()
}

/// Why this can not be cloned, or `None`.
fn address_problem(url: &str) -> Option<&'static str> {
    let u = url.trim();
    if u.is_empty() {
        return Some("Enter the address of the repository");
    }
    // Anything that starts like an option would be read as one by git.
    if u.starts_with('-') || u.contains(char::is_whitespace) {
        return Some("This is not an address of a repository");
    }
    let known = ["https://", "http://", "ssh://", "git://", "file://"].iter().any(|p| u.starts_with(p));
    let scp = u.split_once(':').is_some_and(|(host, path)| host.contains('@') && !path.is_empty());
    (!known && !scp && !std::path::Path::new(u).is_dir()).then_some("Use https://…, ssh://… or git@host:team/repo.git")
}

fn connect(st: WorkbenchState, remote: String, folder: String) {
    let mut s = st.app_settings.peek().clone();
    s.cloud_sync.enabled = true;
    s.cloud_sync.remote_url = remote;
    s.cloud_sync.clone_path = folder;
    s.cloud_sync.last_status.clear();
    s.cloud_sync.last_branch.clear();
    s.cloud_sync.record_recent_repo();
    cloud::request_git_switch(st, s);
}

#[component]
pub fn SourceMenu() -> Element {
    let st = use_context::<WorkbenchState>();
    let mut open = use_signal(|| false);
    let now = source(st);
    let sync = st.app_settings.read().cloud_sync.clone();
    let (icon, label) = match now {
        Source::Computer => ("monitor", "This computer".to_string()),
        Source::Server => ("cloud", format!("Cloud View: {}", sync.server_name)),
        Source::Git if sync.last_branch.is_empty() => ("git-branch", "Local View".to_string()),
        Source::Git => ("git-branch", format!("Local View: {}", sync.last_branch)),
    };
    rsx! {
        div { class: "source-menu",
            button {
                class: if open() { "foot-btn active" } else { "foot-btn" },
                title: "Where this workspace is kept", aria_haspopup: "dialog", aria_expanded: "{open()}",
                onclick: move |_| open.toggle(),
                ActionIcon { name: icon, size: 13 }
                span { class: "ws-clip", "{label}" }
            }
            if open() {
                div { class: "avatar-backdrop", onclick: move |_| open.set(false) }
                Panel { now, on_close: move |()| open.set(false) }
            }
        }
    }
}

#[component]
fn Panel(now: Source, on_close: EventHandler<()>) -> Element {
    let st = use_context::<WorkbenchState>();
    let sync = st.app_settings.read().cloud_sync.clone();
    let mut remote = use_signal(String::new);
    let mut folder = use_signal(String::new);
    let mut form = use_signal(|| false);
    let mut tried = use_signal(|| false);
    let busy = (st.cloud_busy)();
    let clone = sync.resolved_clone_path(std::path::Path::new(&(st.data_root)()));
    let status = use_resource(use_reactive!(|(now, clone, busy)| async move {
        if now != Source::Git || busy {
            return None;
        }
        tokio::task::spawn_blocking(move || status_detail(&clone).map_err(|e| e.to_string())).await.ok()
    }));
    let git: Option<Result<GitStatus, String>> = status().flatten();
    let problem = address_problem(&remote());
    let name = if sync.remote_url.trim().is_empty() { short(&sync.clone_path) } else { short(&sync.remote_url) };
    let recent: Vec<_> = sync.recent_repos.iter().filter(|r| !(now == Source::Git && r.matches(&sync.remote_url, &sync.clone_path))).take(5).cloned().collect();
    rsx! {
        div {
            class: "source-panel", role: "dialog", aria_label: "Where this workspace is kept", tabindex: "-1",
            onmounted: move |e| async move { let _ = e.set_focus(true).await; },
            onkeydown: move |e| if e.key() == Key::Escape { e.stop_propagation(); on_close.call(()) },
            match now {
                Source::Computer => rsx! {
                    strong { "Kept on this computer" }
                    p { class: "hint", "Connect a folder with a Git repository to work on collections next to your code, or sign in to a server to share them." }
                },
                Source::Server => rsx! {
                    strong { "Cloud View: {sync.server_name}" }
                    p { class: "hint", "Changes are sent to the server on their own. To use Git, open My Workspace first." }
                },
                Source::Git => rsx! {
                    strong { class: "ws-clip", title: "{sync.remote_url}", "{name}" }
                    match git {
                        Some(Ok(g)) => rsx! {
                            p { class: "ws-row", ActionIcon { name: "git-branch", size: 13 } "{g.branch}" span { class: "hint", "{g.dirty} changed · {g.ahead} to push · {g.behind} to pull" } }
                        },
                        Some(Err(e)) => rsx! { p { class: "ws-error", "{e}" } },
                        None => rsx! { p { class: "hint", "Checking the repository…" } },
                    }
                    div { class: "ws-row wrap",
                        button { class: "btn btn-secondary btn-sm", disabled: busy, onclick: move |_| { cloud::cloud_pull(st); on_close.call(()) }, "Pull" }
                        button { class: "btn btn-secondary btn-sm", disabled: busy, onclick: move |_| { cloud::cloud_push(st); on_close.call(()) }, "Push" }
                        button { class: "btn btn-ghost btn-sm", onclick: move |_| { cloud::open_team_activity(st, false); on_close.call(()) }, "Changes" }
                        button { class: "btn btn-ghost btn-sm", onclick: move |_| { cloud::cloud_open_folder(st); on_close.call(()) }, "Show folder" }
                        SureButton {
                            label: "Disconnect", sure: "Stop using this repository?",
                            on_yes: move |()| {
                                st.app_settings.clone().with_mut(|s| {
                                    s.cloud_sync.enabled = false;
                                    s.cloud_sync.remote_url.clear();
                                    s.cloud_sync.clone_path.clear();
                                    s.cloud_sync.last_status.clear();
                                    s.cloud_sync.last_branch.clear();
                                });
                                st.persist_local();
                                st.notify("Disconnected. Collections stay here, and the folder is not changed.", ToastLevel::Success);
                                on_close.call(());
                            },
                        }
                    }
                },
            }
            if now != Source::Server {
                hr {}
                button {
                    class: "source-line", r#type: "button", disabled: busy,
                    onclick: move |_| { let mut st = st; st.request_workspace_switch(PendingWorkspaceSwitch::LinkFolder); on_close.call(()) },
                    ActionIcon { name: "folder", size: 13 } "Open a folder…"
                }
                button { class: "source-line", r#type: "button", disabled: busy, aria_expanded: "{form()}", onclick: move |_| form.toggle(), ActionIcon { name: "git-merge", size: 13 } "Connect a repository…" }
                if form() {
                    form {
                        class: "ws-form",
                        onsubmit: move |e| {
                            e.prevent_default();
                            if address_problem(&remote()).is_some() {
                                tried.set(true);
                                return;
                            }
                            connect(st, remote().trim().to_string(), folder().trim().to_string());
                            on_close.call(());
                        },
                        Field { label: "Address",
                            input { r#type: "text", placeholder: "git@github.com:team/api.git", value: "{remote}", oninput: move |e| remote.set(e.value()) }
                        }
                        if tried() { if let Some(p) = problem { p { class: "ws-error", role: "alert", "{p}" } } }
                        Field { label: "Folder", hint: "Empty uses a folder of the app.",
                            div { class: "ws-row",
                                input { class: "ws-grow", r#type: "text", value: "{folder}", oninput: move |e| folder.set(e.value()) }
                                button {
                                    class: "btn btn-ghost btn-sm", r#type: "button",
                                    onclick: move |_| async move { if let Some(f) = rfd::AsyncFileDialog::new().pick_folder().await { folder.set(f.path().display().to_string()); } },
                                    "Choose…"
                                }
                            }
                        }
                        button { class: "btn btn-primary btn-sm", r#type: "submit", disabled: busy, "Connect" }
                    }
                }
                if !recent.is_empty() { p { class: "hint", "Recent" } }
                for (i, r) in recent.into_iter().enumerate() {
                    button {
                        key: "{i}", class: "source-line", r#type: "button", disabled: busy, title: "{r.display_target()}",
                        onclick: { let r = r.clone(); move |_| { connect(st, r.remote_url.clone(), r.clone_path.clone()); on_close.call(()) } },
                        ActionIcon { name: "git-branch", size: 13 } span { class: "ws-clip", "{r.short_name()}" }
                    }
                }
            }
            hr {}
            button {
                class: "source-line", r#type: "button",
                onclick: move |_| { st.show_server.clone().set(true); on_close.call(()) },
                ActionIcon { name: "cloud", size: 13 } if now == Source::Server { "Server and workspaces…" } else { "Switch to Cloud View…" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_checked_and_shortened() {
        assert_eq!(short("git@github.com:team/api.git"), "api");
        assert_eq!(short("https://git.test/a/b/"), "b");
        assert_eq!(address_problem("git@github.com:team/api.git"), None);
        assert_eq!(address_problem("https://git.test/a.git"), None);
        assert!(address_problem("--upload-pack=x").is_some());
        assert!(address_problem("nonsense").is_some());
        assert!(address_problem(" ").is_some());
    }
}
