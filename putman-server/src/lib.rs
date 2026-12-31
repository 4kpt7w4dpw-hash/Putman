//! Self-hosted sync server for the PutMan API client.

mod api;
mod auth;
mod db;
mod error;
mod git_http;
mod groups;
mod pulls;
mod security;
mod sharing;
mod vault;

use std::{path::PathBuf, sync::Arc};

use axum::{
    http::{header, HeaderValue},
    middleware::map_response,
    response::Response,
    routing::{any, get},
    Json, Router,
};
use serde_json::json;

pub use auth::random_code;
pub use security::code_now;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signup {
    /// Only people with an invite code can create an account.
    Invite,
    Open,
}

pub struct Config {
    pub data_dir: PathBuf,
    pub signup: Signup,
    /// Needed to create the first account.
    pub setup_code: String,
    pub max_push_bytes: u64,
}

pub struct AppState {
    db: db::Db,
    data_dir: PathBuf,
    signup: Signup,
    setup_code: String,
    max_push_bytes: u64,
    logins: auth::Throttle,
    /// Encrypts the shared vault in the database.
    secret_key: [u8; 32],
}

pub type App = Arc<AppState>;

pub fn open(config: Config) -> Result<App, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(config.data_dir.join("repos"))?;
    let data_dir = config.data_dir.canonicalize()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let key_dir = data_dir.clone();
    Ok(Arc::new(AppState {
        db: db::Db::open(&data_dir.join("putman.db"))?,
        data_dir,
        signup: config.signup,
        setup_code: config.setup_code,
        max_push_bytes: config.max_push_bytes,
        logins: auth::Throttle::default(),
        secret_key: vault::load_key(&key_dir)?,
    }))
}

pub fn router(app: App) -> Router {
    let info = || async { Json(json!({ "name": "putman-server", "version": env!("CARGO_PKG_VERSION") })) };
    Router::new()
        .route("/", get(info))
        .route("/healthz", get(healthz))
        .nest("/api/v1", api::router())
        .route("/s/{token}", get(sharing::open_link))
        .route("/git/{repo}/{*rest}", any(git_http::handle))
        .layer(map_response(no_store))
        .with_state(app)
}

async fn healthz(axum::extract::State(app): axum::extract::State<App>) -> error::ApiResult<&'static str> {
    app.db.run(|tx| Ok(tx.query_row("SELECT 1", [], |_| Ok(()))?)).await?;
    Ok("ok")
}

/// Replies hold private data and tokens, so no proxy may keep them.
async fn no_store(mut res: Response) -> Response {
    let headers = res.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    res
}

pub async fn has_accounts(app: &App) -> bool {
    app.db
        .run(|tx| Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM users)", [], |r| r.get(0))?))
        .await
        .unwrap_or(false)
}

/// Sets a new random password, turns two-step sign-in off and ends all sessions. `None` when the account does not exist.
pub async fn reset_password(app: &App, email: &str) -> Result<Option<String>, String> {
    let password = random_code(20);
    let hash = auth::hash_password(password.clone()).await.map_err(|e| e.message)?;
    let email = email.trim().to_lowercase();
    let found = app
        .db
        .run(move |tx| {
            let n = tx.execute("UPDATE users SET password_hash = ?1, totp_on = 0, totp_secret = '', recovery = '' WHERE email = ?2", [&hash, &email])?;
            tx.execute("DELETE FROM sessions WHERE user_id IN (SELECT id FROM users WHERE email = ?1)", [&email])?;
            Ok(n > 0)
        })
        .await
        .map_err(|e| e.message)?;
    Ok(found.then_some(password))
}
