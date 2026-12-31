//! Two-step sign-in and personal API keys.

use axum::{
    extract::{Path, State},
    routing::{delete, get, post},
    Json, Router,
};
use hmac::{Hmac, Mac};
use rusqlite::{params, OptionalExtension, Transaction};
use serde::Deserialize;
use serde_json::{json, Value};
use sha1::Sha1;
use uuid::Uuid;

use crate::{
    api::clean,
    auth::{digest, random_code, verify_password, User, KEY_PREFIX},
    db::now,
    error::{ApiError, ApiResult},
    App,
};

const STEP: i64 = 30;

pub fn router() -> Router<App> {
    Router::new()
        .route("/me/2fa/start", post(start))
        .route("/me/2fa/enable", post(enable))
        .route("/me/2fa/disable", post(disable))
        .route("/keys", get(keys).post(create_key))
        .route("/keys/{id}", delete(delete_key))
}

// ---- Codes ----

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

fn from_base32(text: &str) -> Vec<u8> {
    let (mut out, mut bits, mut have) = (Vec::new(), 0u32, 0);
    for v in text.bytes().filter_map(|c| BASE32.iter().position(|b| *b == c)) {
        bits = (bits << 5) | v as u32;
        have += 5;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
        }
    }
    out
}

/// RFC 6238 with SHA-1 and six digits, which every authenticator app supports.
fn code_at(secret: &[u8], step: i64) -> String {
    let Ok(mut mac) = Hmac::<Sha1>::new_from_slice(secret) else { return String::new() };
    mac.update(&step.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let at = (hash[19] & 0xf) as usize;
    let n = u32::from_be_bytes([hash[at], hash[at + 1], hash[at + 2], hash[at + 3]]) & 0x7fff_ffff;
    format!("{:06}", n % 1_000_000)
}

/// What an authenticator app shows for a secret right now.
pub fn code_now(secret: &str) -> String {
    code_at(&from_base32(secret), now() / STEP)
}

/// Step the code belongs to. The clocks may differ by one step.
fn matching_step(secret: &str, code: &str, after: i64) -> Option<i64> {
    let secret = from_base32(secret);
    let current = now() / STEP;
    (current - 1..=current + 1).find(|s| *s > after && digest(&code_at(&secret, *s)) == digest(code))
}

/// Fails when the account uses two steps and `code` is neither right nor a recovery code.
pub fn check_second_step(tx: &Transaction, user: &str, code: &str) -> ApiResult<()> {
    let (on, secret, last, recovery) = tx.query_row(
        "SELECT totp_on, totp_secret, totp_last, recovery FROM users WHERE id = ?1",
        [user],
        |r| Ok((r.get::<_, bool>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?)),
    )?;
    if !on {
        return Ok(());
    }
    let code: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase();
    if code.is_empty() {
        return Err(ApiError::code_required());
    }
    if let Some(step) = matching_step(&secret, &code, last) {
        // Each code works once.
        tx.execute("UPDATE users SET totp_last = ?1 WHERE id = ?2", params![step, user])?;
        return Ok(());
    }
    let (used, left): (Vec<&str>, Vec<&str>) = recovery.split(' ').partition(|h| *h == digest(&code));
    if used.is_empty() {
        return Err(ApiError { message: "The code is wrong. Try the next one.".into(), ..ApiError::code_required() });
    }
    tx.execute("UPDATE users SET recovery = ?1 WHERE id = ?2", [&left.join(" "), user])?;
    Ok(())
}

async fn check_password(app: &App, user: &User, password: String) -> ApiResult<()> {
    app.logins.check(&user.email)?;
    let id = user.id.clone();
    let stored: String =
        app.db.run(move |tx| Ok(tx.query_row("SELECT password_hash FROM users WHERE id = ?1", [id], |r| r.get(0))?)).await?;
    if verify_password(password, Some(stored)).await? {
        return Ok(());
    }
    app.logins.fail(&user.email);
    Err(ApiError::forbidden("The password is wrong."))
}

#[derive(Deserialize)]
struct Password {
    password: String,
    #[serde(default)]
    code: String,
}

async fn start(State(app): State<App>, user: User, Json(body): Json<Password>) -> ApiResult<Json<Value>> {
    check_password(&app, &user, body.password).await?;
    // 32 characters of an alphabet without 0, 1, 8, 9, I and O carry 160 bits when read as base 32.
    let secret: String = random_code(32).chars().map(|c| match c { '8' => 'I', '9' => 'O', c => c }).collect();
    app.db
        .run(move |tx| {
            let n = tx.execute("UPDATE users SET totp_secret = ?1 WHERE id = ?2 AND totp_on = 0", [&secret, &user.id])?;
            if n == 0 {
                return Err(ApiError::conflict("Two-step sign-in is already on."));
            }
            let label = user.email.replace('@', "%40");
            Ok(Json(json!({
                "secret": secret,
                "uri": format!("otpauth://totp/PutMan:{label}?secret={secret}&issuer=PutMan"),
            })))
        })
        .await
}

#[derive(Deserialize)]
struct Code {
    code: String,
}

async fn enable(State(app): State<App>, user: User, Json(body): Json<Code>) -> ApiResult<Json<Value>> {
    app.logins.check(&user.email)?;
    let email = user.email.clone();
    let done = app
        .db
        .run(move |tx| {
            let (on, secret): (bool, String) =
                tx.query_row("SELECT totp_on, totp_secret FROM users WHERE id = ?1", [&user.id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            if on || secret.is_empty() {
                return Err(ApiError::conflict("Start again to set up two-step sign-in."));
            }
            let Some(step) = matching_step(&secret, body.code.trim(), 0) else { return Ok(None) };
            let codes: Vec<String> = (0..8).map(|_| random_code(10)).collect();
            let hashes: Vec<String> = codes.iter().map(|c| digest(c)).collect();
            tx.execute(
                "UPDATE users SET totp_on = 1, totp_last = ?1, recovery = ?2 WHERE id = ?3",
                params![step, hashes.join(" "), user.id],
            )?;
            // Other devices have to sign in again, now with a code.
            tx.execute("DELETE FROM sessions WHERE user_id = ?1 AND id <> ?2", [&user.id, &user.session_id])?;
            Ok(Some(codes))
        })
        .await?;
    match done {
        Some(codes) => Ok(Json(json!({ "recovery": codes }))),
        None => {
            app.logins.fail(&email);
            Err(ApiError::forbidden("The code is wrong. Check the clock of your phone and try the next one."))
        }
    }
}

async fn disable(State(app): State<App>, user: User, Json(body): Json<Password>) -> ApiResult<Json<Value>> {
    check_password(&app, &user, body.password).await?;
    let (id, email) = (user.id.clone(), user.email.clone());
    let checked = app.db.run(move |tx| check_second_step(tx, &id, &body.code)).await;
    if let Err(e) = checked {
        app.logins.fail(&email);
        return Err(e);
    }
    app.db
        .run(move |tx| {
            tx.execute("UPDATE users SET totp_on = 0, totp_secret = '', recovery = '' WHERE id = ?1", [&user.id])?;
            Ok(Json(json!({})))
        })
        .await
}

// ---- API keys ----

async fn keys(State(app): State<App>, user: User) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            let mut q = tx.prepare(
                "SELECT id, name, can_write, created_at, last_used_at, expires_at FROM api_keys WHERE user_id = ?1 ORDER BY created_at DESC",
            )?;
            let rows = q
                .query_map([&user.id], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "write": r.get::<_, bool>(2)?,
                        "created_at": r.get::<_, i64>(3)?,
                        "last_used_at": r.get::<_, i64>(4)?,
                        "expires_at": r.get::<_, i64>(5)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(json!(rows)))
        })
        .await
}

#[derive(Deserialize)]
struct NewKey {
    name: String,
    #[serde(default)]
    write: bool,
    /// 0 never ends.
    #[serde(default)]
    days: i64,
}

async fn create_key(State(app): State<App>, user: User, Json(body): Json<NewKey>) -> ApiResult<Json<Value>> {
    let name = clean(&body.name, "Name", 80)?;
    app.db
        .run(move |tx| {
            let count: i64 = tx.query_row("SELECT COUNT(*) FROM api_keys WHERE user_id = ?1", [&user.id], |r| r.get(0))?;
            if count >= 50 {
                return Err(ApiError::conflict("Delete a key you no longer use first."));
            }
            let (id, key) = (Uuid::new_v4().to_string(), format!("{KEY_PREFIX}{}", random_code(40)));
            let expires = if body.days > 0 { now() + body.days.min(3650) * 24 * 3600 } else { 0 };
            tx.execute(
                "INSERT INTO api_keys (id, user_id, name, key_hash, can_write, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, user.id, name, digest(&key), body.write, now(), expires],
            )?;
            Ok(Json(json!({ "id": id, "key": key })))
        })
        .await
}

async fn delete_key(State(app): State<App>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.db
        .run(move |tx| {
            tx.query_row("SELECT 1 FROM api_keys WHERE id = ?1 AND user_id = ?2", [&id, &user.id], |_| Ok(()))
                .optional()?
                .ok_or_else(|| ApiError::not_found("Key not found."))?;
            tx.execute("DELETE FROM api_keys WHERE id = ?1", [&id])?;
            Ok(Json(json!({})))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_match_the_rfc() {
        // Test vectors of RFC 6238, cut to six digits.
        let secret = b"12345678901234567890";
        for (at, code) in [(59, "287082"), (1_111_111_109, "081804"), (20_000_000_000, "353130")] {
            assert_eq!(code_at(secret, at / STEP), code);
        }
        assert_eq!(from_base32("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"), secret);
    }
}
