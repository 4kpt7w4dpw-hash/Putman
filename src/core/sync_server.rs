//! Client for a self-hosted `putman-server`: the signed-in account and its HTTP API.
//!
//! The account is per computer, not per storage folder. It lives in `server.json` next to the
//! default data. The token goes to the OS keychain when there is one, else into that file, which
//! only the user can read. Workspace data itself travels over git (see `cloud_sync::server`).

use std::{
    path::PathBuf,
    process::Command,
    sync::{Mutex, MutexGuard},
    time::Duration,
};

use base64::{engine::general_purpose::STANDARD, Engine};
use reqwest::{Method, StatusCode};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};

use crate::secrets::{open_default_store, os_keychain_available, service_name};
use crate::storage::JsonStore;

const KEYCHAIN_ID: &str = "sync-server";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    #[default]
    Viewer,
    Editor,
    Owner,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Viewer, Role::Editor, Role::Owner];
    pub fn label(self) -> &'static str {
        match self {
            Self::Viewer => "Viewer",
            Self::Editor => "Editor",
            Self::Owner => "Owner",
        }
    }
    pub fn from_label(label: &str) -> Self {
        Self::ALL.into_iter().find(|r| r.label() == label).unwrap_or_default()
    }
    pub fn can_edit(self) -> bool {
        self != Self::Viewer
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ServerWorkspace {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Latest commit on the server, empty before the first sync.
    #[serde(default)]
    pub head: String,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub role: Role,
    #[serde(default)]
    pub members: i64,
    pub git_path: String,
    /// Everyone with an account sees that it exists.
    #[serde(default)]
    pub listed: bool,
    /// Workspace this one was copied from, or empty.
    #[serde(default)]
    pub forked_from: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub email: String,
    pub role: Role,
    /// Added by name, not only through a group.
    #[serde(default = "yes")]
    pub direct: bool,
    /// Groups that give access.
    #[serde(default)]
    pub groups: String,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Invite {
    pub id: String,
    pub role: Role,
    pub email: String,
    pub expires_at: i64,
    /// Only present right after the invite is created.
    #[serde(default)]
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ServerEvent {
    pub id: i64,
    pub user: String,
    pub kind: String,
    pub detail: String,
    pub at: i64,
}

impl ServerEvent {
    pub fn sentence(&self) -> String {
        let (who, what) = (&self.user, &self.detail);
        match self.kind.as_str() {
            "workspace.created" => format!("{who} created the workspace"),
            "workspace.updated" => format!("{who} changed the workspace details"),
            "workspace.synced" => format!("{who} synced changes ({what})"),
            "member.joined" => format!("{who} joined as {what}"),
            "member.left" => format!("{who} left the workspace"),
            "member.removed" => format!("{who} removed {what}"),
            "member.role" => format!("{who} changed a role: {what}"),
            "invite.created" => format!("{who} created an invite for the {what} role"),
            "invite.revoked" => format!("{who} revoked an invite"),
            "group.role" => format!("{who} gave a group access ({what})"),
            "group.removed" => format!("{who} removed the group {what}"),
            "workspace.forked" => format!("{who} created this fork"),
            "link.created" => format!("{who} shared “{what}” with a link"),
            "link.updated" => format!("{who} updated the link to “{what}”"),
            "link.revoked" => format!("{who} removed the link to “{what}”"),
            "secret.created" => format!("{who} added the secret {what}"),
            "secret.updated" => format!("{who} changed the secret {what}"),
            "secret.deleted" => format!("{who} deleted the secret {what}"),
            "secret.read" => format!("{who} opened the secret {what}"),
            "secret.asked" => format!("{who} asked for the secret {what}"),
            "secret.granted" => format!("{who} allowed the secret {what}"),
            "secret.denied" => format!("{who} refused the secret {what}"),
            "pull.opened" => format!("{who} opened the pull request “{what}”"),
            "pull.merged" => format!("{who} merged “{what}”"),
            "pull.closed" => format!("{who} closed “{what}”"),
            "pull.reopened" => format!("{who} reopened “{what}”"),
            "pull.approved" => format!("{who} approved “{what}”"),
            "pull.changes" => format!("{who} asked for changes in “{what}”"),
            "pull.commented" => format!("{who} commented on “{what}”"),
            other => format!("{who}: {other} {what}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ServerSession {
    pub id: String,
    pub device: String,
    pub last_used_at: i64,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Account {
    /// Server address without a trailing slash.
    pub url: String,
    pub id: String,
    pub email: String,
    pub name: String,
    /// Last known list, so names show while offline.
    #[serde(default)]
    pub workspaces: Vec<ServerWorkspace>,
}

impl Account {
    pub fn remote_url(&self, ws: &ServerWorkspace) -> String {
        format!("{}{}", self.url, ws.git_path)
    }
    pub fn workspace_for(&self, remote: &str) -> Option<&ServerWorkspace> {
        self.workspaces.iter().find(|w| self.remote_url(w) == remote.trim())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerError {
    /// The server could not be reached.
    Offline(String),
    /// The session ended.
    SignedOut,
    /// Not a member, or the workspace is gone.
    NotFound(String),
    /// The password was right, a code is missing or wrong.
    NeedsCode(String),
    Refused(String),
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SignedOut => f.write_str("Your session has ended. Sign in again."),
            Self::Offline(m) | Self::NotFound(m) | Self::NeedsCode(m) | Self::Refused(m) => f.write_str(m),
        }
    }
}

pub type Result<T> = std::result::Result<T, ServerError>;

// ---- Saved account ----

#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    account: Option<Account>,
    /// Empty when the token is in the OS keychain.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    token: String,
}

/// `None` until first read from disk.
static SAVED: Mutex<Option<Saved>> = Mutex::new(None);

fn file_path() -> PathBuf {
    JsonStore::base_data_root().join("server.json")
}

fn use_keychain() -> bool {
    os_keychain_available()
}

fn load_saved() -> Saved {
    // Unit tests must not read the real account of whoever runs them.
    if cfg!(test) {
        return Saved::default();
    }
    let mut saved: Saved = std::fs::read_to_string(file_path())
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    if let Some(account) = saved.account.as_ref().filter(|_| saved.token.is_empty()) {
        if use_keychain() {
            saved.token = open_default_store()
                .get(&service_name(KEYCHAIN_ID), &account.url)
                .unwrap_or_default();
        }
    }
    saved
}

fn saved() -> MutexGuard<'static, Option<Saved>> {
    let mut guard = SAVED.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = Some(load_saved());
    }
    guard
}

fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(&tmp)?.write_all(text.as_bytes())?;
    std::fs::rename(tmp, path)
}

fn store(next: Saved) {
    let mut on_disk = next.clone();
    if let Some(account) = next.account.as_ref().filter(|_| use_keychain()) {
        if open_default_store().set(&service_name(KEYCHAIN_ID), &account.url, &next.token).is_ok() {
            on_disk.token.clear();
        }
    }
    write_saved(&on_disk);
    *saved() = Some(next);
}

fn write_saved(on_disk: &Saved) {
    let text = serde_json::to_string_pretty(on_disk).unwrap_or_default();
    if let Err(e) = write_private(&file_path(), &text) {
        eprintln!("cannot save the sync account: {e}");
    }
}

pub fn account() -> Option<Account> {
    saved().as_ref().and_then(|s| s.account.clone())
}

/// Updates details that are not secret, such as the workspace list.
fn update_account(change: impl FnOnce(&mut Account)) {
    let mut guard = saved();
    let Some(current) = guard.as_mut() else { return };
    let Some(account) = current.account.as_mut() else { return };
    let before = account.clone();
    change(account);
    if *account == before {
        return;
    }
    let mut on_disk = current.clone();
    if use_keychain() {
        on_disk.token.clear();
    }
    write_saved(&on_disk);
}

fn forget() {
    if let Some(account) = account() {
        if use_keychain() {
            let _ = open_default_store().delete(&service_name(KEYCHAIN_ID), &account.url);
        }
    }
    let _ = std::fs::remove_file(file_path());
    *saved() = Some(Saved::default());
}

/// Workspace name for a server remote.
pub fn title_for(remote: &str) -> Option<String> {
    account()?.workspace_for(remote).map(|w| w.name.clone())
}

/// Lets `git` reach the sync server. The settings apply to that address only and are passed in
/// the environment, so the token shows up neither in the arguments nor in the clone.
pub fn authorize_git(cmd: &mut Command) {
    let guard = saved();
    let Some(Saved { account: Some(account), token }) = guard.as_ref() else { return };
    if token.is_empty() {
        return;
    }
    let basic = STANDARD.encode(format!("putman:{token}"));
    let url = &account.url;
    let config = [
        (format!("http.{url}/.extraHeader"), format!("Authorization: Basic {basic}")),
        (format!("http.{url}/.followRedirects"), "false".to_string()),
        // An empty helper keeps git from asking the user's own credential helpers.
        (format!("credential.{url}/.helper"), String::new()),
    ];
    cmd.env("GIT_CONFIG_COUNT", config.len().to_string());
    for (i, (key, value)) in config.into_iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{i}"), key);
        cmd.env(format!("GIT_CONFIG_VALUE_{i}"), value);
    }
}

// ---- HTTP API ----

/// Private addresses may use plain HTTP. Anywhere else the password must travel over HTTPS.
fn is_private_host(host: &url::Host<&str>) -> bool {
    match host {
        url::Host::Domain(d) => *d == "localhost" || d.ends_with(".localhost") || d.ends_with(".local"),
        url::Host::Ipv4(ip) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        url::Host::Ipv6(ip) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00,
    }
}

/// Cleans up what the user typed as the server address.
pub fn normalize_server_url(input: &str) -> std::result::Result<String, String> {
    let raw = input.trim().trim_end_matches('/');
    if raw.is_empty() {
        return Err("Enter the server address.".into());
    }
    let with_scheme = if raw.contains("://") { raw.to_string() } else { format!("https://{raw}") };
    let url = url::Url::parse(&with_scheme).map_err(|_| "The server address is not valid.".to_string())?;
    let host = url.host().ok_or("The server address is not valid.")?;
    match url.scheme() {
        "https" => {}
        "http" if is_private_host(&host) => {}
        "http" => return Err("Use https:// for a server outside your own network.".into()),
        _ => return Err("The server address must start with https://".into()),
    }
    if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
        return Err("Enter only the server address, for example https://sync.example.com".into());
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

fn http() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| ServerError::Refused(e.to_string()))
}

async fn send<T: DeserializeOwned>(
    base: &str,
    token: Option<&str>,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Result<T> {
    let mut req = http()?.request(method, format!("{base}/api/v1{path}"));
    if let Some(token) = token {
        req = req.bearer_auth(token);
    }
    if let Some(body) = body {
        req = req.json(&body);
    }
    let offline = |_| ServerError::Offline(format!("Cannot reach {base}. Check the address and your connection."));
    let res = req.send().await.map_err(offline)?;
    let status = res.status();
    let text = res.text().await.map_err(offline)?;
    if status.is_success() {
        return serde_json::from_str(&text)
            .map_err(|_| ServerError::Refused(format!("{base} is not a PutMan server.")));
    }
    let reply: Value = serde_json::from_str(&text).unwrap_or_default();
    let part = |at: &str| reply.pointer(at).and_then(Value::as_str).map(str::to_string);
    let message = part("/error/message");
    if part("/error/code").as_deref() == Some("code_required") {
        return Err(ServerError::NeedsCode(message.unwrap_or_default()));
    }
    Err(match (status, message) {
        (StatusCode::UNAUTHORIZED, _) if token.is_some() => ServerError::SignedOut,
        (StatusCode::NOT_FOUND, Some(m)) => ServerError::NotFound(m),
        (_, Some(m)) => ServerError::Refused(m),
        (s, None) if s.is_server_error() => ServerError::Offline(format!("{base} is not answering ({s}).")),
        (s, None) => ServerError::Refused(format!("{base} is not a PutMan server ({s}).")),
    })
}

pub(super) async fn call<T: DeserializeOwned>(method: Method, path: &str, body: Option<Value>) -> Result<T> {
    let (url, token) = {
        let guard = saved();
        match guard.as_ref() {
            Some(Saved { account: Some(a), token }) if !token.is_empty() => (a.url.clone(), token.clone()),
            _ => return Err(ServerError::SignedOut),
        }
    };
    send(&url, Some(&token), method, path, body).await
}

#[derive(Deserialize)]
struct SignedIn {
    token: String,
    user: SignedInUser,
}

#[derive(Deserialize)]
struct SignedInUser {
    id: String,
    email: String,
    name: String,
}

fn device_name() -> String {
    let os = match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    format!("PutMan on {os}")
}

async fn start_session(url: String, path: &str, body: Value) -> Result<Account> {
    let res: SignedIn = send(&url, None, Method::POST, path, Some(body)).await?;
    let account = Account {
        url,
        id: res.user.id,
        email: res.user.email,
        name: res.user.name,
        workspaces: Vec::new(),
    };
    store(Saved { account: Some(account), token: res.token });
    workspaces().await?;
    account_or_signed_out()
}

fn account_or_signed_out() -> Result<Account> {
    account().ok_or(ServerError::SignedOut)
}

/// `code` is only needed when the account uses two-step sign-in.
pub async fn sign_in(url: &str, email: &str, password: &str, code: &str) -> Result<Account> {
    let url = normalize_server_url(url).map_err(ServerError::Refused)?;
    let body = json!({ "email": email, "password": password, "code": code, "device": device_name() });
    start_session(url, "/login", body).await
}

pub async fn register(url: &str, name: &str, email: &str, password: &str, code: &str) -> Result<Account> {
    let url = normalize_server_url(url).map_err(ServerError::Refused)?;
    let body = json!({
        "email": email, "name": name, "password": password, "code": code, "device": device_name(),
    });
    start_session(url, "/register", body).await
}

/// Always signs out on this computer, even when the server cannot be reached.
pub async fn sign_out() {
    let _ = call::<Value>(Method::POST, "/logout", None).await;
    forget();
}

pub async fn change_password(current: &str, new: &str) -> Result<()> {
    let body = json!({ "current": current, "new": new });
    call::<Value>(Method::POST, "/me/password", Some(body)).await.map(|_| ())
}

pub async fn sessions() -> Result<Vec<ServerSession>> {
    call(Method::GET, "/sessions", None).await
}

pub async fn end_session(id: &str) -> Result<()> {
    call::<Value>(Method::DELETE, &format!("/sessions/{id}"), None).await.map(|_| ())
}

/// Fetches the workspace list and remembers it.
pub async fn workspaces() -> Result<Vec<ServerWorkspace>> {
    let list: Vec<ServerWorkspace> = call(Method::GET, "/workspaces", None).await?;
    update_account(|a| a.workspaces = list.clone());
    Ok(list)
}

fn remember(ws: &ServerWorkspace) {
    update_account(|a| match a.workspaces.iter_mut().find(|w| w.id == ws.id) {
        Some(slot) => *slot = ws.clone(),
        None => a.workspaces.insert(0, ws.clone()),
    });
}

pub async fn workspace(id: &str) -> Result<ServerWorkspace> {
    let ws = call(Method::GET, &format!("/workspaces/{id}"), None).await?;
    remember(&ws);
    Ok(ws)
}

pub async fn create_workspace(name: &str, description: &str) -> Result<ServerWorkspace> {
    let body = json!({ "name": name, "description": description });
    let ws = call(Method::POST, "/workspaces", Some(body)).await?;
    remember(&ws);
    Ok(ws)
}

pub async fn update_workspace(id: &str, name: &str, description: &str, listed: bool) -> Result<ServerWorkspace> {
    let body = json!({ "name": name, "description": description, "listed": listed });
    let ws = call(Method::PATCH, &format!("/workspaces/{id}"), Some(body)).await?;
    remember(&ws);
    Ok(ws)
}

pub async fn delete_workspace(id: &str) -> Result<()> {
    call::<Value>(Method::DELETE, &format!("/workspaces/{id}"), None).await?;
    workspaces().await.map(|_| ())
}

pub async fn accept_invite(code: &str) -> Result<ServerWorkspace> {
    let ws = call(Method::POST, "/invites/accept", Some(json!({ "code": code }))).await?;
    remember(&ws);
    Ok(ws)
}

pub async fn members(ws: &str) -> Result<Vec<Member>> {
    call(Method::GET, &format!("/workspaces/{ws}/members"), None).await
}

pub async fn set_role(ws: &str, user: &str, role: Role) -> Result<()> {
    let path = format!("/workspaces/{ws}/members/{user}");
    call::<Value>(Method::PATCH, &path, Some(json!({ "role": role }))).await.map(|_| ())
}

pub async fn remove_member(ws: &str, user: &str) -> Result<()> {
    call::<Value>(Method::DELETE, &format!("/workspaces/{ws}/members/{user}"), None).await.map(|_| ())
}

pub async fn invites(ws: &str) -> Result<Vec<Invite>> {
    call(Method::GET, &format!("/workspaces/{ws}/invites"), None).await
}

pub async fn create_invite(ws: &str, role: Role, email: &str) -> Result<Invite> {
    let body = json!({ "role": role, "email": email });
    call(Method::POST, &format!("/workspaces/{ws}/invites"), Some(body)).await
}

pub async fn revoke_invite(ws: &str, id: &str) -> Result<()> {
    call::<Value>(Method::DELETE, &format!("/workspaces/{ws}/invites/{id}"), None).await.map(|_| ())
}

pub async fn events(ws: &str) -> Result<Vec<ServerEvent>> {
    call(Method::GET, &format!("/workspaces/{ws}/events"), None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_url_is_cleaned_and_plain_http_stays_private() {
        let ok = |s: &str| normalize_server_url(s).unwrap();
        assert_eq!(ok(" sync.example.com/ "), "https://sync.example.com");
        assert_eq!(ok("https://example.com/putman/"), "https://example.com/putman");
        assert_eq!(ok("http://localhost:8787"), "http://localhost:8787");
        assert_eq!(ok("http://192.168.1.20:8787/"), "http://192.168.1.20:8787");
        assert_eq!(ok("http://[::1]:8787"), "http://[::1]:8787");
        for bad in ["", "http://example.com", "http://8.8.8.8", "ftp://a.com", "https://u:p@a.com", "https://a.com?x=1"] {
            assert!(normalize_server_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn workspace_is_found_by_its_remote() {
        let ws = ServerWorkspace { id: "1".into(), name: "Team".into(), git_path: "/git/1.git".into(), ..Default::default() };
        let account = Account { url: "https://s.example.com".into(), workspaces: vec![ws], ..Default::default() };
        assert_eq!(account.workspace_for("https://s.example.com/git/1.git").unwrap().name, "Team");
        assert!(account.workspace_for("https://other.example.com/git/1.git").is_none());
    }
}
