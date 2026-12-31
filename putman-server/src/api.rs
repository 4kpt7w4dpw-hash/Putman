//! Accounts, workspaces, members, invites and the activity log.

use axum::{
    extract::{DefaultBodyLimit, Path, Query, State},
    routing::{delete, get, post},
    Json, Router,
};
use rusqlite::{params, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    auth::{create_session, digest, hash_password, random_code, verify_password, User},
    db::{log_event, now},
    error::{ApiError, ApiResult},
    git_http, groups, pulls, security, sharing, vault, App, Signup,
};

const INVITE_DAYS: i64 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Viewer,
    Editor,
    Owner,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Editor => "editor",
            Self::Owner => "owner",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "owner" => Self::Owner,
            "editor" => Self::Editor,
            _ => Self::Viewer,
        }
    }
    /// From the `roles` view.
    pub fn from_level(level: i64) -> Self {
        match level {
            3.. => Self::Owner,
            2 => Self::Editor,
            _ => Self::Viewer,
        }
    }
}

/// Fails unless the user has at least `needed` in a live workspace. Outsiders get "not found".
pub fn require_role(tx: &Transaction, workspace: &str, user: &str, needed: Role) -> ApiResult<Role> {
    let role = tx
        .query_row(
            "SELECT m.level FROM roles m JOIN workspaces w ON w.id = m.workspace_id
             WHERE m.workspace_id = ?1 AND m.user_id = ?2 AND w.deleted_at IS NULL",
            [workspace, user],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .map(Role::from_level)
        .ok_or_else(|| ApiError::not_found("Workspace not found."))?;
    if role < needed {
        return Err(ApiError::forbidden(format!("This needs the {} role in the workspace.", needed.as_str())));
    }
    Ok(role)
}

pub fn clean(value: &str, field: &str, max: usize) -> ApiResult<String> {
    let v = value.trim();
    if v.is_empty() {
        return Err(ApiError::invalid(format!("{field} is required.")));
    }
    if v.chars().count() > max {
        return Err(ApiError::invalid(format!("{field} is longer than {max} characters.")));
    }
    if v.chars().any(char::is_control) {
        return Err(ApiError::invalid(format!("{field} has characters that are not allowed.")));
    }
    Ok(v.to_string())
}

/// Longer text that may have several lines and may be empty.
pub fn clean_text(value: &str, field: &str, max: usize) -> ApiResult<String> {
    let v = value.trim();
    if v.chars().count() > max {
        return Err(ApiError::invalid(format!("{field} is longer than {max} characters.")));
    }
    Ok(v.to_string())
}

fn clean_email(value: &str) -> ApiResult<String> {
    let email = clean(value, "Email", 200)?.to_lowercase();
    let ok = email
        .split_once('@')
        .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('@'));
    if !ok || email.contains(|c: char| c.is_whitespace() || c == '<' || c == '>') {
        return Err(ApiError::invalid("Enter a valid email address."));
    }
    Ok(email)
}

/// Names end up in git commits, where angle brackets delimit the email.
fn clean_name(value: &str) -> ApiResult<String> {
    let name = clean(value, "Name", 80)?;
    if name.contains(['<', '>']) {
        return Err(ApiError::invalid("Name cannot contain < or >."));
    }
    Ok(name)
}

fn check_password(p: &str) -> ApiResult<()> {
    match p.chars().count() {
        0..=9 => Err(ApiError::invalid("Use a password of at least 10 characters.")),
        10..=200 => Ok(()),
        _ => Err(ApiError::invalid("The password is longer than 200 characters.")),
    }
}

pub fn router() -> Router<App> {
    Router::new()
        .route("/register", post(register))
        .route("/login", post(login))
        .route("/logout", post(logout))
        .route("/me", get(me).patch(update_me))
        .route("/me/password", post(change_password))
        .route("/sessions", get(sessions))
        .route("/sessions/{id}", delete(end_session))
        .route("/workspaces", get(workspaces).post(create_workspace))
        .route("/workspaces/{id}", get(workspace).patch(update_workspace).delete(delete_workspace))
        .route("/workspaces/{id}/members", get(members))
        .route("/workspaces/{id}/members/{user}", axum::routing::patch(set_role).delete(remove_member))
        .route("/workspaces/{id}/invites", get(invites).post(create_invite))
        .route("/workspaces/{id}/invites/{invite}", delete(revoke_invite))
        .route("/workspaces/{id}/events", get(events))
        .route("/invites/accept", post(accept_invite))
        .merge(security::router())
        .merge(groups::router())
        .merge(pulls::router())
        .merge(sharing::router())
        .merge(vault::router())
        .layer(DefaultBodyLimit::max(64 * 1024))
}

// ---- Accounts ----

#[derive(Deserialize)]
struct Register {
    email: String,
    name: String,
    password: String,
    /// Setup code for the first account, invite code after that.
    #[serde(default)]
    code: String,
    #[serde(default)]
    device: String,
}

struct Invite {
    id: String,
    workspace: String,
    role: Role,
}

fn find_invite(tx: &Transaction, code: &str, email: &str) -> ApiResult<Invite> {
    let code = code.trim().to_uppercase();
    let (id, workspace, role, bound) = tx
        .query_row(
            "SELECT i.id, i.workspace_id, i.role, i.email FROM invites i
             JOIN workspaces w ON w.id = i.workspace_id
             WHERE i.code_hash = ?1 AND i.used_at IS NULL AND i.expires_at > ?2 AND w.deleted_at IS NULL",
            params![digest(&code), now()],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| ApiError::invalid("This invite code is wrong, used or expired."))?;
    if !bound.is_empty() && !bound.eq_ignore_ascii_case(email) {
        return Err(ApiError::forbidden("This invite is for another email address."));
    }
    Ok(Invite { id, workspace, role: Role::parse(&role) })
}

fn use_invite(tx: &Transaction, invite: &Invite, user_id: &str, user_name: &str) -> ApiResult<()> {
    let added = tx.execute(
        "INSERT INTO members (workspace_id, user_id, role, added_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT DO NOTHING",
        params![invite.workspace, user_id, invite.role.as_str(), now()],
    )?;
    if added == 0 {
        return Err(ApiError::conflict("You are already a member of this workspace."));
    }
    tx.execute("UPDATE invites SET used_at = ?1 WHERE id = ?2", params![now(), invite.id])?;
    log_event(tx, &invite.workspace, user_name, "member.joined", invite.role.as_str())
}

/// Checks whether this registration is allowed. Returns the invite to use, if any.
fn allow_register(tx: &Transaction, app: &App, code: &str, email: &str) -> ApiResult<Option<Invite>> {
    let users: i64 = tx.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
    if users == 0 {
        if digest(code.trim()) != digest(&app.setup_code) {
            return Err(ApiError::forbidden("The first account needs the setup code from the server log."));
        }
        return Ok(None);
    }
    if code.trim().is_empty() {
        return match app.signup {
            Signup::Open => Ok(None),
            Signup::Invite => Err(ApiError::forbidden("This server needs an invite code to create an account.")),
        };
    }
    find_invite(tx, code, email).map(Some)
}

async fn register(State(app): State<App>, Json(body): Json<Register>) -> ApiResult<Json<Value>> {
    let email = clean_email(&body.email)?;
    let name = clean_name(&body.name)?;
    check_password(&body.password)?;
    // Check the code before spending time on the password hash, and again when saving.
    let (app2, code, mail) = (app.clone(), body.code.clone(), email.clone());
    app.db.run(move |tx| allow_register(tx, &app2, &code, &mail).map(|_| ())).await?;
    let hash = hash_password(body.password).await?;
    let app2 = app.clone();
    app.db
        .run(move |tx| {
            let invite = allow_register(tx, &app2, &body.code, &email)?;
            let taken: bool =
                tx.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE email = ?1)", [&email], |r| r.get(0))?;
            if taken {
                return Err(ApiError::conflict("An account with this email already exists. Sign in instead."));
            }
            let id = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO users (id, email, name, password_hash, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, email, name, hash, now()],
            )?;
            if let Some(invite) = invite {
                use_invite(tx, &invite, &id, &name)?;
            }
            let token = create_session(tx, &id, &body.device)?;
            Ok(Json(json!({ "token": token, "user": { "id": id, "email": email, "name": name } })))
        })
        .await
}

#[derive(Deserialize)]
struct Login {
    email: String,
    password: String,
    #[serde(default)]
    device: String,
    /// From the authenticator app, or a recovery code.
    #[serde(default)]
    code: String,
}

async fn login(State(app): State<App>, Json(body): Json<Login>) -> ApiResult<Json<Value>> {
    let email = body.email.trim().to_lowercase();
    if email.len() > 200 || body.password.len() > 1000 {
        return Err(ApiError::unauthorized("Wrong email or password."));
    }
    app.logins.check(&email)?;
    let lookup = email.clone();
    let found = app
        .db
        .run(move |tx| {
            Ok(tx
                .query_row("SELECT id, name, password_hash FROM users WHERE email = ?1", [lookup], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
                })
                .optional()?)
        })
        .await?;
    let ok = verify_password(body.password, found.as_ref().map(|f| f.2.clone())).await?;
    let (Some((id, name, _)), true) = (found, ok) else {
        app.logins.fail(&email);
        return Err(ApiError::unauthorized("Wrong email or password."));
    };
    let (uid, code) = (id.clone(), body.code.clone());
    if let Err(e) = app.db.run(move |tx| security::check_second_step(tx, &uid, &code)).await {
        // A missing code is the normal first step, a wrong one is a guess.
        if !body.code.trim().is_empty() {
            app.logins.fail(&email);
        }
        return Err(e);
    }
    app.logins.clear(&email);
    app.db
        .run(move |tx| {
            let token = create_session(tx, &id, &body.device)?;
            Ok(Json(json!({ "token": token, "user": { "id": id, "email": email, "name": name } })))
        })
        .await
}

async fn logout(State(app): State<App>, user: User) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            tx.execute("DELETE FROM sessions WHERE id = ?1", [user.session_id])?;
            Ok(Json(json!({})))
        })
        .await
}

async fn me(State(app): State<App>, user: User) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            let two_factor: bool = tx.query_row("SELECT totp_on FROM users WHERE id = ?1", [&user.id], |r| r.get(0))?;
            Ok(Json(json!({ "id": user.id, "email": user.email, "name": user.name, "two_factor": two_factor })))
        })
        .await
}

#[derive(Deserialize)]
struct UpdateMe {
    name: String,
}

async fn update_me(State(app): State<App>, user: User, Json(body): Json<UpdateMe>) -> ApiResult<Json<Value>> {
    let name = clean_name(&body.name)?;
    app.db
        .run(move |tx| {
            tx.execute("UPDATE users SET name = ?1 WHERE id = ?2", [&name, &user.id])?;
            Ok(Json(json!({ "id": user.id, "email": user.email, "name": name })))
        })
        .await
}

#[derive(Deserialize)]
struct ChangePassword {
    current: String,
    new: String,
}

/// Ends every other session, so a stolen token stops working.
async fn change_password(
    State(app): State<App>,
    user: User,
    Json(body): Json<ChangePassword>,
) -> ApiResult<Json<Value>> {
    check_password(&body.new)?;
    app.logins.check(&user.email)?;
    let id = user.id.clone();
    let stored: String = app
        .db
        .run(move |tx| Ok(tx.query_row("SELECT password_hash FROM users WHERE id = ?1", [id], |r| r.get(0))?))
        .await?;
    if !verify_password(body.current, Some(stored)).await? {
        app.logins.fail(&user.email);
        return Err(ApiError::forbidden("The current password is wrong."));
    }
    let hash = hash_password(body.new).await?;
    app.db
        .run(move |tx| {
            tx.execute("UPDATE users SET password_hash = ?1 WHERE id = ?2", [&hash, &user.id])?;
            tx.execute("DELETE FROM sessions WHERE user_id = ?1 AND id <> ?2", [&user.id, &user.session_id])?;
            Ok(Json(json!({})))
        })
        .await
}

async fn sessions(State(app): State<App>, user: User) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            let mut q = tx.prepare(
                "SELECT id, device, created_at, last_used_at FROM sessions WHERE user_id = ?1 ORDER BY last_used_at DESC",
            )?;
            let rows = q
                .query_map([&user.id], |r| {
                    let id: String = r.get(0)?;
                    Ok(json!({
                        "current": id == user.session_id,
                        "id": id,
                        "device": r.get::<_, String>(1)?,
                        "created_at": r.get::<_, i64>(2)?,
                        "last_used_at": r.get::<_, i64>(3)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(json!(rows)))
        })
        .await
}

async fn end_session(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            match tx.execute("DELETE FROM sessions WHERE id = ?1 AND user_id = ?2", [id, user.id])? {
                0 => Err(ApiError::not_found("Session not found.")),
                _ => Ok(Json(json!({}))),
            }
        })
        .await
}

// ---- Workspaces ----

const WORKSPACE_COLUMNS: &str = "w.id, w.name, w.description, w.head, w.created_at, w.updated_at, m.level,
    (SELECT COUNT(*) FROM roles x WHERE x.workspace_id = w.id), w.listed, w.forked_from";

fn workspace_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let id: String = r.get(0)?;
    Ok(json!({
        "git_path": format!("/git/{id}.git"),
        "id": id,
        "name": r.get::<_, String>(1)?,
        "description": r.get::<_, String>(2)?,
        "head": r.get::<_, String>(3)?,
        "created_at": r.get::<_, i64>(4)?,
        "updated_at": r.get::<_, i64>(5)?,
        "role": Role::from_level(r.get(6)?),
        "members": r.get::<_, i64>(7)?,
        "listed": r.get::<_, bool>(8)?,
        "forked_from": r.get::<_, String>(9)?,
    }))
}

pub fn load_workspace(tx: &Transaction, id: &str, user: &str) -> ApiResult<Json<Value>> {
    require_role(tx, id, user, Role::Viewer)?;
    let sql = format!(
        "SELECT {WORKSPACE_COLUMNS} FROM workspaces w JOIN roles m ON m.workspace_id = w.id
         WHERE w.id = ?1 AND m.user_id = ?2"
    );
    Ok(Json(tx.query_row(&sql, [id, user], workspace_json)?))
}

async fn workspaces(State(app): State<App>, user: User) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            let mut q = tx.prepare(&format!(
                "SELECT {WORKSPACE_COLUMNS} FROM workspaces w JOIN roles m ON m.workspace_id = w.id
                 WHERE m.user_id = ?1 AND w.deleted_at IS NULL ORDER BY w.updated_at DESC, w.name"
            ))?;
            let rows = q.query_map([user.id], workspace_json)?.collect::<Result<Vec<_>, _>>()?;
            Ok(Json(json!(rows)))
        })
        .await
}

#[derive(Deserialize)]
struct WorkspaceBody {
    name: String,
    #[serde(default)]
    description: String,
    /// Whether everyone with an account sees that the workspace exists. Missing keeps it as it is.
    #[serde(default)]
    listed: Option<bool>,
}

impl WorkspaceBody {
    fn cleaned(&self) -> ApiResult<(String, String)> {
        let name = clean(&self.name, "Workspace name", 100)?;
        let description = self.description.trim().to_string();
        if description.chars().count() > 2000 {
            return Err(ApiError::invalid("Description is longer than 2000 characters."));
        }
        Ok((name, description))
    }
}

async fn create_workspace(
    State(app): State<App>,
    user: User,
    Json(body): Json<WorkspaceBody>,
) -> ApiResult<Json<Value>> {
    let (name, description) = body.cleaned()?;
    let id = Uuid::new_v4().to_string();
    git_http::create_repo(&app, &id).await?;
    app.db
        .run(move |tx| {
            tx.execute(
                "INSERT INTO workspaces (id, name, description, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
                params![id, name, description, now()],
            )?;
            tx.execute(
                "INSERT INTO members (workspace_id, user_id, role, added_at) VALUES (?1, ?2, 'owner', ?3)",
                params![id, user.id, now()],
            )?;
            log_event(tx, &id, &user.name, "workspace.created", &name)?;
            load_workspace(tx, &id, &user.id)
        })
        .await
}

async fn workspace(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.db.run(move |tx| load_workspace(tx, &id, &user.id)).await
}

async fn update_workspace(
    State(app): State<App>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<WorkspaceBody>,
) -> ApiResult<Json<Value>> {
    let (name, description) = body.cleaned()?;
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Owner)?;
            tx.execute("UPDATE workspaces SET name = ?1, description = ?2 WHERE id = ?3", [&name, &description, &id])?;
            if let Some(listed) = body.listed {
                tx.execute("UPDATE workspaces SET listed = ?1 WHERE id = ?2", params![listed, id])?;
            }
            log_event(tx, &id, &user.name, "workspace.updated", &name)?;
            load_workspace(tx, &id, &user.id)
        })
        .await
}

/// Hides the workspace. Its git data stays on disk so an admin can bring it back.
async fn delete_workspace(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Owner)?;
            tx.execute("UPDATE workspaces SET deleted_at = ?1 WHERE id = ?2", params![now(), id])?;
            log_event(tx, &id, &user.name, "workspace.deleted", "")?;
            Ok(Json(json!({})))
        })
        .await
}

// ---- Members ----

async fn members(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Viewer)?;
            let mut q = tx.prepare(
                "SELECT u.id, u.name, u.email, r.level, COALESCE(m.added_at, 0), m.user_id IS NOT NULL, COALESCE(m.role, ''),
                    (SELECT GROUP_CONCAT(g.name, ', ') FROM groups g
                     JOIN workspace_groups w ON w.group_id = g.id AND w.workspace_id = r.workspace_id
                     JOIN group_members x ON x.group_id = g.id AND x.user_id = u.id)
                 FROM roles r JOIN users u ON u.id = r.user_id
                 LEFT JOIN members m ON m.workspace_id = r.workspace_id AND m.user_id = r.user_id
                 WHERE r.workspace_id = ?1 ORDER BY m.user_id IS NULL, m.added_at, u.name",
            )?;
            let rows = q
                .query_map([&id], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "email": r.get::<_, String>(2)?,
                        "role": Role::from_level(r.get(3)?),
                        "added_at": r.get::<_, i64>(4)?,
                        "direct": r.get::<_, bool>(5)?,
                        "own_role": r.get::<_, String>(6)?,
                        "groups": r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(json!(rows)))
        })
        .await
}

fn member(tx: &Transaction, workspace: &str, user: &str) -> ApiResult<(Role, String)> {
    tx.query_row(
        "SELECT m.role, u.name FROM members m JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = ?1 AND m.user_id = ?2",
        [workspace, user],
        |r| Ok((Role::parse(&r.get::<_, String>(0)?), r.get(1)?)),
    )
    .optional()?
    .ok_or_else(|| ApiError::not_found("Member not found."))
}

/// A workspace must keep at least one owner.
fn keep_an_owner(tx: &Transaction, workspace: &str, leaving: &str) -> ApiResult<()> {
    let others: i64 = tx.query_row(
        "SELECT COUNT(*) FROM members WHERE workspace_id = ?1 AND role = 'owner' AND user_id <> ?2",
        [workspace, leaving],
        |r| r.get(0),
    )?;
    if others == 0 {
        return Err(ApiError::conflict("Make someone else an owner first."));
    }
    Ok(())
}

#[derive(Deserialize)]
struct RoleBody {
    role: Role,
}

async fn set_role(
    State(app): State<App>,
    user: User,
    Path((id, target)): Path<(String, String)>,
    Json(body): Json<RoleBody>,
) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Owner)?;
            let (old, name) = member(tx, &id, &target)?;
            if old == Role::Owner && body.role != Role::Owner {
                keep_an_owner(tx, &id, &target)?;
            }
            tx.execute(
                "UPDATE members SET role = ?1 WHERE workspace_id = ?2 AND user_id = ?3",
                [body.role.as_str(), &id, &target],
            )?;
            log_event(tx, &id, &user.name, "member.role", &format!("{name}: {}", body.role.as_str()))?;
            Ok(Json(json!({})))
        })
        .await
}

/// Owners remove anyone. Everyone can leave.
async fn remove_member(
    State(app): State<App>,
    user: User,
    Path((id, target)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            let leaving = target == user.id;
            require_role(tx, &id, &user.id, if leaving { Role::Viewer } else { Role::Owner })?;
            let (role, name) = member(tx, &id, &target)?;
            if role == Role::Owner {
                keep_an_owner(tx, &id, &target)?;
            }
            tx.execute("DELETE FROM members WHERE workspace_id = ?1 AND user_id = ?2", [&id, &target])?;
            let kind = if leaving { "member.left" } else { "member.removed" };
            log_event(tx, &id, &user.name, kind, &name)?;
            Ok(Json(json!({})))
        })
        .await
}

// ---- Invites ----

#[derive(Deserialize)]
struct InviteBody {
    role: Role,
    /// Optional. Only this address can use the code.
    #[serde(default)]
    email: String,
}

async fn create_invite(
    State(app): State<App>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<InviteBody>,
) -> ApiResult<Json<Value>> {
    let email = if body.email.trim().is_empty() { String::new() } else { clean_email(&body.email)? };
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Owner)?;
            let (invite, code) = (Uuid::new_v4().to_string(), random_code(24));
            let expires = now() + INVITE_DAYS * 24 * 3600;
            tx.execute(
                "INSERT INTO invites (id, code_hash, workspace_id, role, email, created_by, created_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![invite, digest(&code), id, body.role.as_str(), email, user.id, now(), expires],
            )?;
            log_event(tx, &id, &user.name, "invite.created", body.role.as_str())?;
            Ok(Json(json!({ "id": invite, "code": code, "role": body.role, "email": email, "expires_at": expires })))
        })
        .await
}

async fn invites(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Owner)?;
            let mut q = tx.prepare(
                "SELECT id, role, email, created_at, expires_at FROM invites
                 WHERE workspace_id = ?1 AND used_at IS NULL AND expires_at > ?2 ORDER BY created_at DESC",
            )?;
            let rows = q
                .query_map(params![id, now()], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "role": r.get::<_, String>(1)?,
                        "email": r.get::<_, String>(2)?,
                        "created_at": r.get::<_, i64>(3)?,
                        "expires_at": r.get::<_, i64>(4)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(json!(rows)))
        })
        .await
}

async fn revoke_invite(
    State(app): State<App>,
    user: User,
    Path((id, invite)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Owner)?;
            match tx.execute(
                "DELETE FROM invites WHERE id = ?1 AND workspace_id = ?2 AND used_at IS NULL",
                [&invite, &id],
            )? {
                0 => Err(ApiError::not_found("Invite not found.")),
                _ => {
                    log_event(tx, &id, &user.name, "invite.revoked", "")?;
                    Ok(Json(json!({})))
                }
            }
        })
        .await
}

#[derive(Deserialize)]
struct CodeBody {
    code: String,
}

async fn accept_invite(State(app): State<App>, user: User, Json(body): Json<CodeBody>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            let invite = find_invite(tx, &body.code, &user.email)?;
            use_invite(tx, &invite, &user.id, &user.name)?;
            load_workspace(tx, &invite.workspace, &user.id)
        })
        .await
}

// ---- Activity log ----

#[derive(Deserialize)]
struct EventsQuery {
    /// Return events older than this id.
    before: Option<i64>,
}

async fn events(
    State(app): State<App>,
    user: User,
    Path(id): Path<String>,
    Query(q): Query<EventsQuery>,
) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Viewer)?;
            let mut stmt = tx.prepare(
                "SELECT id, user_name, kind, detail, at FROM events
                 WHERE workspace_id = ?1 AND id < ?2 ORDER BY id DESC LIMIT 100",
            )?;
            let rows = stmt
                .query_map(params![id, q.before.unwrap_or(i64::MAX)], |r| {
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?,
                        "user": r.get::<_, String>(1)?,
                        "kind": r.get::<_, String>(2)?,
                        "detail": r.get::<_, String>(3)?,
                        "at": r.get::<_, i64>(4)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(json!(rows)))
        })
        .await
}
