//! Workspaces on a `putman-server`: opening them and keeping them in sync in the background.
//!
//! Each server workspace has its own storage folder, so opening one never touches the local
//! workspace.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;

use crate::core::assets::export_used_assets;
use crate::core::cloud_sync::{
    detect_git_conflicts, finish_server_conflict, is_rebase_in_progress, mark_applied,
    sync_server_workspace, ServerSyncError, ServerSyncInput, ServerSyncOutput,
};
use crate::core::sync_server::{self as api, Account, ServerError, ServerWorkspace};
use crate::core::{AppSettings, Collection, Environment, VariableContext};
use crate::storage::JsonStore;
use crate::ui::workbench::cloud::open_conflicts_if_any;
use crate::ui::workbench::state::{sync_env_vars, PendingWorkspaceSwitch, WorkbenchState};
use crate::ui::ToastLevel;

const POLL_EVERY: Duration = Duration::from_secs(15);
/// Wait for a burst of edits to end before syncing.
const SETTLE: Duration = Duration::from_millis(1200);

#[derive(Debug, Clone, PartialEq, Default)]
pub enum ServerStatus {
    #[default]
    Waiting,
    Syncing,
    Synced,
    ViewOnly,
    Offline,
    SignedOut,
    NoAccess,
    Conflict,
    Failed(String),
}

impl ServerStatus {
    /// Label, icon and explanation for the header.
    pub fn describe(&self) -> (&'static str, &'static str, String) {
        match self {
            Self::Waiting => ("Not synced yet", "cloud", "Waiting for the first sync.".into()),
            Self::Syncing => ("Syncing…", "refresh", "Sending and receiving changes.".into()),
            Self::Synced => ("Synced", "check", "Everyone has the latest version. Click to sync now.".into()),
            Self::ViewOnly => (
                "View only",
                "eye",
                "You can see updates, but your edits stay on this computer and the next update replaces them.".into(),
            ),
            Self::Offline => (
                "Offline",
                "cloud",
                "The server cannot be reached. Your changes are saved here and sync later.".into(),
            ),
            Self::SignedOut => ("Sign in to sync", "users", "Your session has ended.".into()),
            Self::NoAccess => (
                "No access",
                "warn",
                "You are no longer a member, or the workspace was deleted. Your copy stays on this computer.".into(),
            ),
            Self::Conflict => ("Conflict", "git-merge", "The same item was changed twice. Choose a version.".into()),
            Self::Failed(e) => ("Sync failed", "warn", e.clone()),
        }
    }
}

/// What the last sync compared against, to notice edits that do not touch collections.
pub type SharedValues = (Vec<Environment>, HashMap<String, String>);

/// The active server workspace as last seen, or a placeholder when signed out.
pub fn active_workspace(st: WorkbenchState) -> Option<ServerWorkspace> {
    let settings = st.app_settings.read();
    let cs = &settings.cloud_sync;
    if !cs.is_server_workspace() {
        return None;
    }
    let known = st
        .server_account
        .read()
        .as_ref()
        .and_then(|a| a.workspaces.iter().find(|w| w.id == cs.server_id).cloned());
    Some(known.unwrap_or_else(|| ServerWorkspace {
        id: cs.server_id.clone(),
        name: cs.server_name.clone(),
        ..Default::default()
    }))
}

/// Each server workspace lives in `workspaces/<id>`.
fn is_workspace_folder(root: &str, id: &str) -> bool {
    let root = Path::new(root);
    !id.is_empty()
        && root.file_name().is_some_and(|n| n == id)
        && root.parent().and_then(Path::file_name).is_some_and(|n| n == "workspaces")
}

fn workspace_root(id: &str) -> Result<PathBuf, String> {
    let store = JsonStore::open_default().map_err(|e| e.to_string())?;
    Ok(store.root().join("workspaces").join(id))
}

/// Switches to a server workspace. With `copy_current`, a new workspace starts with everything
/// that is open now.
pub fn open_workspace(mut st: WorkbenchState, account: &Account, ws: &ServerWorkspace, copy_current: bool) {
    if let Err(e) = try_open(&mut st, account, ws, copy_current) {
        st.notify(format!("Could not open the workspace: {e}"), ToastLevel::Error);
    }
}

fn try_open(st: &mut WorkbenchState, account: &Account, ws: &ServerWorkspace, copy_current: bool) -> Result<(), String> {
    let mut settings = (st.app_settings)();
    if settings.cloud_sync.server_id == ws.id && settings.cloud_sync.is_server_workspace() {
        return Ok(());
    }
    let current_root = PathBuf::from((st.data_root)());
    let local_root = if settings.cloud_sync.is_server_workspace() {
        settings.cloud_sync.local_root.clone()
    } else {
        current_root.display().to_string()
    };
    settings.cloud_sync = crate::core::CloudSyncSettings {
        enabled: true,
        remote_url: account.remote_url(ws),
        server_id: ws.id.clone(),
        server_name: ws.name.clone(),
        local_root,
        ..Default::default()
    };
    let target = JsonStore::open(workspace_root(&ws.id)?).map_err(|e| e.to_string())?;
    settings.storage_root = target.root().display().to_string();
    if !target.root().join("snapshot.json").is_file() {
        // Start from an explicit empty state: the store's default has sample data in it.
        let mut snap = st.build_snapshot(settings.clone(), String::new(), copy_current);
        snap.history.clear();
        snap.trash.clear();
        snap.open_tabs.clear();
        snap.responses.clear();
        snap.active_request_id = None;
        snap.cookies = Default::default();
        snap.show_settings = false;
        if copy_current {
            export_used_assets(&current_root, target.root(), &snap.collections)?;
        } else {
            snap.environments.clear();
            snap.active_environment_id = None;
            snap.active_collection_id = None;
            snap.variables = VariableContext::default();
        }
        snap.variables.vault.save(target.root()).map_err(|e| e.to_string())?;
        if copy_current {
            // Requests refer to vault entries by name.
            (st.vars)().vault.save(target.root()).map_err(|e| e.to_string())?;
        }
        target.save(&snap).map_err(|e| e.to_string())?;
    }
    st.show_server.set(false);
    st.request_workspace_switch(PendingWorkspaceSwitch::Workspace(Box::new(settings)));
    Ok(())
}

/// Goes back to the workspace that lives only on this computer.
pub fn open_local_workspace(mut st: WorkbenchState) {
    let mut settings = (st.app_settings)();
    if !settings.cloud_sync.is_server_workspace() {
        return;
    }
    let saved = settings.cloud_sync.local_root.clone();
    let root = if Path::new(&saved).is_dir() {
        saved
    } else {
        match JsonStore::open_default() {
            Ok(store) => store.root().display().to_string(),
            Err(e) => return st.notify(format!("Could not open the local workspace: {e}"), ToastLevel::Error),
        }
    };
    settings.storage_root = root;
    // The local workspace keeps its own sync settings.
    settings.cloud_sync = Default::default();
    st.show_server.set(false);
    st.request_workspace_switch(PendingWorkspaceSwitch::Workspace(Box::new(settings)));
}

/// Switches to a workspace by id, empty for the local one, and then opens a request or page of it.
pub fn open_elsewhere(mut st: WorkbenchState, id: &str, open: Option<(uuid::Uuid, bool)>) {
    st.open_after_switch.set(open);
    if id.is_empty() {
        return open_local_workspace(st);
    }
    let account = st.server_account.peek().clone();
    if let Some((account, ws)) = account.and_then(|a| a.workspaces.iter().find(|w| w.id == id).cloned().map(|w| (a, w))) {
        open_workspace(st, &account, &ws, false);
    }
}

/// Runs right after the storage folder changed.
pub fn after_switch(mut st: WorkbenchState, asked: AppSettings) {
    if let Some((id, request)) = st.open_after_switch.take() {
        if request { super::items::open_request(st, id) } else { super::items::open(st, id) }
    }
    if let Some(p) = st.import_after_switch.take() {
        super::network_page::finish(st, p);
    }
    let mut live = (st.app_settings)();
    live.ui = asked.ui;
    if asked.cloud_sync.is_server_workspace() && live.storage_root == asked.storage_root {
        // The address or name may have changed since this folder was last open.
        if live.cloud_sync.server_id != asked.cloud_sync.server_id || live.cloud_sync.remote_url != asked.cloud_sync.remote_url {
            live.cloud_sync = asked.cloud_sync;
        }
    }
    let is_server = live.cloud_sync.is_server_workspace();
    st.app_settings.set(live);
    st.server_status.set(ServerStatus::Waiting);
    st.server_head.set(String::new());
    st.server_shared.set(None);
    st.server_pending.set(is_server);
    st.persist_local();
    if is_server {
        sync_now(st);
    }
}

/// Called after every save. Schedules a sync when shared content may have changed.
pub fn note_saved(mut st: WorkbenchState, collections_saved: bool) {
    if !st.app_settings.peek().cloud_sync.is_server_workspace() {
        return;
    }
    let values_changed = st.server_shared.peek().as_ref().is_some_and(|(envs, globals)| {
        *envs != *st.environments.peek() || *globals != st.vars.peek().global
    });
    if !collections_saved && !values_changed {
        return;
    }
    st.server_pending.set(true);
    let generation = *st.server_edits.peek() + 1;
    st.server_edits.set(generation);
    // Not tied to the calling component: a dialog may close before the sync ends.
    spawn_forever(async move {
        tokio::time::sleep(SETTLE).await;
        if *st.server_edits.peek() == generation {
            sync(st, false).await;
        }
    });
}

pub fn sync_now(st: WorkbenchState) {
    spawn_forever(async move { sync(st, true).await });
}

/// Background loop. Picks up changes from other people and retries after a failure.
pub async fn watch(mut st: WorkbenchState) {
    let account = tokio::task::spawn_blocking(api::account).await.ok().flatten();
    st.server_account.set(account);
    while st.data_root.peek().is_empty() {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let mut round = 0usize;
    loop {
        sync(st, false).await;
        // Once a minute is enough for notifications.
        if round.is_multiple_of(4) && st.server_account.peek().is_some() {
            if let Ok(list) = crate::core::sync_team::notifications().await {
                st.server_notices.set(list);
            }
        }
        round += 1;
        tokio::time::sleep(POLL_EVERY).await;
    }
}

async fn sync(mut st: WorkbenchState, asked: bool) {
    let Some(ws) = active_workspace_now(st) else { return };
    if *st.cloud_busy.peek() {
        if asked {
            st.server_pending.set(true);
        }
        return;
    }
    let root = st.data_root.peek().clone();
    if root.is_empty() || st.conflict_state.peek().is_some() {
        return;
    }
    if !is_workspace_folder(&root, &ws) {
        // Never mix a server workspace with content from another folder.
        st.server_status.set(ServerStatus::Failed("This folder belongs to another workspace.".into()));
        return;
    }
    // The user closed the conflict page to look at something. Do not force it open again.
    if !asked && *st.server_status.peek() == ServerStatus::Conflict {
        return;
    }
    if asked {
        st.server_status.set(ServerStatus::Syncing);
    }
    st.cloud_busy.set(true);
    let status = sync_once(st, &ws, &root).await;
    st.cloud_busy.set(false);
    // The user may have opened another workspace while this ran.
    if *st.data_root.peek() == root {
        if let Some(status) = status {
            if *st.server_status.peek() != status {
                if let ServerStatus::Failed(e) = &status {
                    st.log_error(format!("☁ [Server] {e}"));
                }
                st.server_status.set(status);
            }
        }
    }
}

fn active_workspace_now(st: WorkbenchState) -> Option<String> {
    let settings = st.app_settings.peek();
    settings.cloud_sync.is_server_workspace().then(|| settings.cloud_sync.server_id.clone())
}

/// Returns the new status, or `None` when this run was overtaken by a workspace switch.
async fn sync_once(mut st: WorkbenchState, id: &str, root: &str) -> Option<ServerStatus> {
    let ws = match api::workspace(id).await {
        Ok(ws) => ws,
        Err(ServerError::Offline(_)) => return Some(ServerStatus::Offline),
        Err(ServerError::SignedOut) => return Some(ServerStatus::SignedOut),
        Err(ServerError::NotFound(_)) => return Some(ServerStatus::NoAccess),
        Err(ServerError::Refused(e) | ServerError::NeedsCode(e)) => return Some(ServerStatus::Failed(e)),
    };
    let account = api::account()?;
    if *st.data_root.peek() != root {
        return None;
    }
    if st.server_account.peek().as_ref() != Some(&account) {
        st.server_account.set(Some(account.clone()));
    }
    if st.app_settings.peek().cloud_sync.server_name != ws.name {
        st.app_settings.with_mut(|s| s.cloud_sync.server_name = ws.name.clone());
        st.persist_local();
    }
    let done = done_status(&ws);
    let settled = *st.server_status.peek() == done;
    if settled && !*st.server_pending.peek() && ws.head == *st.server_head.peek() {
        return Some(done);
    }

    st.server_status.set(ServerStatus::Syncing);
    st.server_pending.set(false);
    let input = input_for(st, &account, &ws, root);
    let ran = tokio::task::spawn_blocking(move || {
        let result = sync_server_workspace(&input);
        (result, input)
    })
    .await;
    take_result(st, root, ran, done).await
}

fn done_status(ws: &ServerWorkspace) -> ServerStatus {
    if ws.role.can_edit() {
        ServerStatus::Synced
    } else {
        ServerStatus::ViewOnly
    }
}

fn input_for(st: WorkbenchState, account: &Account, ws: &ServerWorkspace, root: &str) -> ServerSyncInput {
    ServerSyncInput {
        data_root: PathBuf::from(root),
        clone: Path::new(root).join("cloud"),
        remote: account.remote_url(ws),
        author_name: account.name.clone(),
        author_email: account.email.clone(),
        can_edit: ws.role.can_edit(),
        collections: st.collections.peek().clone(),
        environments: st.environments.peek().clone(),
        variables: st.vars.peek().clone(),
    }
}

/// Every conflict has an answer: shows the merged result and sends it.
pub fn finish_conflict(mut st: WorkbenchState) {
    let Some(ws) = active_workspace(st) else { return };
    let Some(account) = api::account() else {
        st.conflict_state.set(None);
        st.server_status.set(ServerStatus::SignedOut);
        return;
    };
    let root = st.data_root.peek().clone();
    if !is_workspace_folder(&root, &ws.id) {
        return;
    }
    spawn_forever(async move {
        while *st.cloud_busy.peek() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        st.cloud_busy.set(true);
        // Runs again when the user typed during the merge, so those edits are included.
        let status = loop {
            let input = input_for(st, &account, &ws, &root);
            let ran = tokio::task::spawn_blocking(move || {
                let result = finish_server_conflict(&input);
                (result, input)
            })
            .await;
            match take_result(st, &root, ran, done_status(&ws)).await {
                Some(ServerStatus::Syncing) => continue,
                other => break other,
            }
        };
        st.cloud_busy.set(false);
        let Some(status) = status else { return };
        let settled = status == done_status(&ws);
        if status != ServerStatus::Conflict {
            st.conflict_state.set(None);
        }
        st.server_status.set(status);
        if settled {
            st.server_pending.set(true);
            sync(st, true).await;
        }
    });
}

type Ran = Result<(Result<ServerSyncOutput, ServerSyncError>, ServerSyncInput), tokio::task::JoinError>;

/// Shows what a merge produced. `Syncing` means the user edited meanwhile and it must run again.
async fn take_result(mut st: WorkbenchState, root: &str, ran: Ran, done: ServerStatus) -> Option<ServerStatus> {
    if *st.data_root.peek() != root {
        return None;
    }
    let (result, input) = match ran {
        Ok(r) => r,
        Err(e) => {
            st.server_pending.set(true);
            return Some(ServerStatus::Failed(e.to_string()));
        }
    };
    match result {
        Ok(out) => {
            if let Some((collections, environments, globals)) = out.loaded {
                let edited_meanwhile = *st.collections.peek() != input.collections
                    || *st.environments.peek() != input.environments
                    || st.vars.peek().global != input.variables.global;
                if edited_meanwhile {
                    // Showing it now would drop those edits. The next run merges both.
                    st.server_pending.set(true);
                    return Some(ServerStatus::Syncing);
                }
                show(st, collections, environments, globals);
                let head = out.head.clone();
                let marked = tokio::task::spawn_blocking(move || mark_applied(&input.clone, &head)).await;
                if let Ok(Err(e)) = marked {
                    return Some(ServerStatus::Failed(e.to_string()));
                }
            }
            st.server_shared.set(Some((st.environments.peek().clone(), st.vars.peek().global.clone())));
            let changed = !st.server_head.peek().is_empty() && *st.server_head.peek() != out.head;
            st.server_head.set(out.head);
            if changed {
                let ws = st.app_settings.peek().cloud_sync.server_name.clone();
                let who = super::items::me(st);
                let message = crate::core::integrations::Message { event: "synced", title: format!("{ws} was synced"), text: format!("{who} has the latest version."), about: ws };
                super::integrations::fire(st, message, &[]);
            }
            Some(done)
        }
        Err(ServerSyncError::Conflict) => {
            let clone = input.clone.clone();
            let found = tokio::task::spawn_blocking(move || {
                (detect_git_conflicts(&clone).unwrap_or_default(), is_rebase_in_progress(&clone))
            })
            .await;
            let (files, rebasing) = found.unwrap_or_default();
            open_conflicts_if_any(st, input.clone, files, rebasing);
            st.server_pending.set(true);
            Some(ServerStatus::Conflict)
        }
        Err(ServerSyncError::Failed(e)) => {
            st.server_pending.set(true);
            Some(ServerStatus::Failed(e))
        }
    }
}

/// Puts synced content on screen and leaves the user's selection and unsaved work alone.
fn show(
    mut st: WorkbenchState,
    collections: Vec<Collection>,
    environments: Vec<Environment>,
    globals: HashMap<String, String>,
) {
    // The request being edited is compared through its tab, so the tab must be current.
    let draft = st.draft.peek().clone();
    if st.open_tabs.peek().iter().any(|t| t.id == draft.id && *t != draft) {
        st.open_tabs.with_mut(|tabs| {
            if let Some(tab) = tabs.iter_mut().find(|t| t.id == draft.id) {
                *tab = draft;
            }
        });
    }
    let keep = |id: Option<uuid::Uuid>| id.filter(|id| environments.iter().any(|e| e.id == *id));
    let active = keep(*st.active_env_id.peek());
    let editing = keep(*st.editing_env_id.peek());
    let epoch = *st.fold_epoch.peek();
    st.apply_synced_workspace(collections, environments.clone(), globals, None, "", "");
    st.active_env_id.set(active);
    st.editing_env_id.set(editing);
    let mut vars = st.vars.peek().clone();
    sync_env_vars(&environments, active, &mut vars);
    st.vars.set(vars);
    // Keep the sidebar's open folders and search text.
    st.fold_epoch.set(epoch);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_workspace_folder_may_sync() {
        assert!(is_workspace_folder("/data/putman/workspaces/abc", "abc"));
        assert!(!is_workspace_folder("/data/putman", "abc"));
        assert!(!is_workspace_folder("/data/putman/workspaces/other", "abc"));
        assert!(!is_workspace_folder("/data/abc", "abc"));
        assert!(!is_workspace_folder("/data/putman/workspaces", ""));
    }
}
