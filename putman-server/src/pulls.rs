//! Forks of a workspace, pull requests between them, and what waits for a person.

use axum::{
    extract::{Path, State},
    routing::{get, post, put},
    Json, Router,
};
use rusqlite::{params, OptionalExtension, Transaction};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    api::{clean, clean_text, load_workspace, require_role, Role},
    auth::User,
    db::{log_event, now},
    error::{ApiError, ApiResult},
    git_http::{copy_repo, git, head_of, record_push, repo_path, run},
    App,
};

/// Larger diffs are cut; the list of files is always complete.
const MAX_PATCH: usize = 1024 * 1024;

pub fn router() -> Router<App> {
    Router::new()
        .route("/workspaces/{id}/fork", post(fork))
        .route("/workspaces/{id}/compare", get(compare))
        .route("/workspaces/{id}/update", post(update_fork))
        .route("/workspaces/{id}/pulls", get(list).post(create))
        .route("/pulls/{id}", get(detail).patch(edit))
        .route("/pulls/{id}/reviewers", put(reviewers))
        .route("/pulls/{id}/notes", post(note))
        .route("/pulls/{id}/merge", post(merge_pull))
        .route("/notifications", get(notifications))
}

// ---- Git ----

async fn in_repo(app: &App, id: &str, args: &[&str]) -> ApiResult<String> {
    let mut cmd = git(app);
    cmd.arg("--git-dir").arg(repo_path(app, id)).args(args);
    run(cmd).await
}

/// Brings `main` of another workspace into this repository and returns its commit.
async fn bring(app: &App, into: &str, from: &str) -> ApiResult<String> {
    let source = repo_path(app, from).display().to_string();
    let name = format!("refs/putman/from-{from}");
    if head_of(app, from).await.is_empty() {
        return Err(ApiError::invalid("The other workspace is still empty."));
    }
    in_repo(app, into, &["fetch", "--quiet", &source, &format!("+refs/heads/main:{name}")]).await?;
    in_repo(app, into, &["rev-parse", &name]).await
}

async fn base_of(app: &App, id: &str, a: &str, b: &str) -> ApiResult<String> {
    in_repo(app, id, &["merge-base", a, b])
        .await
        .map_err(|_| ApiError::invalid("The two workspaces have no common history."))
}

/// Files and patch between two commits.
async fn changes(app: &App, id: &str, from: &str, to: &str) -> ApiResult<Value> {
    let names = in_repo(app, id, &["diff", "--name-status", "--no-renames", from, to]).await?;
    let files: Vec<Value> = names
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(status, path)| json!({ "status": status, "path": path }))
        .collect();
    let mut patch = in_repo(app, id, &["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--no-renames", from, to]).await?;
    let cut = patch.len() > MAX_PATCH;
    if cut {
        let end = (0..=MAX_PATCH).rev().find(|i| patch.is_char_boundary(*i)).unwrap_or(0);
        patch.truncate(end);
    }
    Ok(json!({ "files": files, "patch": patch, "cut": cut }))
}

/// Which side wins where both changed the same lines.
#[derive(Deserialize, Clone, Copy, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Prefer {
    #[default]
    Ask,
    Ours,
    Theirs,
}

/// Merges `theirs` into `main` of a workspace.
async fn merge(app: &App, id: &str, theirs: &str, prefer: Prefer, message: &str, user: &User) -> ApiResult<String> {
    let ours = head_of(app, id).await;
    if base_of(app, id, &ours, theirs).await? == theirs {
        return Ok(ours);
    }
    let dir = app.data_dir.join("merges").join(Uuid::new_v4().to_string());
    std::fs::create_dir_all(app.data_dir.join("merges"))?;
    let place = dir.display().to_string();
    in_repo(app, id, &["worktree", "add", "--quiet", "--detach", &place, &ours]).await?;
    let merged = merge_in(app, &dir, theirs, prefer, message, user).await;
    let _ = in_repo(app, id, &["worktree", "remove", "--force", &place]).await;
    let _ = std::fs::remove_dir_all(&dir);
    let commit = merged?;
    // Fails when someone synced meanwhile.
    in_repo(app, id, &["update-ref", "refs/heads/main", &commit, &ours])
        .await
        .map_err(|_| ApiError::conflict("The workspace changed meanwhile. Try again."))?;
    record_push(app, id, user).await?;
    Ok(commit)
}

async fn merge_in(app: &App, dir: &std::path::Path, theirs: &str, prefer: Prefer, message: &str, user: &User) -> ApiResult<String> {
    let mut cmd = git(app);
    cmd.current_dir(dir)
        .envs([("GIT_AUTHOR_NAME", &user.name), ("GIT_COMMITTER_NAME", &user.name)])
        .envs([("GIT_AUTHOR_EMAIL", &user.email), ("GIT_COMMITTER_EMAIL", &user.email)])
        .args(["-c", "core.symlinks=false", "-c", "core.hooksPath=/dev/null", "merge", "--quiet", "--no-ff", "-m", message]);
    match prefer {
        Prefer::Ask => {}
        Prefer::Ours => {
            cmd.args(["-X", "ours"]);
        }
        Prefer::Theirs => {
            cmd.args(["-X", "theirs"]);
        }
    }
    cmd.arg(theirs);
    if !cmd.output().await?.status.success() {
        let mut left = git(app);
        left.current_dir(dir).args(["diff", "--name-only", "--diff-filter=U"]);
        let files = run(left).await?;
        if files.is_empty() {
            return Err(ApiError::internal("git merge failed"));
        }
        let shown: Vec<&str> = files.lines().take(10).collect();
        return Err(ApiError::conflict(format!("Both sides changed: {}. Choose which version to keep.", shown.join(", "))));
    }
    let mut head = git(app);
    head.current_dir(dir).args(["rev-parse", "HEAD"]);
    run(head).await
}

// ---- Forks ----

#[derive(Deserialize)]
struct Fork {
    name: String,
}

async fn fork(State(app): State<App>, user: User, Path(id): Path<String>, Json(body): Json<Fork>) -> ApiResult<Json<Value>> {
    let name = clean(&body.name, "Workspace name", 100)?;
    let (ws, uid) = (id.clone(), user.id.clone());
    app.db.run(move |tx| require_role(tx, &ws, &uid, Role::Viewer)).await?;
    let new = Uuid::new_v4().to_string();
    copy_repo(&app, &id, &new).await?;
    let head = head_of(&app, &new).await;
    app.db
        .run(move |tx| {
            tx.execute(
                "INSERT INTO workspaces (id, name, description, head, created_at, updated_at, forked_from)
                 SELECT ?1, ?2, description, ?3, ?4, ?4, id FROM workspaces WHERE id = ?5",
                params![new, name, head, now(), id],
            )?;
            tx.execute(
                "INSERT INTO members (workspace_id, user_id, role, added_at) VALUES (?1, ?2, 'owner', ?3)",
                params![new, user.id, now()],
            )?;
            log_event(tx, &new, &user.name, "workspace.forked", &name)?;
            load_workspace(tx, &new, &user.id)
        })
        .await
}

/// Id and name of the workspace a fork came from, when the person may still read it.
async fn source_of(app: &App, fork: &str, user: &User, needed: Role) -> ApiResult<(String, String)> {
    let (fork, uid) = (fork.to_string(), user.id.clone());
    app.db
        .run(move |tx| {
            require_role(tx, &fork, &uid, needed)?;
            let source: String = tx.query_row("SELECT forked_from FROM workspaces WHERE id = ?1", [&fork], |r| r.get(0))?;
            if source.is_empty() {
                return Err(ApiError::invalid("This workspace is not a fork."));
            }
            require_role(tx, &source, &uid, Role::Viewer)?;
            let name = tx.query_row("SELECT name FROM workspaces WHERE id = ?1", [&source], |r| r.get(0))?;
            Ok((source, name))
        })
        .await
}

async fn compare(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let (source, name) = source_of(&app, &id, &user, Role::Viewer).await?;
    let theirs = bring(&app, &id, &source).await?;
    let ours = head_of(&app, &id).await;
    let base = base_of(&app, &id, &ours, &theirs).await?;
    let count = async |from: &str, to: &str| -> ApiResult<u64> {
        Ok(in_repo(&app, &id, &["rev-list", "--count", &format!("{from}..{to}")]).await?.parse().unwrap_or_default())
    };
    let mut out = changes(&app, &id, &base, &ours).await?;
    out["source"] = json!({ "id": source, "name": name });
    out["ahead"] = json!(count(&theirs, &ours).await?);
    out["behind"] = json!(count(&ours, &theirs).await?);
    Ok(Json(out))
}

#[derive(Deserialize)]
struct MergeBody {
    #[serde(default)]
    prefer: Prefer,
}

async fn update_fork(State(app): State<App>, user: User, Path(id): Path<String>, Json(body): Json<MergeBody>) -> ApiResult<Json<Value>> {
    let (source, name) = source_of(&app, &id, &user, Role::Editor).await?;
    let theirs = bring(&app, &id, &source).await?;
    merge(&app, &id, &theirs, body.prefer, &format!("Update from {name}"), &user).await?;
    Ok(Json(json!({})))
}

// ---- Pull requests ----

struct Pull {
    workspace: String,
    source: String,
    author: String,
    title: String,
    status: String,
    base: String,
    head: String,
}

fn find(tx: &Transaction, id: &str, user: &str, needed: Role) -> ApiResult<Pull> {
    let pull = tx
        .query_row(
            "SELECT workspace_id, source_id, user_id, title, status, base, head FROM pulls WHERE id = ?1",
            [id],
            |r| {
                Ok(Pull {
                    workspace: r.get(0)?,
                    source: r.get(1)?,
                    author: r.get(2)?,
                    title: r.get(3)?,
                    status: r.get(4)?,
                    base: r.get(5)?,
                    head: r.get(6)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| ApiError::not_found("Pull request not found."))?;
    require_role(tx, &pull.workspace, user, needed)?;
    Ok(pull)
}

const PULL_COLUMNS: &str = "p.id, p.title, p.description, p.status, p.created_at, p.updated_at, u.name, p.user_id, s.name, w.id, w.name,
    (SELECT COUNT(*) FROM pull_notes n WHERE n.pull_id = p.id),
    COALESCE((SELECT GROUP_CONCAT(x.user_id) FROM pull_reviewers x WHERE x.pull_id = p.id), '')
    FROM pulls p JOIN users u ON u.id = p.user_id JOIN workspaces s ON s.id = p.source_id JOIN workspaces w ON w.id = p.workspace_id";

fn pull_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let reviewers: String = r.get(12)?;
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "title": r.get::<_, String>(1)?,
        "description": r.get::<_, String>(2)?,
        "status": r.get::<_, String>(3)?,
        "created_at": r.get::<_, i64>(4)?,
        "updated_at": r.get::<_, i64>(5)?,
        "author": r.get::<_, String>(6)?,
        "author_id": r.get::<_, String>(7)?,
        "source": r.get::<_, String>(8)?,
        "workspace": { "id": r.get::<_, String>(9)?, "name": r.get::<_, String>(10)? },
        "notes_count": r.get::<_, i64>(11)?,
        "reviewers": reviewers.split(',').filter(|s| !s.is_empty()).collect::<Vec<_>>(),
    }))
}

async fn list(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Viewer)?;
            let mut q = tx.prepare(&format!("SELECT {PULL_COLUMNS} WHERE p.workspace_id = ?1 ORDER BY p.created_at DESC LIMIT 200"))?;
            let rows = q.query_map([&id], pull_json)?.collect::<Result<Vec<_>, _>>()?;
            Ok(Json(json!(rows)))
        })
        .await
}

#[derive(Deserialize)]
struct NewPull {
    /// Fork the changes come from.
    source: String,
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    reviewers: Vec<String>,
}

fn set_reviewers(tx: &Transaction, pull: &str, workspace: &str, people: &[String]) -> ApiResult<()> {
    tx.execute("DELETE FROM pull_reviewers WHERE pull_id = ?1", [pull])?;
    for person in people.iter().take(20) {
        require_role(tx, workspace, person, Role::Viewer).map_err(|_| ApiError::invalid("A reviewer is not in the workspace."))?;
        tx.execute("INSERT INTO pull_reviewers (pull_id, user_id) VALUES (?1, ?2) ON CONFLICT DO NOTHING", [pull, person])?;
    }
    Ok(())
}

async fn create(State(app): State<App>, user: User, Path(id): Path<String>, Json(body): Json<NewPull>) -> ApiResult<Json<Value>> {
    let (title, description) = (clean(&body.title, "Title", 200)?, clean_text(&body.description, "Description", 10_000)?);
    let (origin, _) = source_of(&app, &body.source, &user, Role::Editor).await?;
    if origin != id {
        return Err(ApiError::invalid("The changes come from a fork of another workspace."));
    }
    let head = bring(&app, &id, &body.source).await?;
    let main = head_of(&app, &id).await;
    let base = base_of(&app, &id, &main, &head).await?;
    if base == head {
        return Err(ApiError::invalid("The fork has no changes to send."));
    }
    app.db
        .run(move |tx| {
            let open: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pulls WHERE workspace_id = ?1 AND source_id = ?2 AND status = 'open')",
                [&id, &body.source],
                |r| r.get(0),
            )?;
            if open {
                return Err(ApiError::conflict("This fork already has an open pull request. New changes are added to it."));
            }
            let pull = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO pulls (id, workspace_id, source_id, user_id, title, description, base, head, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
                params![pull, id, body.source, user.id, title, description, base, head, now()],
            )?;
            set_reviewers(tx, &pull, &id, &body.reviewers)?;
            log_event(tx, &id, &user.name, "pull.opened", &title)?;
            Ok(Json(json!({ "id": pull })))
        })
        .await
}

async fn detail(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let (pid, uid) = (id.clone(), user.id.clone());
    let mut pull = app.db.run(move |tx| find(tx, &pid, &uid, Role::Viewer)).await?;
    if pull.status == "open" {
        // The fork may have moved on. When it is gone, the last known state stays.
        if let Ok(head) = bring(&app, &pull.workspace, &pull.source).await {
            let main = head_of(&app, &pull.workspace).await;
            let base = base_of(&app, &pull.workspace, &main, &head).await?;
            if (&base, &head) != (&pull.base, &pull.head) {
                let (pid, b, h) = (id.clone(), base.clone(), head.clone());
                app.db.run(move |tx| Ok(tx.execute("UPDATE pulls SET base = ?1, head = ?2 WHERE id = ?3", [&b, &h, &pid])?)).await?;
                (pull.base, pull.head) = (base, head);
            }
        }
    }
    let diff = changes(&app, &pull.workspace, &pull.base, &pull.head).await?;
    let mut out = app
        .db
        .run(move |tx| {
            let mut out = tx.query_row(&format!("SELECT {PULL_COLUMNS} WHERE p.id = ?1"), [&id], pull_json)?;
            let mut q = tx.prepare(
                "SELECT n.id, u.name, n.path, n.text, n.verdict, n.at, n.head = p.head FROM pull_notes n
                 JOIN users u ON u.id = n.user_id JOIN pulls p ON p.id = n.pull_id WHERE n.pull_id = ?1 ORDER BY n.id",
            )?;
            let notes = q
                .query_map([&id], |r| {
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?,
                        "user": r.get::<_, String>(1)?,
                        "path": r.get::<_, String>(2)?,
                        "text": r.get::<_, String>(3)?,
                        "verdict": r.get::<_, String>(4)?,
                        "at": r.get::<_, i64>(5)?,
                        // False when changes arrived after the review.
                        "current": r.get::<_, bool>(6)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            out["notes"] = json!(notes);
            Ok(out)
        })
        .await?;
    out["changes"] = diff;
    Ok(Json(out))
}

#[derive(Deserialize)]
struct EditPull {
    title: String,
    #[serde(default)]
    description: String,
    /// "open" or "closed".
    status: String,
}

fn require_author(pull: &Pull, tx: &Transaction, user: &str) -> ApiResult<()> {
    if pull.author == user {
        return Ok(());
    }
    require_role(tx, &pull.workspace, user, Role::Editor).map(|_| ())
}

async fn edit(State(app): State<App>, user: User, Path(id): Path<String>, Json(body): Json<EditPull>) -> ApiResult<Json<Value>> {
    let (title, description) = (clean(&body.title, "Title", 200)?, clean_text(&body.description, "Description", 10_000)?);
    if !["open", "closed"].contains(&body.status.as_str()) {
        return Err(ApiError::invalid("The status is not valid."));
    }
    app.db
        .run(move |tx| {
            let pull = find(tx, &id, &user.id, Role::Viewer)?;
            require_author(&pull, tx, &user.id)?;
            if pull.status == "merged" {
                return Err(ApiError::conflict("This pull request is already merged."));
            }
            tx.execute(
                "UPDATE pulls SET title = ?1, description = ?2, status = ?3, updated_at = ?4 WHERE id = ?5",
                params![title, description, body.status, now(), id],
            )?;
            if body.status != pull.status {
                let kind = if body.status == "open" { "pull.reopened" } else { "pull.closed" };
                log_event(tx, &pull.workspace, &user.name, kind, &title)?;
            }
            Ok(Json(json!({})))
        })
        .await
}

#[derive(Deserialize)]
struct Reviewers {
    reviewers: Vec<String>,
}

async fn reviewers(State(app): State<App>, user: User, Path(id): Path<String>, Json(body): Json<Reviewers>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            let pull = find(tx, &id, &user.id, Role::Viewer)?;
            require_author(&pull, tx, &user.id)?;
            set_reviewers(tx, &id, &pull.workspace, &body.reviewers)?;
            Ok(Json(json!({})))
        })
        .await
}

#[derive(Deserialize)]
struct NewNote {
    #[serde(default)]
    text: String,
    /// File the comment is about, or empty.
    #[serde(default)]
    path: String,
    /// "", "approved" or "changes".
    #[serde(default)]
    verdict: String,
}

async fn note(State(app): State<App>, user: User, Path(id): Path<String>, Json(body): Json<NewNote>) -> ApiResult<Json<Value>> {
    let (text, path) = (clean_text(&body.text, "The comment", 10_000)?, clean_text(&body.path, "The path", 1000)?);
    if !["", "approved", "changes"].contains(&body.verdict.as_str()) || (body.verdict.is_empty() && text.is_empty()) {
        return Err(ApiError::invalid("Write a comment first."));
    }
    app.db
        .run(move |tx| {
            let pull = find(tx, &id, &user.id, Role::Viewer)?;
            if !body.verdict.is_empty() && pull.author == user.id {
                return Err(ApiError::invalid("You cannot review your own pull request."));
            }
            tx.execute(
                "INSERT INTO pull_notes (pull_id, user_id, path, text, verdict, head, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, user.id, path, text, body.verdict, pull.head, now()],
            )?;
            tx.execute("UPDATE pulls SET updated_at = ?1 WHERE id = ?2", params![now(), id])?;
            let kind = match body.verdict.as_str() {
                "approved" => "pull.approved",
                "changes" => "pull.changes",
                _ => "pull.commented",
            };
            log_event(tx, &pull.workspace, &user.name, kind, &pull.title)?;
            Ok(Json(json!({})))
        })
        .await
}

async fn merge_pull(State(app): State<App>, user: User, Path(id): Path<String>, Json(body): Json<MergeBody>) -> ApiResult<Json<Value>> {
    let (pid, uid) = (id.clone(), user.id.clone());
    let pull = app.db.run(move |tx| find(tx, &pid, &uid, Role::Editor)).await?;
    if pull.status != "open" {
        return Err(ApiError::conflict("This pull request is not open."));
    }
    // Exactly what was shown is merged, not what arrived in the fork since.
    let message = format!("Merge pull request: {}", pull.title);
    merge(&app, &pull.workspace, &pull.head, body.prefer, &message, &user).await?;
    app.db
        .run(move |tx| {
            tx.execute("UPDATE pulls SET status = 'merged', updated_at = ?1 WHERE id = ?2", params![now(), id])?;
            log_event(tx, &pull.workspace, &user.name, "pull.merged", &pull.title)?;
            Ok(Json(json!({})))
        })
        .await
}

// ---- What waits for the person ----

/// Open reviews, answers to own pull requests, and requests the person may decide.
async fn notifications(State(app): State<App>, user: User) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            let mut out: Vec<Value> = Vec::new();
            for (kind, sql) in [
                (
                    "review",
                    "SELECT p.id, p.title, u.name, p.workspace_id, p.created_at FROM pulls p JOIN pull_reviewers r ON r.pull_id = p.id
                     JOIN users u ON u.id = p.user_id JOIN roles x ON x.workspace_id = p.workspace_id AND x.user_id = r.user_id
                     WHERE r.user_id = ?1 AND p.status = 'open'
                     AND NOT EXISTS (SELECT 1 FROM pull_notes n WHERE n.pull_id = p.id AND n.user_id = ?1 AND n.verdict <> '' AND n.head = p.head)",
                ),
                (
                    "pull_note",
                    "SELECT p.id, p.title, u.name, p.workspace_id, n.at FROM pull_notes n JOIN pulls p ON p.id = n.pull_id
                     JOIN users u ON u.id = n.user_id WHERE p.user_id = ?1 AND n.user_id <> ?1",
                ),
                (
                    "access",
                    "SELECT w.id, w.name, u.name, w.id, a.at FROM access_requests a JOIN workspaces w ON w.id = a.workspace_id
                     JOIN users u ON u.id = a.user_id JOIN roles r ON r.workspace_id = w.id AND r.user_id = ?1
                     WHERE r.level = 3 AND w.deleted_at IS NULL",
                ),
                (
                    "secret",
                    "SELECT s.id, s.name, u.name, s.workspace_id, a.at FROM secret_access a JOIN secrets s ON s.id = a.secret_id
                     JOIN users u ON u.id = a.user_id JOIN roles r ON r.workspace_id = s.workspace_id AND r.user_id = ?1
                     WHERE a.status = 'pending' AND (r.level = 3 OR s.user_id = ?1)",
                ),
            ] {
                let mut q = tx.prepare(&format!("{sql} ORDER BY 5 DESC LIMIT 100"))?;
                let rows = q.query_map([&user.id], |r| {
                    Ok(json!({
                        "kind": kind,
                        "id": r.get::<_, String>(0)?,
                        "title": r.get::<_, String>(1)?,
                        "user": r.get::<_, String>(2)?,
                        "workspace": r.get::<_, String>(3)?,
                        "at": r.get::<_, i64>(4)?,
                    }))
                })?;
                for row in rows {
                    out.push(row?);
                }
            }
            out.sort_by_key(|n| -n["at"].as_i64().unwrap_or_default());
            Ok(Json(json!(out)))
        })
        .await
}
