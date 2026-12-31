//! Links that open without an account: documentation, collections and saved responses.

use axum::{
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{header, HeaderName, HeaderValue},
    response::Response,
    routing::{get, put},
    Json, Router,
};
use rusqlite::{params, OptionalExtension, Transaction};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    api::{clean, require_role, Role},
    auth::{random_code, User},
    db::{log_event, now},
    error::{ApiError, ApiResult},
    App,
};

const MAX_CONTENT: usize = 8 * 1024 * 1024;
const MAX_LINKS: i64 = 500;
/// A shared page runs its own script but gets no origin, so it cannot act on this server.
const PAGE_POLICY: &str = "sandbox allow-scripts allow-popups; default-src 'none'; style-src 'unsafe-inline'; \
                           script-src 'unsafe-inline'; img-src https: data:; font-src data:";

pub fn router() -> Router<App> {
    Router::new()
        .route("/shares", get(list).post(create))
        .route("/shares/{id}", put(update).delete(revoke))
        .layer(DefaultBodyLimit::max(MAX_CONTENT + 64 * 1024))
}

#[derive(Deserialize)]
struct Content {
    title: String,
    content_type: String,
    content: String,
    /// 0 never ends.
    #[serde(default)]
    days: i64,
}

impl Content {
    fn check(&self) -> ApiResult<String> {
        if !["text/html", "application/json", "text/plain"].contains(&self.content_type.as_str()) {
            return Err(ApiError::invalid("This kind of content cannot be shared."));
        }
        if self.content.len() > MAX_CONTENT {
            return Err(ApiError::invalid("The content is larger than 8 MB."));
        }
        clean(&self.title, "Title", 200)
    }
    fn expires(&self) -> i64 {
        if self.days > 0 { now() + self.days.min(3650) * 24 * 3600 } else { 0 }
    }
}

#[derive(Deserialize)]
struct NewShare {
    /// Empty for a personal link.
    #[serde(default)]
    workspace: String,
    /// "docs", "collection", "response" or "monitor".
    kind: String,
    /// What it was made from, chosen by the app.
    #[serde(default)]
    source: String,
    #[serde(flatten)]
    content: Content,
}

async fn create(State(app): State<App>, user: User, Json(body): Json<NewShare>) -> ApiResult<Json<Value>> {
    let title = body.content.check()?;
    let kind = clean(&body.kind, "Kind", 40)?;
    app.db
        .run(move |tx| {
            if !body.workspace.is_empty() {
                require_role(tx, &body.workspace, &user.id, Role::Editor)?;
            }
            let count: i64 = tx.query_row("SELECT COUNT(*) FROM shares WHERE user_id = ?1", [&user.id], |r| r.get(0))?;
            if count >= MAX_LINKS {
                return Err(ApiError::conflict("Remove a link you no longer need first."));
            }
            let (id, token) = (Uuid::new_v4().to_string(), random_code(24));
            tx.execute(
                "INSERT INTO shares (id, token, workspace_id, user_id, kind, source, title, content_type, content, created_at, updated_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11)",
                params![id, token, body.workspace, user.id, kind, body.source, title, body.content.content_type, body.content.content, now(), body.content.expires()],
            )?;
            if !body.workspace.is_empty() {
                log_event(tx, &body.workspace, &user.name, "link.created", &title)?;
            }
            Ok(Json(json!({ "id": id, "path": format!("/s/{token}") })))
        })
        .await
}

#[derive(Deserialize)]
struct Scope {
    #[serde(default)]
    workspace: String,
}

async fn list(State(app): State<App>, user: User, Query(scope): Query<Scope>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            if !scope.workspace.is_empty() {
                require_role(tx, &scope.workspace, &user.id, Role::Viewer)?;
            }
            let mut q = tx.prepare(
                "SELECT s.id, s.token, s.kind, s.source, s.title, u.name, s.created_at, s.updated_at, s.expires_at, s.views
                 FROM shares s JOIN users u ON u.id = s.user_id
                 WHERE s.workspace_id = ?1 AND (?1 <> '' OR s.user_id = ?2) ORDER BY s.updated_at DESC",
            )?;
            let rows = q
                .query_map([&scope.workspace, &user.id], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "path": format!("/s/{}", r.get::<_, String>(1)?),
                        "kind": r.get::<_, String>(2)?,
                        "source": r.get::<_, String>(3)?,
                        "title": r.get::<_, String>(4)?,
                        "user": r.get::<_, String>(5)?,
                        "created_at": r.get::<_, i64>(6)?,
                        "updated_at": r.get::<_, i64>(7)?,
                        "expires_at": r.get::<_, i64>(8)?,
                        "views": r.get::<_, i64>(9)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(json!(rows)))
        })
        .await
}

/// The person who made the link, or anyone who may edit its workspace. Returns workspace and title.
fn require_link(tx: &Transaction, id: &str, user: &str) -> ApiResult<(String, String)> {
    let missing = || ApiError::not_found("Link not found.");
    let (workspace, owner, title): (String, String, String) = tx
        .query_row("SELECT workspace_id, user_id, title FROM shares WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?
        .ok_or_else(missing)?;
    if workspace.is_empty() {
        return if owner == user { Ok((workspace, title)) } else { Err(missing()) };
    }
    require_role(tx, &workspace, user, Role::Editor)?;
    Ok((workspace, title))
}

/// New content behind the same address.
async fn update(State(app): State<App>, user: User, Path(id): Path<String>, Json(body): Json<Content>) -> ApiResult<Json<Value>> {
    let title = body.check()?;
    app.db
        .run(move |tx| {
            let (workspace, _) = require_link(tx, &id, &user.id)?;
            tx.execute(
                "UPDATE shares SET title = ?1, content_type = ?2, content = ?3, updated_at = ?4, expires_at = ?5 WHERE id = ?6",
                params![title, body.content_type, body.content, now(), body.expires(), id],
            )?;
            if !workspace.is_empty() {
                log_event(tx, &workspace, &user.name, "link.updated", &title)?;
            }
            Ok(Json(json!({})))
        })
        .await
}

async fn revoke(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            let (workspace, title) = require_link(tx, &id, &user.id)?;
            tx.execute("DELETE FROM shares WHERE id = ?1", [&id])?;
            if !workspace.is_empty() {
                log_event(tx, &workspace, &user.name, "link.revoked", &title)?;
            }
            Ok(Json(json!({})))
        })
        .await
}

pub async fn open_link(State(app): State<App>, Path(token): Path<String>) -> ApiResult<Response> {
    let (kind, content) = app
        .db
        .run(move |tx| {
            let found: (String, String) = tx
                .query_row(
                    "SELECT s.content_type, s.content FROM shares s LEFT JOIN workspaces w ON w.id = s.workspace_id
                     WHERE s.token = ?1 AND (s.expires_at = 0 OR s.expires_at > ?2) AND w.deleted_at IS NULL",
                    params![token, now()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or_else(|| ApiError::not_found("This link does not exist, has expired or was removed."))?;
            tx.execute("UPDATE shares SET views = views + 1 WHERE token = ?1", [&token])?;
            Ok(found)
        })
        .await?;
    let mut res = Response::new(content.into());
    let headers = res.headers_mut();
    let kind = HeaderValue::from_str(&format!("{kind}; charset=utf-8")).map_err(ApiError::internal)?;
    headers.insert(header::CONTENT_TYPE, kind);
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(PAGE_POLICY));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(HeaderName::from_static("x-robots-tag"), HeaderValue::from_static("noindex"));
    Ok(res)
}
