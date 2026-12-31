//! Sync with a workspace on a `putman-server`.
//!
//! `refs/putman/applied` marks the commit whose files equal what the app shows. Local edits are
//! always committed on top of it and then rebased, so a stale screen can never undo work that
//! was pulled but not shown yet.

use std::path::{Path, PathBuf};

use super::git::{ensure_clone, is_merge_in_progress, is_rebase_in_progress, run_git, with_repo_lock};
use super::{export_to_clone, load_synced_tree_with_secrets, CloudGitError, LoadedWorkspaceTree, REMOTE_NAME};
use crate::core::{Collection, Environment, VariableContext};

const APPLIED: &str = "refs/putman/applied";
const REMOTE_MAIN: &str = "refs/remotes/origin/main";
/// Someone else may push between our fetch and our push.
const PUSH_ATTEMPTS: usize = 4;

pub struct ServerSyncInput {
    pub data_root: PathBuf,
    pub clone: PathBuf,
    pub remote: String,
    pub author_name: String,
    pub author_email: String,
    pub can_edit: bool,
    pub collections: Vec<Collection>,
    pub environments: Vec<Environment>,
    pub variables: VariableContext,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ServerSyncOutput {
    /// New content to show. The caller shows it, then calls [`mark_applied`] with `head`.
    pub loaded: Option<LoadedWorkspaceTree>,
    /// Commit that is now both here and on the server. Empty for an empty workspace.
    pub head: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ServerSyncError {
    /// Both sides changed the same place. The user must choose.
    Conflict,
    Failed(String),
}

impl From<CloudGitError> for ServerSyncError {
    fn from(e: CloudGitError) -> Self {
        Self::Failed(e.to_string())
    }
}

impl From<String> for ServerSyncError {
    fn from(e: String) -> Self {
        Self::Failed(e)
    }
}

fn commit_of(clone: &Path, name: &str) -> Option<String> {
    run_git(clone, &["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")])
        .ok()
        .filter(|s| !s.is_empty())
}

/// Records that the app now shows the content of `commit`.
pub fn mark_applied(clone: &Path, commit: &str) -> Result<(), CloudGitError> {
    run_git(clone, &["update-ref", APPLIED, commit]).map(|_| ())
}

/// Call once every conflict is resolved. Adds edits made while the conflict was open, which may
/// conflict in turn. Nothing is sent; the next sync does that.
pub fn finish_server_conflict(input: &ServerSyncInput) -> Result<ServerSyncOutput, ServerSyncError> {
    let clone = input.clone.as_path();
    if is_rebase_in_progress(clone) || is_merge_in_progress(clone) {
        return Err(ServerSyncError::Conflict);
    }
    with_repo_lock(clone, || Ok(finish_locked(input))).map_err(ServerSyncError::from)?
}

fn finish_locked(input: &ServerSyncInput) -> Result<ServerSyncOutput, ServerSyncError> {
    let clone = input.clone.as_path();
    let missing = || ServerSyncError::Failed("The synced copy is incomplete.".into());
    let resolved = commit_of(clone, "HEAD").ok_or_else(missing)?;
    let shown = commit_of(clone, APPLIED).ok_or_else(missing)?;
    run_git(clone, &["checkout", "--quiet", "--force", "-B", "main", &shown])?;
    export(input)?;
    commit(clone)?;
    mark_applied(clone, "HEAD")?;
    if let Err(e) = run_git(clone, &["rebase", "--quiet", "--onto", &resolved, &shown]) {
        return Err(if is_rebase_in_progress(clone) { ServerSyncError::Conflict } else { e.into() });
    }
    let head = commit_of(clone, "HEAD").ok_or_else(missing)?;
    Ok(ServerSyncOutput { loaded: Some(load(input)?), head })
}

pub fn sync_server_workspace(input: &ServerSyncInput) -> Result<ServerSyncOutput, ServerSyncError> {
    let clone = input.clone.as_path();
    ensure_clone(&input.remote, clone)?;
    if is_rebase_in_progress(clone) || is_merge_in_progress(clone) {
        return Err(ServerSyncError::Conflict);
    }
    with_repo_lock(clone, || Ok(sync_locked(input))).map_err(ServerSyncError::from)?
}

fn sync_locked(input: &ServerSyncInput) -> Result<ServerSyncOutput, ServerSyncError> {
    let clone = input.clone.as_path();
    // Local to this clone, so the user's own git settings cannot get in the way.
    for (key, value) in [
        ("user.name", input.author_name.as_str()),
        ("user.email", input.author_email.as_str()),
        ("commit.gpgSign", "false"),
        ("core.autocrlf", "false"),
        ("core.hooksPath", "/dev/null"),
    ] {
        run_git(clone, &["config", key, value])?;
    }
    fetch(clone)?;
    let applied = commit_of(clone, APPLIED);
    let remote = commit_of(clone, REMOTE_MAIN);
    let start = match (applied, remote) {
        (Some(applied), _) => applied,
        (None, Some(remote)) => return first_load(input, &remote),
        (None, None) if !input.can_edit => return Ok(ServerSyncOutput { loaded: None, head: String::new() }),
        (None, None) => {
            // First upload to an empty workspace.
            run_git(clone, &["symbolic-ref", "HEAD", "refs/heads/main"])?;
            export(input)?;
            commit(clone)?;
            mark_applied(clone, "HEAD")?;
            commit_of(clone, "HEAD").unwrap_or_default()
        }
    };
    run_git(clone, &["checkout", "--quiet", "--force", "-B", "main", &start])?;
    if input.can_edit {
        export(input)?;
        commit(clone)?;
        mark_applied(clone, "HEAD")?;
    }

    for attempt in 1.. {
        if let Some(remote) = commit_of(clone, REMOTE_MAIN) {
            if !input.can_edit {
                run_git(clone, &["reset", "--quiet", "--hard", &remote])?;
            } else if let Err(e) = run_git(clone, &["rebase", "--quiet", &remote]) {
                if is_rebase_in_progress(clone) {
                    return Err(ServerSyncError::Conflict);
                }
                return Err(e.into());
            }
        }
        if !input.can_edit || commit_of(clone, "HEAD") == commit_of(clone, REMOTE_MAIN) {
            break;
        }
        match run_git(clone, &["push", "--quiet", "origin", "HEAD:refs/heads/main"]) {
            Ok(_) => break,
            Err(e) if attempt >= PUSH_ATTEMPTS => return Err(e.into()),
            Err(e) => {
                let before = commit_of(clone, REMOTE_MAIN);
                fetch(clone)?;
                // Nothing new arrived, so the push failed for another reason.
                if commit_of(clone, REMOTE_MAIN) == before {
                    return Err(e.into());
                }
            }
        }
    }

    let head = commit_of(clone, "HEAD").unwrap_or_default();
    let shown = commit_of(clone, APPLIED).unwrap_or_default();
    let loaded = if head == shown { None } else { Some(load(input)?) };
    Ok(ServerSyncOutput { loaded, head })
}

fn fetch(clone: &Path) -> Result<(), CloudGitError> {
    run_git(clone, &["fetch", "--quiet", "origin"]).map(|_| ())
}

fn export(input: &ServerSyncInput) -> Result<(), String> {
    export_to_clone(
        &input.data_root,
        &input.clone,
        REMOTE_NAME,
        "",
        &input.collections,
        &input.environments,
        &input.variables,
    )
}

fn commit(clone: &Path) -> Result<(), CloudGitError> {
    let done = super::git::commit_local_changes_inner(clone, None)?;
    if done.ok {
        Ok(())
    } else {
        Err(CloudGitError::Cmd(done.message))
    }
}

fn load(input: &ServerSyncInput) -> Result<LoadedWorkspaceTree, String> {
    load_synced_tree_with_secrets(
        &input.data_root,
        &input.clone,
        &input.collections,
        &input.environments,
        &input.variables.global,
    )
}

/// This computer never showed the workspace. The server's content wins, and anything that only
/// exists here is added to it. Nothing is uploaded until the user sees the combined result.
fn first_load(input: &ServerSyncInput, remote: &str) -> Result<ServerSyncOutput, ServerSyncError> {
    run_git(&input.clone, &["checkout", "--quiet", "--force", "-B", "main", remote])?;
    let (mut collections, mut environments, mut globals) = load(input)?;
    for c in &input.collections {
        if !collections.iter().any(|x| x.id == c.id) {
            collections.push(c.clone());
        }
    }
    for e in &input.environments {
        if !environments.iter().any(|x| x.id == e.id) {
            environments.push(e.clone());
        }
    }
    for (k, v) in &input.variables.global {
        globals.entry(k.clone()).or_insert_with(|| v.clone());
    }
    Ok(ServerSyncOutput {
        loaded: Some((collections, environments, globals)),
        head: remote.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{BodyMode, CollectionItem, EnvVar, Folder, KeyValue, RequestDraft, ResponseView, SavedExample};
    use std::collections::HashMap;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn setup() -> Dir {
        let dir = std::env::temp_dir().join(format!("putman-server-sync-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        run_git(&dir, &["init", "--quiet", "--bare", "--initial-branch=main", "remote.git"]).unwrap();
        Dir(dir)
    }

    /// One computer: what its screen shows, plus its clone.
    struct Client(ServerSyncInput);

    impl Client {
        fn new(dir: &Dir, name: &str) -> Self {
            Self(ServerSyncInput {
                data_root: dir.0.join(name),
                clone: dir.0.join(name).join("cloud"),
                remote: dir.0.join("remote.git").display().to_string(),
                author_name: name.into(),
                author_email: format!("{name}@example.com"),
                can_edit: true,
                collections: Vec::new(),
                environments: Vec::new(),
                variables: VariableContext::default(),
            })
        }
        fn run(&self) -> ServerSyncOutput {
            sync_server_workspace(&self.0).unwrap()
        }
        fn show(&mut self, out: ServerSyncOutput) {
            if let Some((c, e, g)) = out.loaded {
                (self.0.collections, self.0.environments, self.0.variables.global) = (c, e, g);
                mark_applied(&self.0.clone, &out.head).unwrap();
            }
        }
        fn sync(&mut self) {
            let out = self.run();
            self.show(out);
        }
        fn names(&self) -> Vec<&str> {
            self.0.collections.iter().map(|c| c.name.as_str()).collect()
        }
        fn url(&mut self, col: usize) -> &mut String {
            match &mut self.0.collections[col].items[0] {
                CollectionItem::Request(r) => &mut r.url,
                CollectionItem::Folder(_) => panic!("expected a request"),
            }
        }
    }

    fn request(name: &str) -> RequestDraft {
        RequestDraft { name: name.into(), url: format!("https://api.example.com/{name}"), ..Default::default() }
    }

    fn collection(name: &str) -> Collection {
        let mut c = Collection::new(name.to_string());
        c.items = vec![CollectionItem::Request(request("list")), CollectionItem::Request(request("get"))];
        c
    }

    #[test]
    fn edits_travel_both_ways_and_keep_each_order() {
        let dir = setup();
        let (mut a, mut b) = (Client::new(&dir, "a"), Client::new(&dir, "b"));
        a.0.collections = vec![collection("Zeta"), collection("Alpha")];
        a.sync();
        b.sync();
        assert_eq!(b.names(), ["Alpha", "Zeta"]);
        *b.url(1) = "https://changed.example.com".into();
        b.sync();
        a.sync();
        assert_eq!(a.names(), ["Zeta", "Alpha"]);
        assert_eq!(a.url(0), "https://changed.example.com");
        // Nothing changed since: no reload and no new commit.
        let (x, y) = (a.run(), b.run());
        assert_eq!((x.loaded, y.loaded), (None, None));
        assert_eq!(x.head, y.head);
    }

    #[test]
    fn opening_a_shared_workspace_from_an_empty_app_deletes_nothing() {
        let dir = setup();
        let (mut a, mut b) = (Client::new(&dir, "a"), Client::new(&dir, "b"));
        a.0.collections = vec![collection("Team")];
        a.sync();
        // B's app closes before it shows what it downloaded, twice.
        b.run();
        b.run();
        a.sync();
        assert_eq!(a.names(), ["Team"]);
        // B already has a collection of its own: both are kept.
        b.0.collections = vec![collection("Mine")];
        b.sync();
        assert_eq!(b.names(), ["Team", "Mine"]);
        b.sync();
        a.sync();
        assert_eq!(a.names(), ["Team", "Mine"]);
    }

    #[test]
    fn a_stale_screen_does_not_undo_pulled_changes() {
        let dir = setup();
        let (mut a, mut b) = (Client::new(&dir, "a"), Client::new(&dir, "b"));
        a.0.collections = vec![collection("One"), collection("Two")];
        a.sync();
        b.sync();
        *a.url(0) = "https://from-a.example.com".into();
        a.sync();
        // B pulls A's change, but the user edits meanwhile, so it is never shown.
        assert!(b.run().loaded.is_some());
        *b.url(1) = "https://from-b.example.com".into();
        b.sync();
        a.sync();
        for c in [&mut a, &mut b] {
            assert_eq!(c.url(0), "https://from-a.example.com");
            assert_eq!(c.url(1), "https://from-b.example.com");
        }
    }

    #[test]
    fn the_same_edit_on_both_sides_is_a_conflict_the_user_can_settle() {
        let dir = setup();
        let (mut a, mut b) = (Client::new(&dir, "a"), Client::new(&dir, "b"));
        a.0.collections = vec![collection("One")];
        a.sync();
        b.sync();
        *a.url(0) = "https://from-a.example.com".into();
        a.sync();
        *b.url(0) = "https://from-b.example.com".into();
        assert_eq!(sync_server_workspace(&b.0), Err(ServerSyncError::Conflict));
        assert_eq!(sync_server_workspace(&b.0), Err(ServerSyncError::Conflict));
        let files = super::super::detect_git_conflicts(&b.0.clone).unwrap();
        assert_eq!(super::super::resolve_git_conflicts(&b.0.clone, &files, true).unwrap(), Vec::<String>::new());
        // Edits made while the conflict was open must survive.
        b.0.collections.push(collection("Added meanwhile"));
        let out = finish_server_conflict(&b.0).unwrap();
        b.show(out);
        assert_eq!(b.url(0), "https://from-b.example.com");
        assert_eq!(b.names(), ["One", "Added meanwhile"]);
        b.sync();
        a.sync();
        assert_eq!(a.url(0), "https://from-b.example.com");
        assert_eq!(a.names(), ["One", "Added meanwhile"]);
    }

    #[test]
    fn a_second_conflict_while_finishing_the_first_keeps_both_versions() {
        let dir = setup();
        let (mut a, mut b) = (Client::new(&dir, "a"), Client::new(&dir, "b"));
        a.0.collections = vec![collection("One")];
        a.sync();
        b.sync();
        *a.url(0) = "https://from-a.example.com".into();
        a.sync();
        *b.url(0) = "https://from-b.example.com".into();
        assert_eq!(sync_server_workspace(&b.0), Err(ServerSyncError::Conflict));
        let resolve = |b: &Client, mine: bool| {
            let files = super::super::detect_git_conflicts(&b.0.clone).unwrap();
            super::super::resolve_git_conflicts(&b.0.clone, &files, mine).unwrap();
        };
        resolve(&b, false);
        // Changed again before the choice was applied, so there is something new to choose.
        *b.url(0) = "https://from-b-again.example.com".into();
        assert_eq!(finish_server_conflict(&b.0), Err(ServerSyncError::Conflict));
        resolve(&b, true);
        let out = finish_server_conflict(&b.0).unwrap();
        b.show(out);
        b.sync();
        a.sync();
        assert_eq!(a.url(0), "https://from-b-again.example.com");
    }

    #[test]
    fn viewers_receive_but_never_send() {
        let dir = setup();
        let (mut a, mut v) = (Client::new(&dir, "a"), Client::new(&dir, "v"));
        v.0.can_edit = false;
        assert_eq!(v.run(), ServerSyncOutput { loaded: None, head: String::new() });
        a.0.collections = vec![collection("One")];
        a.sync();
        v.sync();
        *v.url(0) = "https://viewer.example.com".into();
        v.sync();
        a.sync();
        assert_eq!(a.url(0), "https://api.example.com/list");
        *a.url(0) = "https://from-a.example.com".into();
        a.sync();
        v.sync();
        assert_eq!(v.url(0), "https://from-a.example.com");
    }

    #[test]
    fn a_round_trip_keeps_every_field_and_hides_secrets() {
        let dir = setup();
        let (mut a, mut b) = (Client::new(&dir, "a"), Client::new(&dir, "b"));
        let mut r = request("rich");
        r.description = "What it does".into();
        r.params = vec![KeyValue { key: "limit".into(), value: "20".into(), enabled: false, description: "Page size".into() }, KeyValue::new("", "")];
        r.headers = vec![KeyValue { key: "X-Trace".into(), value: "1".into(), enabled: true, description: "Trace".into() }, KeyValue::new("", "")];
        r.body_mode = BodyMode::Raw;
        r.body = "{\n  \"ä\": 1\r\n}".into();
        r.pre_request_script = "pm.environment.set('a', 1);".into();
        r.test_script = "pm.test('ok', () => {});".into();
        let view = ResponseView { status: 200, status_text: "OK".into(), headers: vec![("Content-Type".into(), "application/json".into())], body: "{\"id\":1}".into(), ..ResponseView::error("", vec![]) };
        r.examples = vec![SavedExample::from_response("Found", &view).with_request(&r), SavedExample::from_response("Old", &view)];
        let mut folder = Folder::new("Nested / folder".to_string());
        folder.items = vec![CollectionItem::Request(r)];
        let mut col = collection("Rich");
        col.description = "About".into();
        col.status = "in-review".into();
        col.tags = vec!["billing".into(), "v2".into()];
        col.items.push(CollectionItem::Folder(folder));
        let mut env = Environment::new("Production".to_string());
        env.values.push(EnvVar::new("base_url", "https://example.com"));
        env.values.push(EnvVar::new("api_token", "s3cret-value"));
        a.0.collections = vec![col.clone()];
        a.0.environments = vec![env.clone()];
        a.0.variables.global = HashMap::from([("region".into(), "eu".into()), ("db_password".into(), "hunter2".into())]);
        a.sync();
        // The person who made it loses nothing, not even the secrets that stay local.
        let mut again = Client::new(&dir, "again");
        again.0.collections = a.0.collections.clone();
        again.0.environments = a.0.environments.clone();
        again.0.variables = a.0.variables.clone();
        again.sync();
        assert_eq!(again.0.collections, vec![col.clone()]);
        assert_eq!(again.0.environments, vec![env]);
        assert_eq!(again.0.variables.global, a.0.variables.global);
        b.sync();
        assert_eq!(b.0.collections, vec![col]);
        let sent = run_git(&b.0.clone, &["grep", "-n", "-e", "s3cret-value", "-e", "hunter2", "HEAD"]);
        assert!(sent.is_err(), "a secret was uploaded: {sent:?}");
        // Exporting what B loaded gives the same files, so B uploads nothing.
        assert_eq!(b.run().head, a.run().head);
    }
}
