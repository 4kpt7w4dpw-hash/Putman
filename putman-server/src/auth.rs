use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

use argon2::{
    password_hash::{
        rand_core::{OsRng, RngCore},
        PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
    },
    Argon2,
};
use axum::{
    extract::FromRequestParts,
    http::{header, request::Parts},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, OptionalExtension, Transaction};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    db::now,
    error::{ApiError, ApiResult},
    App,
};

/// A session ends after this long without use.
const SESSION_IDLE_SECS: i64 = 90 * 24 * 3600;
const MAX_FAILURES: usize = 10;
const FAILURE_WINDOW_SECS: i64 = 15 * 60;

/// Random secret for a session token or an invite code. No look-alike characters.
pub fn random_code(len: usize) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut bytes = vec![0u8; len];
    OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| ALPHABET[(b % 32) as usize] as char).collect()
}

/// Codes and tokens are random, so a plain digest is enough to store them.
pub fn digest(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

fn hash_password_now(password: &str) -> Result<String, argon2::password_hash::Error> {
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default().hash_password(password.as_bytes(), &salt)?.to_string())
}

/// Password hashing uses 19 MiB each time, so only a few run at once.
fn hashing_slots() -> &'static tokio::sync::Semaphore {
    static SLOTS: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    SLOTS.get_or_init(|| tokio::sync::Semaphore::new(4))
}

pub async fn hash_password(password: String) -> ApiResult<String> {
    let _slot = hashing_slots().acquire().await.map_err(ApiError::internal)?;
    tokio::task::spawn_blocking(move || hash_password_now(&password))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)
}

/// Pass `None` for an unknown account: it takes as long as a wrong password.
pub async fn verify_password(password: String, stored: Option<String>) -> ApiResult<bool> {
    static DUMMY: OnceLock<String> = OnceLock::new();
    let _slot = hashing_slots().acquire().await.map_err(ApiError::internal)?;
    tokio::task::spawn_blocking(move || {
        let known = stored.is_some();
        let hash = stored
            .unwrap_or_else(|| DUMMY.get_or_init(|| hash_password_now("unused").unwrap_or_default()).clone());
        let ok = PasswordHash::new(&hash)
            .is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok());
        known && ok
    })
    .await
    .map_err(ApiError::internal)
}

/// Counts failed attempts per key to slow down guessing.
#[derive(Default)]
pub struct Throttle(Mutex<HashMap<String, Vec<i64>>>);

impl Throttle {
    pub fn check(&self, key: &str) -> ApiResult<()> {
        let cutoff = now() - FAILURE_WINDOW_SECS;
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, times| {
            times.retain(|t| *t > cutoff);
            !times.is_empty()
        });
        if map.get(key).is_some_and(|times| times.len() >= MAX_FAILURES) {
            return Err(ApiError::too_many("Too many failed attempts. Wait 15 minutes and try again."));
        }
        Ok(())
    }
    pub fn fail(&self, key: &str) {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(key.to_string()).or_default().push(now());
    }
    pub fn clear(&self, key: &str) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(key);
    }
}

/// Creates a session and returns its token. Only the digest is stored.
pub fn create_session(tx: &Transaction, user_id: &str, device: &str) -> ApiResult<String> {
    let token = format!("putman_{}", random_code(40));
    let device: String = device.trim().chars().take(80).collect();
    tx.execute(
        "INSERT INTO sessions (id, user_id, token_hash, device, created_at, last_used_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![Uuid::new_v4().to_string(), user_id, digest(&token), device, now()],
    )?;
    Ok(token)
}

/// The signed-in account. Accepts `Bearer <token>`, or Basic with the token as password (git).
#[derive(Debug, Clone)]
pub struct User {
    pub id: String,
    pub email: String,
    pub name: String,
    pub session_id: String,
}

fn token_from(parts: &Parts) -> Option<String> {
    let value = parts.headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, rest) = value.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") {
        return Some(rest.trim().to_string());
    }
    if scheme.eq_ignore_ascii_case("basic") {
        let decoded = String::from_utf8(STANDARD.decode(rest.trim()).ok()?).ok()?;
        return Some(decoded.split_once(':')?.1.to_string());
    }
    None
}

pub const KEY_PREFIX: &str = "putman_key_";

fn is_read(parts: &Parts) -> bool {
    parts.method == axum::http::Method::GET || parts.uri.path().ends_with("/git-upload-pack")
}

/// Calls about the account itself. A leaked key must not be enough to take it over.
fn is_account_call(parts: &Parts) -> bool {
    let path = parts.uri.path();
    let path = path.strip_prefix("/api/v1").unwrap_or(path);
    path.starts_with("/me/")
        || (path == "/me" && !is_read(parts))
        || ["/sessions", "/keys", "/logout"].iter().any(|p| path.starts_with(p))
}

fn user_of_key(tx: &Transaction, key: &str, reads: bool, account: bool) -> ApiResult<User> {
    let (user, writes, _, used) = tx
        .query_row(
            "SELECT u.id, u.email, u.name, k.id, k.can_write, k.expires_at, k.last_used_at
             FROM api_keys k JOIN users u ON u.id = k.user_id WHERE k.key_hash = ?1",
            [digest(key)],
            |r| {
                let user = User { id: r.get(0)?, email: r.get(1)?, name: r.get(2)?, session_id: r.get(3)? };
                Ok((user, r.get::<_, bool>(4)?, r.get::<_, i64>(5)?, r.get::<_, i64>(6)?))
            },
        )
        .optional()?
        .filter(|k| k.2 == 0 || k.2 > now())
        .ok_or_else(|| ApiError::unauthorized("This API key is wrong, expired or was deleted."))?;
    if account {
        return Err(ApiError::forbidden("An API key cannot change the account. Sign in instead."));
    }
    if !reads && !writes {
        return Err(ApiError::forbidden("This API key can only read."));
    }
    if now() - used > 60 {
        tx.execute("UPDATE api_keys SET last_used_at = ?1 WHERE id = ?2", params![now(), user.session_id])?;
    }
    Ok(user)
}

impl FromRequestParts<App> for User {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, ApiError> {
        let token = token_from(parts).ok_or_else(|| ApiError::unauthorized("Sign in to continue."))?;
        if token.starts_with(KEY_PREFIX) {
            let (reads, account) = (is_read(parts), is_account_call(parts));
            return app.db.run(move |tx| user_of_key(tx, &token, reads, account)).await;
        }
        app.db
            .run(move |tx| {
                let found = tx
                    .query_row(
                        "SELECT u.id, u.email, u.name, s.id, s.last_used_at FROM sessions s
                         JOIN users u ON u.id = s.user_id WHERE s.token_hash = ?1",
                        [digest(&token)],
                        |r| {
                            let user = User {
                                id: r.get(0)?,
                                email: r.get(1)?,
                                name: r.get(2)?,
                                session_id: r.get(3)?,
                            };
                            Ok((user, r.get::<_, i64>(4)?))
                        },
                    )
                    .optional()?;
                let expired = || ApiError::unauthorized("Your session has ended. Sign in again.");
                let (user, last_used) = found.ok_or_else(expired)?;
                let idle = now() - last_used;
                if idle > SESSION_IDLE_SECS {
                    return Err(expired());
                }
                if idle > 60 {
                    tx.execute("UPDATE sessions SET last_used_at = ?1 WHERE id = ?2", params![now(), user.session_id])?;
                }
                Ok(user)
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn passwords_verify_only_when_right() {
        let hash = hash_password("correct horse".into()).await.unwrap();
        assert!(verify_password("correct horse".into(), Some(hash.clone())).await.unwrap());
        assert!(!verify_password("wrong".into(), Some(hash)).await.unwrap());
        assert!(!verify_password("unused".into(), None).await.unwrap());
    }

    #[test]
    fn throttle_blocks_after_repeated_failures() {
        let t = Throttle::default();
        for _ in 0..MAX_FAILURES {
            assert!(t.check("a").is_ok());
            t.fail("a");
        }
        assert!(t.check("a").is_err());
        assert!(t.check("b").is_ok());
        t.clear("a");
        assert!(t.check("a").is_ok());
    }
}
