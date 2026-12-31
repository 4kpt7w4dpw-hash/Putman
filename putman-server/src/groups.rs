//! Groups of people that get a role in a workspace together, the list of workspaces everyone may
//! find, requests for access and usage figures.

use axum::{
    extract::{Path, State},
    routing::{get, put},
    Json, Router,
};
use rusqlite::{params, OptionalExtension, Transaction};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    api::{clean, clean_text, require_role, Role},
    auth::User,
    db::{log_event, now},
    error::{ApiError, ApiResult},
    git_http::{git, repo_path, run},
    App,
};

pub fn router() -> Router<App> {
    Router::new()
        .route("/groups", get(groups).post(create))
        .route("/groups/{id}", get(people).patch(rename).delete(remove))
        .route("/groups/{id}/members", axum::routing::post(add_person))
        .route("/groups/{id}/members/{user}", put(set_lead).delete(remove_person))
        .route("/workspaces/{id}/groups", get(workspace_groups))
        .route("/workspaces/{id}/groups/{group}", put(give_role).delete(take_role))
        .route("/network", get(network))
        .route("/workspaces/{id}/access", get(requests).post(ask))
        .route("/workspaces/{id}/access/{user}", put(answer))
        .route("/usage", get(usage))
}

/// Outsiders get "not found". Changes need a lead.
fn require_member(tx: &Transaction, group: &str, user: &str, lead: bool) -> ApiResult<()> {
    let is_lead: bool = tx
        .query_row("SELECT lead FROM group_members WHERE group_id = ?1 AND user_id = ?2", [group, user], |r| r.get(0))
        .optional()?
        .ok_or_else(|| ApiError::not_found("Group not found."))?;
    if lead && !is_lead {
        return Err(ApiError::forbidden("Only a lead of the group can do this."));
    }
    Ok(())
}

async fn groups(State(app): State<App>, user: User) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            let mut q = tx.prepare(
                "SELECT g.id, g.name, m.lead, (SELECT COUNT(*) FROM group_members x WHERE x.group_id = g.id)
                 FROM groups g JOIN group_members m ON m.group_id = g.id WHERE m.user_id = ?1 ORDER BY g.name",
            )?;
            let rows = q
                .query_map([&user.id], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "lead": r.get::<_, bool>(2)?,
                        "members": r.get::<_, i64>(3)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(json!(rows)))
        })
        .await
}

#[derive(Deserialize)]
struct Name {
    name: String,
}

async fn create(State(app): State<App>, user: User, Json(body): Json<Name>) -> ApiResult<Json<Value>> {
    let name = clean(&body.name, "Group name", 80)?;
    app.db
        .run(move |tx| {
            let id = Uuid::new_v4().to_string();
            tx.execute("INSERT INTO groups (id, name, created_at) VALUES (?1, ?2, ?3)", params![id, name, now()])?;
            tx.execute("INSERT INTO group_members (group_id, user_id, lead) VALUES (?1, ?2, 1)", [&id, &user.id])?;
            Ok(Json(json!({ "id": id })))
        })
        .await
}

async fn rename(State(app): State<App>, user: User, Path(id): Path<String>, Json(body): Json<Name>) -> ApiResult<Json<Value>> {
    let name = clean(&body.name, "Group name", 80)?;
    app.db
        .run(move |tx| {
            require_member(tx, &id, &user.id, true)?;
            tx.execute("UPDATE groups SET name = ?1 WHERE id = ?2", [&name, &id])?;
            Ok(Json(json!({})))
        })
        .await
}

async fn remove(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_member(tx, &id, &user.id, true)?;
            tx.execute("DELETE FROM groups WHERE id = ?1", [&id])?;
            Ok(Json(json!({})))
        })
        .await
}

async fn people(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_member(tx, &id, &user.id, false)?;
            let mut q = tx.prepare(
                "SELECT u.id, u.name, u.email, m.lead FROM group_members m JOIN users u ON u.id = m.user_id
                 WHERE m.group_id = ?1 ORDER BY m.lead DESC, u.name",
            )?;
            let rows = q
                .query_map([&id], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "email": r.get::<_, String>(2)?,
                        "lead": r.get::<_, bool>(3)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(json!(rows)))
        })
        .await
}

#[derive(Deserialize)]
struct Person {
    email: String,
}

async fn add_person(
    State(app): State<App>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<Person>,
) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_member(tx, &id, &user.id, true)?;
            let added: String = tx
                .query_row("SELECT id FROM users WHERE email = ?1", [body.email.trim().to_lowercase()], |r| r.get(0))
                .optional()?
                .ok_or_else(|| ApiError::not_found("No account uses this email. Invite the person to a workspace first."))?;
            tx.execute(
                "INSERT INTO group_members (group_id, user_id) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
                [&id, &added],
            )?;
            Ok(Json(json!({})))
        })
        .await
}

fn keep_a_lead(tx: &Transaction, group: &str, leaving: &str) -> ApiResult<()> {
    let others: i64 = tx.query_row(
        "SELECT COUNT(*) FROM group_members WHERE group_id = ?1 AND lead = 1 AND user_id <> ?2",
        [group, leaving],
        |r| r.get(0),
    )?;
    if others == 0 {
        return Err(ApiError::conflict("Make someone else a lead first, or delete the group."));
    }
    Ok(())
}

#[derive(Deserialize)]
struct Lead {
    lead: bool,
}

async fn set_lead(
    State(app): State<App>,
    user: User,
    Path((id, target)): Path<(String, String)>,
    Json(body): Json<Lead>,
) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_member(tx, &id, &user.id, true)?;
            if !body.lead {
                keep_a_lead(tx, &id, &target)?;
            }
            tx.execute(
                "UPDATE group_members SET lead = ?1 WHERE group_id = ?2 AND user_id = ?3",
                params![body.lead, id, target],
            )?;
            Ok(Json(json!({})))
        })
        .await
}

/// Leads remove anyone. Everyone can leave.
async fn remove_person(
    State(app): State<App>,
    user: User,
    Path((id, target)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_member(tx, &id, &user.id, target != user.id)?;
            keep_a_lead(tx, &id, &target)?;
            tx.execute("DELETE FROM group_members WHERE group_id = ?1 AND user_id = ?2", [&id, &target])?;
            Ok(Json(json!({})))
        })
        .await
}

// ---- Groups of a workspace ----

async fn workspace_groups(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Viewer)?;
            let mut q = tx.prepare(
                "SELECT g.id, g.name, w.role, (SELECT COUNT(*) FROM group_members x WHERE x.group_id = g.id)
                 FROM workspace_groups w JOIN groups g ON g.id = w.group_id WHERE w.workspace_id = ?1 ORDER BY g.name",
            )?;
            let rows = q
                .query_map([&id], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "role": r.get::<_, String>(2)?,
                        "members": r.get::<_, i64>(3)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(json!(rows)))
        })
        .await
}

fn group_name(tx: &Transaction, id: &str) -> ApiResult<String> {
    tx.query_row("SELECT name FROM groups WHERE id = ?1", [id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| ApiError::not_found("Group not found."))
}

#[derive(Deserialize)]
struct RoleBody {
    role: Role,
}

async fn give_role(
    State(app): State<App>,
    user: User,
    Path((id, group)): Path<(String, String)>,
    Json(body): Json<RoleBody>,
) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Owner)?;
            let known: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM workspace_groups WHERE workspace_id = ?1 AND group_id = ?2)",
                [&id, &group],
                |r| r.get(0),
            )?;
            if !known {
                require_member(tx, &group, &user.id, false)?;
            }
            tx.execute(
                "INSERT INTO workspace_groups (workspace_id, group_id, role) VALUES (?1, ?2, ?3)
                 ON CONFLICT DO UPDATE SET role = excluded.role",
                [&id, &group, body.role.as_str()],
            )?;
            log_event(tx, &id, &user.name, "group.role", &format!("{}: {}", group_name(tx, &group)?, body.role.as_str()))?;
            Ok(Json(json!({})))
        })
        .await
}

async fn take_role(
    State(app): State<App>,
    user: User,
    Path((id, group)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Owner)?;
            tx.execute("DELETE FROM workspace_groups WHERE workspace_id = ?1 AND group_id = ?2", [&id, &group])?;
            log_event(tx, &id, &user.name, "group.removed", &group_name(tx, &group)?)?;
            Ok(Json(json!({})))
        })
        .await
}

// ---- Private network ----

/// Workspaces the person may open, plus those whose owners made them visible.
async fn network(State(app): State<App>, user: User) -> ApiResult<Json<Value>> {
    let rows = app
        .db
        .run(move |tx| {
            let mut q = tx.prepare(
                "SELECT w.id, w.name, w.description, w.updated_at, COALESCE(m.level, 0),
                    EXISTS(SELECT 1 FROM access_requests a WHERE a.workspace_id = w.id AND a.user_id = ?1),
                    COALESCE((SELECT GROUP_CONCAT(u.name, ', ') FROM members o JOIN users u ON u.id = o.user_id
                              WHERE o.workspace_id = w.id AND o.role = 'owner'), ''),
                    COALESCE((SELECT GROUP_CONCAT(g.name, char(10)) FROM workspace_groups x JOIN groups g ON g.id = x.group_id
                              WHERE x.workspace_id = w.id), '')
                 FROM workspaces w LEFT JOIN roles m ON m.workspace_id = w.id AND m.user_id = ?1
                 WHERE w.deleted_at IS NULL AND (w.listed = 1 OR m.level IS NOT NULL) ORDER BY w.name LIMIT 500",
            )?;
            let rows = q
                .query_map([&user.id], |r| {
                    let level: i64 = r.get(4)?;
                    let groups: String = r.get(7)?;
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "description": r.get::<_, String>(2)?,
                        "updated_at": r.get::<_, i64>(3)?,
                        "role": (level > 0).then(|| Role::from_level(level)),
                        "asked": r.get::<_, bool>(5)?,
                        "owners": r.get::<_, String>(6)?,
                        // Group names say who works on what, so only insiders see them.
                        "groups": if level > 0 { groups.lines().map(str::to_string).collect::<Vec<_>>() } else { Vec::new() },
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(json!(rows)))
}

#[derive(Deserialize)]
struct Note {
    #[serde(default)]
    note: String,
}

async fn ask(State(app): State<App>, user: User, Path(id): Path<String>, Json(body): Json<Note>) -> ApiResult<Json<Value>> {
    let note = clean_text(&body.note, "The message", 500)?;
    app.db
        .run(move |tx| {
            let listed: bool = tx
                .query_row("SELECT listed FROM workspaces WHERE id = ?1 AND deleted_at IS NULL", [&id], |r| r.get(0))
                .optional()?
                .unwrap_or(false);
            if !listed {
                return Err(ApiError::not_found("Workspace not found."));
            }
            tx.execute(
                "INSERT INTO access_requests (workspace_id, user_id, note, at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT DO UPDATE SET note = excluded.note, at = excluded.at",
                params![id, user.id, note, now()],
            )?;
            Ok(Json(json!({})))
        })
        .await
}

async fn requests(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Owner)?;
            let mut q = tx.prepare(
                "SELECT u.id, u.name, u.email, a.note, a.at FROM access_requests a JOIN users u ON u.id = a.user_id
                 WHERE a.workspace_id = ?1 ORDER BY a.at",
            )?;
            let rows = q
                .query_map([&id], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "email": r.get::<_, String>(2)?,
                        "note": r.get::<_, String>(3)?,
                        "at": r.get::<_, i64>(4)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(json!(rows)))
        })
        .await
}

#[derive(Deserialize)]
struct Answer {
    /// Missing declines the request.
    #[serde(default)]
    role: Option<Role>,
}

async fn answer(
    State(app): State<App>,
    user: User,
    Path((id, target)): Path<(String, String)>,
    Json(body): Json<Answer>,
) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Owner)?;
            let asked = tx.execute("DELETE FROM access_requests WHERE workspace_id = ?1 AND user_id = ?2", [&id, &target])?;
            if asked == 0 {
                return Err(ApiError::not_found("This request was already answered."));
            }
            if let Some(role) = body.role {
                tx.execute(
                    "INSERT INTO members (workspace_id, user_id, role, added_at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
                    params![id, target, role.as_str(), now()],
                )?;
                let name: String = tx.query_row("SELECT name FROM users WHERE id = ?1", [&target], |r| r.get(0))?;
                log_event(tx, &id, &name, "member.joined", role.as_str())?;
            }
            Ok(Json(json!({})))
        })
        .await
}

// ---- Usage ----

async fn usage(State(app): State<App>, user: User) -> ApiResult<Json<Value>> {
    let since = now() - 30 * 24 * 3600;
    let me = user.id.clone();
    let mut rows = app
        .db
        .run(move |tx| {
            let mut q = tx.prepare(
                "SELECT w.id, w.name, (SELECT COUNT(*) FROM roles x WHERE x.workspace_id = w.id),
                    (SELECT COUNT(*) FROM events e WHERE e.workspace_id = w.id AND e.kind = 'workspace.synced' AND e.at > ?2),
                    (SELECT COUNT(*) FROM shares s WHERE s.workspace_id = w.id),
                    (SELECT COALESCE(SUM(views), 0) FROM shares s WHERE s.workspace_id = w.id)
                 FROM workspaces w JOIN roles m ON m.workspace_id = w.id
                 WHERE m.user_id = ?1 AND w.deleted_at IS NULL ORDER BY w.name LIMIT 200",
            )?;
            let rows = q
                .query_map(params![me, since], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "members": r.get::<_, i64>(2)?,
                        "syncs": r.get::<_, i64>(3)?,
                        "links": r.get::<_, i64>(4)?,
                        "views": r.get::<_, i64>(5)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    for row in &mut rows {
        let id = row["id"].as_str().unwrap_or_default().to_string();
        row["bytes"] = json!(repo_bytes(&app, &id).await);
    }
    Ok(Json(json!({ "workspaces": rows, "max_push_bytes": app.max_push_bytes })))
}

async fn repo_bytes(app: &App, id: &str) -> u64 {
    let mut cmd = git(app);
    cmd.arg("--git-dir").arg(repo_path(app, id)).args(["count-objects", "-v"]);
    let out = run(cmd).await.unwrap_or_default();
    let kib = |name: &str| -> u64 {
        out.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(": ")?.parse().ok()).unwrap_or_default()
    };
    (kib("size") + kib("size-pack")) * 1024
}
