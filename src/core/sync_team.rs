//! What people of a sync server do together: groups, keys, links, shared secrets, forks and pull
//! requests. The account itself is in `sync_server`.

use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};

use super::sync_server::{self as api, call, Member, Result, Role, ServerWorkspace};

async fn done(method: Method, path: String, body: Option<Value>) -> Result<()> {
    call::<Value>(method, &path, body).await.map(|_| ())
}

// ---- Security ----

#[derive(Deserialize)]
struct Me {
    #[serde(default)]
    two_factor: bool,
}

pub async fn two_factor_is_on() -> Result<bool> {
    call::<Me>(Method::GET, "/me", None).await.map(|m| m.two_factor)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TotpSetup {
    pub secret: String,
    pub uri: String,
}

pub async fn start_two_factor(password: &str) -> Result<TotpSetup> {
    call(Method::POST, "/me/2fa/start", Some(json!({ "password": password }))).await
}

#[derive(Deserialize)]
struct Recovery {
    recovery: Vec<String>,
}

/// Returns the recovery codes. They are not shown again.
pub async fn enable_two_factor(code: &str) -> Result<Vec<String>> {
    call::<Recovery>(Method::POST, "/me/2fa/enable", Some(json!({ "code": code }))).await.map(|r| r.recovery)
}

pub async fn disable_two_factor(password: &str, code: &str) -> Result<()> {
    done(Method::POST, "/me/2fa/disable".into(), Some(json!({ "password": password, "code": code }))).await
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ApiKey {
    pub id: String,
    pub name: String,
    pub write: bool,
    pub last_used_at: i64,
    pub expires_at: i64,
}

pub async fn keys() -> Result<Vec<ApiKey>> {
    call(Method::GET, "/keys", None).await
}

#[derive(Deserialize)]
struct NewKey {
    key: String,
}

/// Returns the key. It is not shown again.
pub async fn create_key(name: &str, write: bool, days: i64) -> Result<String> {
    call::<NewKey>(Method::POST, "/keys", Some(json!({ "name": name, "write": write, "days": days }))).await.map(|k| k.key)
}

pub async fn delete_key(id: &str) -> Result<()> {
    done(Method::DELETE, format!("/keys/{id}"), None).await
}

// ---- Groups ----

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub members: i64,
    /// Own groups only.
    #[serde(default)]
    pub lead: bool,
    /// Groups of a workspace only.
    #[serde(default)]
    pub role: Role,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GroupMember {
    pub id: String,
    pub name: String,
    pub email: String,
    pub lead: bool,
}

pub async fn groups() -> Result<Vec<Group>> {
    call(Method::GET, "/groups", None).await
}

pub async fn create_group(name: &str) -> Result<()> {
    done(Method::POST, "/groups".into(), Some(json!({ "name": name }))).await
}

pub async fn delete_group(id: &str) -> Result<()> {
    done(Method::DELETE, format!("/groups/{id}"), None).await
}

pub async fn group_members(id: &str) -> Result<Vec<GroupMember>> {
    call(Method::GET, &format!("/groups/{id}"), None).await
}

pub async fn add_to_group(id: &str, email: &str) -> Result<()> {
    done(Method::POST, format!("/groups/{id}/members"), Some(json!({ "email": email }))).await
}

pub async fn set_group_lead(id: &str, user: &str, lead: bool) -> Result<()> {
    done(Method::PUT, format!("/groups/{id}/members/{user}"), Some(json!({ "lead": lead }))).await
}

pub async fn remove_from_group(id: &str, user: &str) -> Result<()> {
    done(Method::DELETE, format!("/groups/{id}/members/{user}"), None).await
}

pub async fn workspace_groups(ws: &str) -> Result<Vec<Group>> {
    call(Method::GET, &format!("/workspaces/{ws}/groups"), None).await
}

/// `None` takes the access away.
pub async fn set_workspace_group(ws: &str, group: &str, role: Option<Role>) -> Result<()> {
    let path = format!("/workspaces/{ws}/groups/{group}");
    match role {
        Some(role) => done(Method::PUT, path, Some(json!({ "role": role }))).await,
        None => done(Method::DELETE, path, None).await,
    }
}

// ---- Private network ----

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct NetworkEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    /// `None` when the person has no access yet.
    pub role: Option<Role>,
    pub asked: bool,
    pub owners: String,
    pub groups: Vec<String>,
}

pub async fn network() -> Result<Vec<NetworkEntry>> {
    call(Method::GET, "/network", None).await
}

pub async fn ask_access(ws: &str, note: &str) -> Result<()> {
    done(Method::POST, format!("/workspaces/{ws}/access"), Some(json!({ "note": note }))).await
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AccessRequest {
    pub id: String,
    pub name: String,
    pub email: String,
    pub note: String,
}

pub async fn access_requests(ws: &str) -> Result<Vec<AccessRequest>> {
    call(Method::GET, &format!("/workspaces/{ws}/access"), None).await
}

/// `None` declines.
pub async fn answer_access(ws: &str, user: &str, role: Option<Role>) -> Result<()> {
    done(Method::PUT, format!("/workspaces/{ws}/access/{user}"), Some(json!({ "role": role }))).await
}

// ---- Usage ----

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WorkspaceUsage {
    pub id: String,
    pub name: String,
    pub members: i64,
    pub syncs: i64,
    pub links: i64,
    pub views: i64,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Usage {
    pub workspaces: Vec<WorkspaceUsage>,
    pub max_push_bytes: u64,
}

pub async fn usage() -> Result<Usage> {
    call(Method::GET, "/usage", None).await
}

// ---- Links ----

/// Content behind a link.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkContent {
    pub title: String,
    pub content_type: &'static str,
    pub content: String,
    /// 0 never ends.
    pub days: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Link {
    pub id: String,
    pub path: String,
    pub kind: String,
    pub source: String,
    pub title: String,
    pub user: String,
    pub updated_at: i64,
    pub expires_at: i64,
    pub views: i64,
}

impl Link {
    pub fn url(&self) -> String {
        api::account().map(|a| format!("{}{}", a.url, self.path)).unwrap_or_default()
    }
}

/// Links of a workspace, or the personal ones.
pub async fn links(ws: &str) -> Result<Vec<Link>> {
    call(Method::GET, &format!("/shares?workspace={ws}"), None).await
}

#[derive(Deserialize)]
struct NewLink {
    path: String,
}

/// Returns the address.
pub async fn create_link(ws: &str, kind: &str, source: &str, c: &LinkContent) -> Result<String> {
    let body = json!({
        "workspace": ws, "kind": kind, "source": source,
        "title": c.title, "content_type": c.content_type, "content": c.content, "days": c.days,
    });
    let made: NewLink = call(Method::POST, "/shares", Some(body)).await?;
    let base = api::account().map(|a| a.url).unwrap_or_default();
    Ok(format!("{base}{}", made.path))
}

pub async fn update_link(id: &str, c: &LinkContent) -> Result<()> {
    let body = json!({ "title": c.title, "content_type": c.content_type, "content": c.content, "days": c.days });
    done(Method::PUT, format!("/shares/{id}"), Some(body)).await
}

pub async fn delete_link(id: &str) -> Result<()> {
    done(Method::DELETE, format!("/shares/{id}"), None).await
}

// ---- Shared vault ----

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SecretPerson {
    pub id: String,
    pub name: String,
    pub status: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SharedSecret {
    pub id: String,
    pub name: String,
    pub note: String,
    pub owner: String,
    /// "granted", "pending", "denied" or empty.
    pub status: String,
    /// The person decides who gets it.
    pub manages: bool,
    pub people: Vec<SecretPerson>,
}

pub async fn secrets(ws: &str) -> Result<Vec<SharedSecret>> {
    call(Method::GET, &format!("/workspaces/{ws}/secrets"), None).await
}

pub async fn add_secret(ws: &str, name: &str, note: &str, value: &str) -> Result<()> {
    done(Method::POST, format!("/workspaces/{ws}/secrets"), Some(json!({ "name": name, "note": note, "value": value }))).await
}

/// `None` keeps the value.
pub async fn update_secret(id: &str, name: &str, note: &str, value: Option<&str>) -> Result<()> {
    done(Method::PUT, format!("/secrets/{id}"), Some(json!({ "name": name, "note": note, "value": value }))).await
}

pub async fn delete_secret(id: &str) -> Result<()> {
    done(Method::DELETE, format!("/secrets/{id}"), None).await
}

#[derive(Deserialize)]
struct SecretValue {
    value: String,
}

pub async fn secret_value(id: &str) -> Result<String> {
    call::<SecretValue>(Method::GET, &format!("/secrets/{id}/value"), None).await.map(|v| v.value)
}

pub async fn ask_secret(id: &str, reason: &str) -> Result<()> {
    done(Method::POST, format!("/secrets/{id}/ask"), Some(json!({ "reason": reason }))).await
}

pub async fn answer_secret(id: &str, user: &str, allow: bool) -> Result<()> {
    done(Method::PUT, format!("/secrets/{id}/access/{user}"), Some(json!({ "allow": allow }))).await
}

// ---- Forks and pull requests ----

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Named {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Changes {
    pub patch: String,
    /// The patch was too long and is incomplete.
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Comparison {
    pub source: Named,
    pub ahead: u64,
    pub behind: u64,
    #[serde(flatten)]
    pub changes: Changes,
}

pub async fn fork(ws: &str, name: &str) -> Result<ServerWorkspace> {
    let made: ServerWorkspace = call(Method::POST, &format!("/workspaces/{ws}/fork"), Some(json!({ "name": name }))).await?;
    api::workspaces().await?;
    Ok(made)
}

pub async fn compare(fork: &str) -> Result<Comparison> {
    call(Method::GET, &format!("/workspaces/{fork}/compare"), None).await
}

/// `prefer` is "ask", "ours" or "theirs".
pub async fn update_fork(fork: &str, prefer: &str) -> Result<()> {
    done(Method::POST, format!("/workspaces/{fork}/update"), Some(json!({ "prefer": prefer }))).await
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PullNote {
    pub id: i64,
    pub user: String,
    pub path: String,
    pub text: String,
    /// "", "approved" or "changes".
    pub verdict: String,
    pub at: i64,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Pull {
    pub id: String,
    pub title: String,
    pub description: String,
    /// "open", "merged" or "closed".
    pub status: String,
    pub created_at: i64,
    pub author: String,
    pub author_id: String,
    pub source: String,
    pub workspace: Named,
    pub notes_count: i64,
    pub reviewers: Vec<String>,
    /// Only when one pull request is read.
    #[serde(default)]
    pub notes: Vec<PullNote>,
    #[serde(default)]
    pub changes: Changes,
}

pub async fn pulls(ws: &str) -> Result<Vec<Pull>> {
    call(Method::GET, &format!("/workspaces/{ws}/pulls"), None).await
}

pub async fn pull(id: &str) -> Result<Pull> {
    call(Method::GET, &format!("/pulls/{id}"), None).await
}

/// People who may review in a workspace.
pub async fn reviewers_of(ws: &str) -> Result<Vec<Member>> {
    api::members(ws).await
}

pub async fn open_pull(target: &str, fork: &str, title: &str, description: &str, reviewers: &[String]) -> Result<String> {
    let body = json!({ "source": fork, "title": title, "description": description, "reviewers": reviewers });
    #[derive(Deserialize)]
    struct Made {
        id: String,
    }
    call::<Made>(Method::POST, &format!("/workspaces/{target}/pulls"), Some(body)).await.map(|m| m.id)
}

pub async fn edit_pull(p: &Pull, status: &str) -> Result<()> {
    let body = json!({ "title": p.title, "description": p.description, "status": status });
    done(Method::PATCH, format!("/pulls/{}", p.id), Some(body)).await
}

pub async fn set_reviewers(id: &str, reviewers: &[String]) -> Result<()> {
    done(Method::PUT, format!("/pulls/{id}/reviewers"), Some(json!({ "reviewers": reviewers }))).await
}

pub async fn add_note(id: &str, path: &str, text: &str, verdict: &str) -> Result<()> {
    done(Method::POST, format!("/pulls/{id}/notes"), Some(json!({ "path": path, "text": text, "verdict": verdict }))).await
}

pub async fn merge_pull(id: &str, prefer: &str) -> Result<()> {
    done(Method::POST, format!("/pulls/{id}/merge"), Some(json!({ "prefer": prefer }))).await
}

// ---- Notifications ----

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ServerNotice {
    /// "review", "pull_note", "access" or "secret".
    pub kind: String,
    pub id: String,
    pub title: String,
    pub user: String,
    pub workspace: String,
    pub at: i64,
}

pub async fn notifications() -> Result<Vec<ServerNotice>> {
    call(Method::GET, "/notifications", None).await
}
