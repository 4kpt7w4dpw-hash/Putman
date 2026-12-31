//! Secrets of a workspace. Members see the names and ask for the values.

use std::path::Path as FilePath;

use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Key,
};
use argon2::password_hash::rand_core::{OsRng, RngCore};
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
    api::{clean, clean_text, require_role, Role},
    auth::User,
    db::{log_event, now},
    error::{ApiError, ApiResult},
    App,
};

pub fn router() -> Router<App> {
    Router::new()
        .route("/workspaces/{id}/secrets", get(list).post(create))
        .route("/secrets/{id}", put(update).delete(remove))
        .route("/secrets/{id}/value", get(value))
        .route("/secrets/{id}/ask", post(ask))
        .route("/secrets/{id}/access/{user}", put(answer))
}

/// The key lies next to the database, so a copy of the database alone does not give the values away.
pub fn load_key(data_dir: &FilePath) -> std::io::Result<[u8; 32]> {
    let path = data_dir.join("secret.key");
    if let Ok(raw) = std::fs::read(&path) {
        return raw.try_into().map_err(|_| std::io::Error::other(format!("{} is damaged", path.display())));
    }
    let mut key = [0u8; 32];
    OsRng.fill_bytes(&mut key);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    std::io::Write::write_all(&mut options.open(&path)?, &key)?;
    Ok(key)
}

fn cipher(key: &[u8; 32]) -> Aes256Gcm {
    Aes256Gcm::new(&Key::<Aes256Gcm>::from(*key))
}

fn seal(key: &[u8; 32], text: &str) -> ApiResult<Vec<u8>> {
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    let sealed = cipher(key).encrypt(&nonce.into(), text.as_bytes()).map_err(|_| ApiError::internal("cannot encrypt"))?;
    Ok([nonce.as_slice(), &sealed].concat())
}

fn unseal(key: &[u8; 32], sealed: &[u8]) -> ApiResult<String> {
    let broken = || ApiError::internal("a secret does not fit secret.key");
    let (nonce, body) = sealed.split_first_chunk::<12>().ok_or_else(broken)?;
    let plain = cipher(key).decrypt(&(*nonce).into(), body).map_err(|_| broken())?;
    String::from_utf8(plain).map_err(|_| broken())
}

struct Secret {
    workspace: String,
    owner: String,
    name: String,
    role: Role,
}

impl Secret {
    /// The person who added it and the workspace owners decide about it.
    fn is_managed_by(&self, user: &str) -> bool {
        self.role == Role::Owner || (self.owner == user && self.role >= Role::Editor)
    }
}

fn find(tx: &Transaction, id: &str, user: &str) -> ApiResult<Secret> {
    let missing = || ApiError::not_found("Secret not found.");
    let (workspace, owner, name): (String, String, String) = tx
        .query_row("SELECT workspace_id, user_id, name FROM secrets WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?
        .ok_or_else(missing)?;
    let role = require_role(tx, &workspace, user, Role::Viewer).map_err(|_| missing())?;
    Ok(Secret { workspace, owner, name, role })
}

fn require_manager(tx: &Transaction, id: &str, user: &str) -> ApiResult<Secret> {
    let secret = find(tx, id, user)?;
    if !secret.is_managed_by(user) {
        return Err(ApiError::forbidden("Only the person who added the secret and workspace owners can do this."));
    }
    Ok(secret)
}

async fn list(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            let role = require_role(tx, &id, &user.id, Role::Viewer)?;
            let mut people: std::collections::HashMap<String, Vec<Value>> = Default::default();
            let mut q = tx.prepare(
                "SELECT a.secret_id, u.id, u.name, a.status, a.reason, a.at FROM secret_access a
                 JOIN secrets s ON s.id = a.secret_id JOIN users u ON u.id = a.user_id WHERE s.workspace_id = ?1 ORDER BY a.at DESC",
            )?;
            for row in q.query_map([&id], |r| {
                let person = json!({
                    "id": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)?, "status": r.get::<_, String>(3)?,
                    "reason": r.get::<_, String>(4)?, "at": r.get::<_, i64>(5)?,
                });
                Ok((r.get::<_, String>(0)?, person))
            })? {
                let (secret, person) = row?;
                people.entry(secret).or_default().push(person);
            }
            let mut q = tx.prepare(
                "SELECT s.id, s.name, s.note, s.user_id, u.name, s.updated_at FROM secrets s JOIN users u ON u.id = s.user_id
                 WHERE s.workspace_id = ?1 ORDER BY s.name",
            )?;
            let rows = q
                .query_map([&id], |r| {
                    let secret: String = r.get(0)?;
                    let owner: String = r.get(3)?;
                    let asked = people.remove(&secret).unwrap_or_default();
                    let mine = asked.iter().find(|p| p["id"] == user.id.as_str());
                    let status = if owner == user.id { json!("granted") } else { mine.map_or(json!(""), |p| p["status"].clone()) };
                    let manages = Secret { workspace: String::new(), name: String::new(), owner: owner.clone(), role }.is_managed_by(&user.id);
                    Ok(json!({
                        "id": secret,
                        "name": r.get::<_, String>(1)?,
                        "note": r.get::<_, String>(2)?,
                        "owner": r.get::<_, String>(4)?,
                        "updated_at": r.get::<_, i64>(5)?,
                        "status": status,
                        "manages": manages,
                        "people": if manages { asked } else { Vec::new() },
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(json!(rows)))
        })
        .await
}

#[derive(Deserialize)]
struct Body {
    name: String,
    #[serde(default)]
    note: String,
    /// Missing keeps the value when a secret is changed.
    #[serde(default)]
    value: Option<String>,
}

fn check_value(value: &str) -> ApiResult<()> {
    match value.len() {
        0 => Err(ApiError::invalid("Value is required.")),
        1..=16384 => Ok(()),
        _ => Err(ApiError::invalid("The value is longer than 16 KB.")),
    }
}

fn name_is_free(tx: &Transaction, workspace: &str, name: &str, except: &str) -> ApiResult<()> {
    let taken: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM secrets WHERE workspace_id = ?1 AND name = ?2 AND id <> ?3)",
        [workspace, name, except],
        |r| r.get(0),
    )?;
    if taken { Err(ApiError::conflict("A secret with this name already exists.")) } else { Ok(()) }
}

async fn create(State(app): State<App>, user: User, Path(id): Path<String>, Json(body): Json<Body>) -> ApiResult<Json<Value>> {
    let (name, note) = (clean(&body.name, "Name", 100)?, clean_text(&body.note, "Note", 500)?);
    let value = body.value.unwrap_or_default();
    check_value(&value)?;
    let sealed = seal(&app.secret_key, &value)?;
    app.db
        .run(move |tx| {
            require_role(tx, &id, &user.id, Role::Editor)?;
            name_is_free(tx, &id, &name, "")?;
            let secret = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO secrets (id, workspace_id, user_id, name, note, value, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![secret, id, user.id, name, note, sealed, now()],
            )?;
            log_event(tx, &id, &user.name, "secret.created", &name)?;
            Ok(Json(json!({ "id": secret })))
        })
        .await
}

async fn update(State(app): State<App>, user: User, Path(id): Path<String>, Json(body): Json<Body>) -> ApiResult<Json<Value>> {
    let (name, note) = (clean(&body.name, "Name", 100)?, clean_text(&body.note, "Note", 500)?);
    if let Some(v) = &body.value {
        check_value(v)?;
    }
    let sealed = body.value.map(|v| seal(&app.secret_key, &v)).transpose()?;
    app.db
        .run(move |tx| {
            let secret = require_manager(tx, &id, &user.id)?;
            name_is_free(tx, &secret.workspace, &name, &id)?;
            tx.execute(
                "UPDATE secrets SET name = ?1, note = ?2, value = COALESCE(?3, value), updated_at = ?4 WHERE id = ?5",
                params![name, note, sealed, now(), id],
            )?;
            log_event(tx, &secret.workspace, &user.name, "secret.updated", &name)?;
            Ok(Json(json!({})))
        })
        .await
}

async fn remove(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            let secret = require_manager(tx, &id, &user.id)?;
            tx.execute("DELETE FROM secrets WHERE id = ?1", [&id])?;
            log_event(tx, &secret.workspace, &user.name, "secret.deleted", &secret.name)?;
            Ok(Json(json!({})))
        })
        .await
}

/// Every reading ends up in the activity log.
async fn value(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let sealed = app
        .db
        .run(move |tx| {
            let secret = find(tx, &id, &user.id)?;
            let granted: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM secret_access WHERE secret_id = ?1 AND user_id = ?2 AND status = 'granted')",
                [&id, &user.id],
                |r| r.get(0),
            )?;
            if secret.owner != user.id && !granted {
                return Err(ApiError::forbidden("Ask for access to this secret first."));
            }
            log_event(tx, &secret.workspace, &user.name, "secret.read", &secret.name)?;
            Ok(tx.query_row("SELECT value FROM secrets WHERE id = ?1", [&id], |r| r.get::<_, Vec<u8>>(0))?)
        })
        .await?;
    Ok(Json(json!({ "value": unseal(&app.secret_key, &sealed)? })))
}

#[derive(Deserialize)]
struct Reason {
    #[serde(default)]
    reason: String,
}

async fn ask(State(app): State<App>, user: User, Path(id): Path<String>, Json(body): Json<Reason>) -> ApiResult<Json<Value>> {
    let reason = clean_text(&body.reason, "Reason", 500)?;
    app.db
        .run(move |tx| {
            let secret = find(tx, &id, &user.id)?;
            tx.execute(
                "INSERT INTO secret_access (secret_id, user_id, status, reason, at) VALUES (?1, ?2, 'pending', ?3, ?4)
                 ON CONFLICT DO UPDATE SET status = 'pending', reason = excluded.reason, at = excluded.at WHERE status <> 'granted'",
                params![id, user.id, reason, now()],
            )?;
            log_event(tx, &secret.workspace, &user.name, "secret.asked", &secret.name)?;
            Ok(Json(json!({})))
        })
        .await
}

#[derive(Deserialize)]
struct Answer {
    allow: bool,
}

async fn answer(
    State(app): State<App>,
    user: User,
    Path((id, target)): Path<(String, String)>,
    Json(body): Json<Answer>,
) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            let secret = require_manager(tx, &id, &user.id)?;
            require_role(tx, &secret.workspace, &target, Role::Viewer)
                .map_err(|_| ApiError::invalid("This person is not in the workspace."))?;
            let status = if body.allow { "granted" } else { "denied" };
            tx.execute(
                "INSERT INTO secret_access (secret_id, user_id, status, reason, at) VALUES (?1, ?2, ?3, '', ?4)
                 ON CONFLICT DO UPDATE SET status = excluded.status, at = excluded.at",
                params![id, target, status, now()],
            )?;
            let name: String = tx.query_row("SELECT name FROM users WHERE id = ?1", [&target], |r| r.get(0))?;
            log_event(tx, &secret.workspace, &user.name, &format!("secret.{status}"), &format!("{} for {name}", secret.name))?;
            Ok(Json(json!({})))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_opens_only_with_its_key() {
        let sealed = seal(&[7; 32], "p4ss").unwrap();
        assert!(!sealed.windows(4).any(|w| w == b"p4ss"));
        assert_eq!(unseal(&[7; 32], &sealed).unwrap(), "p4ss");
        assert!(unseal(&[8; 32], &sealed).is_err());
    }
}
