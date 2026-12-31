//! Runs the real server and talks to it over HTTP and with the real `git` client.

use std::{path::{Path, PathBuf}, process::Command};

use base64::{engine::general_purpose::STANDARD, Engine};
use putman_server::{open, router, Config, Signup};
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Server {
    base: String,
    dir: Dir,
    app: putman_server::App,
}

async fn start(signup: Signup, max_push_bytes: u64) -> Server {
    let dir = Dir(std::env::temp_dir().join(format!("putman-server-test-{}", uuid::Uuid::new_v4())));
    let app = open(Config {
        data_dir: dir.0.join("data"),
        signup,
        setup_code: "SETUP".into(),
        max_push_bytes,
    })
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let service = router(app.clone());
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    Server { base, dir, app }
}

impl Server {
    async fn call(&self, method: Method, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        let mut req = reqwest::Client::new().request(method, format!("{}/api/v1{path}", self.base));
        if !token.is_empty() {
            req = req.bearer_auth(token);
        }
        if !body.is_null() {
            req = req.json(&body);
        }
        let res = req.send().await.unwrap();
        (res.status(), res.json().await.unwrap_or(Value::Null))
    }

    async fn ok(&self, method: Method, path: &str, token: &str, body: Value) -> Value {
        let (status, value) = self.call(method, path, token, body).await;
        assert_eq!(status, StatusCode::OK, "{path}: {value}");
        value
    }

    async fn register(&self, email: &str, code: &str) -> (StatusCode, Value) {
        let body = json!({ "email": email, "name": email.split('@').next(), "password": "long enough pw", "code": code });
        self.call(Method::POST, "/register", "", body).await
    }

    async fn account(&self, email: &str, code: &str) -> String {
        let (status, value) = self.register(email, code).await;
        assert_eq!(status, StatusCode::OK, "{value}");
        value["token"].as_str().unwrap().to_string()
    }

    async fn workspace(&self, token: &str) -> String {
        let w = self.ok(Method::POST, "/workspaces", token, json!({ "name": "Team API" })).await;
        w["id"].as_str().unwrap().to_string()
    }

    async fn invite(&self, token: &str, ws: &str, role: &str) -> String {
        let path = format!("/workspaces/{ws}/invites");
        let v = self.ok(Method::POST, &path, token, json!({ "role": role })).await;
        v["code"].as_str().unwrap().to_string()
    }

    /// Runs git with the token sent the way PutMan sends it. Returns success and all output.
    async fn git(&self, token: &str, cwd: &Path, args: &[&str]) -> (bool, String) {
        let auth = format!("Authorization: Basic {}", STANDARD.encode(format!("putman:{token}")));
        let mut cmd = Command::new("git");
        cmd.args(args)
            .current_dir(cwd)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .envs([("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@example.com")])
            .envs([("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@example.com")])
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", format!("http.{}/.extraHeader", self.base))
            .env("GIT_CONFIG_VALUE_0", auth);
        let out = tokio::task::spawn_blocking(move || cmd.output().unwrap()).await.unwrap();
        let text = [out.stdout, out.stderr].concat();
        (out.status.success(), String::from_utf8_lossy(&text).into_owned())
    }

    async fn clone(&self, token: &str, ws: &str, name: &str) -> PathBuf {
        let url = format!("{}/git/{ws}.git", self.base);
        let (ok, out) = self.git(token, &self.dir.0, &["clone", "--quiet", &url, name]).await;
        assert!(ok, "{out}");
        self.dir.0.join(name)
    }

    async fn commit(&self, repo: &Path, file: &str, bytes: &[u8]) {
        std::fs::write(repo.join(file), bytes).unwrap();
        assert!(self.git("", repo, &["add", "-A"]).await.0);
        let (ok, out) = self.git("", repo, &["commit", "--quiet", "-m", file]).await;
        assert!(ok, "{out}");
    }
}

/// Bytes that do not compress, so the pack is as large as the file.
fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let step = |_| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 32) as u8
    };
    (0..len).map(step).collect()
}

const BIG: u64 = 64 * 1024 * 1024;
const PUSH: &[&str] = &["push", "--quiet", "origin", "HEAD"];

#[tokio::test]
async fn first_account_needs_setup_code_and_later_ones_an_invite() {
    let s = start(Signup::Invite, BIG).await;
    assert_eq!(s.register("a@example.com", "").await.0, StatusCode::FORBIDDEN);
    assert_eq!(s.register("a@example.com", "WRONG").await.0, StatusCode::FORBIDDEN);
    let owner = s.account("a@example.com", "SETUP").await;
    // The setup code works once.
    assert_eq!(s.register("b@example.com", "SETUP").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(s.register("b@example.com", "").await.0, StatusCode::FORBIDDEN);

    let ws = s.workspace(&owner).await;
    let code = s.invite(&owner, &ws, "editor").await;
    let editor = s.account("b@example.com", &code.to_lowercase()).await;
    let list = s.ok(Method::GET, "/workspaces", &editor, Value::Null).await;
    assert_eq!((&list[0]["role"], &list[0]["members"]), (&json!("editor"), &json!(2)));
    assert_eq!(s.register("c@example.com", &code).await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn open_signup_and_input_checks() {
    let s = start(Signup::Open, BIG).await;
    s.account("a@example.com", "SETUP").await;
    s.account("b@example.com", "").await;
    assert_eq!(s.register("B@example.com", "").await.0, StatusCode::CONFLICT);
    for (email, name, password) in
        [("no-at", "n", "long enough pw"), ("c@example.com", "n", "short"), ("c@example.com", "a <b>", "long enough pw")]
    {
        let body = json!({ "email": email, "name": name, "password": password });
        assert_eq!(s.call(Method::POST, "/register", "", body).await.0, StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn sessions_end_on_logout_revoke_and_password_change() {
    let s = start(Signup::Invite, BIG).await;
    let first = s.account("a@example.com", "SETUP").await;
    let login = |pw: &'static str| json!({ "email": "A@Example.com", "password": pw, "device": "Laptop" });
    assert_eq!(s.call(Method::POST, "/login", "", login("nope")).await.0, StatusCode::UNAUTHORIZED);
    let second = s.ok(Method::POST, "/login", "", login("long enough pw")).await["token"].as_str().unwrap().to_string();
    assert_eq!(s.ok(Method::GET, "/sessions", &first, Value::Null).await.as_array().unwrap().len(), 2);

    let change = |cur: &str| json!({ "current": cur, "new": "another long pw" });
    assert_eq!(s.call(Method::POST, "/me/password", &first, change("bad")).await.0, StatusCode::FORBIDDEN);
    s.ok(Method::POST, "/me/password", &first, change("long enough pw")).await;
    assert_eq!(s.call(Method::GET, "/me", &second, Value::Null).await.0, StatusCode::UNAUTHORIZED);
    s.ok(Method::GET, "/me", &first, Value::Null).await;
    s.ok(Method::POST, "/logout", &first, Value::Null).await;
    assert_eq!(s.call(Method::GET, "/me", &first, Value::Null).await.0, StatusCode::UNAUTHORIZED);

    let new = putman_server::reset_password(&s.app, "a@example.com").await.unwrap().unwrap();
    s.ok(Method::POST, "/login", "", json!({ "email": "a@example.com", "password": new })).await;
    assert!(putman_server::reset_password(&s.app, "x@example.com").await.unwrap().is_none());
}

#[tokio::test]
async fn password_guessing_is_slowed_down() {
    let s = start(Signup::Invite, BIG).await;
    s.account("a@example.com", "SETUP").await;
    let body = json!({ "email": "a@example.com", "password": "guess" });
    for _ in 0..10 {
        assert_eq!(s.call(Method::POST, "/login", "", body.clone()).await.0, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(s.call(Method::POST, "/login", "", body).await.0, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn two_people_sync_through_the_server() {
    let s = start(Signup::Invite, BIG).await;
    let owner = s.account("a@example.com", "SETUP").await;
    let ws = s.workspace(&owner).await;
    let editor = s.account("b@example.com", &s.invite(&owner, &ws, "editor").await).await;

    let a = s.clone(&owner, &ws, "a").await;
    // Large enough that git sends the push in chunks.
    let blob = noise(3_000_000);
    s.commit(&a, "one.bin", &blob).await;
    let (ok, out) = s.git(&owner, &a, PUSH).await;
    assert!(ok, "{out}");

    let b = s.clone(&editor, &ws, "b").await;
    assert_eq!(std::fs::read(b.join("one.bin")).unwrap(), blob);
    s.commit(&b, "two.txt", b"from b").await;
    assert!(s.git(&editor, &b, PUSH).await.0);

    // A is behind now: the push is refused, then works after a rebase.
    s.commit(&a, "three.txt", b"from a").await;
    assert!(!s.git(&owner, &a, PUSH).await.0);
    let (ok, out) = s.git(&owner, &a, &["pull", "--quiet", "--rebase", "origin", "main"]).await;
    assert!(ok, "{out}");
    assert!(s.git(&owner, &a, PUSH).await.0);
    assert_eq!(std::fs::read(a.join("two.txt")).unwrap(), b"from b");

    let head = s.git("", &a, &["rev-parse", "HEAD"]).await.1;
    let info = s.ok(Method::GET, &format!("/workspaces/{ws}"), &owner, Value::Null).await;
    assert_eq!(info["head"], head.trim());
    let log = s.ok(Method::GET, &format!("/workspaces/{ws}/events"), &editor, Value::Null).await;
    let synced: Vec<_> = log.as_array().unwrap().iter().filter(|e| e["kind"] == "workspace.synced").collect();
    assert_eq!(synced.iter().map(|e| &e["user"]).collect::<Vec<_>>(), ["a", "b", "a"]);
}

#[tokio::test]
async fn history_cannot_be_rewritten_or_deleted() {
    let s = start(Signup::Invite, BIG).await;
    let owner = s.account("a@example.com", "SETUP").await;
    let ws = s.workspace(&owner).await;
    let a = s.clone(&owner, &ws, "a").await;
    s.commit(&a, "1.txt", b"1").await;
    s.commit(&a, "2.txt", b"2").await;
    assert!(s.git(&owner, &a, PUSH).await.0);
    assert!(s.git("", &a, &["reset", "--quiet", "--hard", "HEAD~1"]).await.0);
    assert!(!s.git(&owner, &a, &["push", "--force", "origin", "HEAD"]).await.0);
    assert!(!s.git(&owner, &a, &["push", "origin", "--delete", "main"]).await.0);
}

#[tokio::test]
async fn roles_limit_who_reads_writes_and_manages() {
    let s = start(Signup::Open, BIG).await;
    let owner = s.account("a@example.com", "SETUP").await;
    let ws = s.workspace(&owner).await;
    let a = s.clone(&owner, &ws, "a").await;
    s.commit(&a, "1.txt", b"1").await;
    assert!(s.git(&owner, &a, PUSH).await.0);

    let viewer = s.account("v@example.com", &s.invite(&owner, &ws, "viewer").await).await;
    let v = s.clone(&viewer, &ws, "v").await;
    s.commit(&v, "2.txt", b"2").await;
    assert!(!s.git(&viewer, &v, PUSH).await.0);
    let path = format!("/workspaces/{ws}");
    for (method, sub, body) in [
        (Method::POST, "/invites", json!({ "role": "owner" })),
        (Method::GET, "/invites", Value::Null),
        (Method::PATCH, "", json!({ "name": "x" })),
        (Method::DELETE, "", Value::Null),
    ] {
        assert_eq!(s.call(method, &format!("{path}{sub}"), &viewer, body).await.0, StatusCode::FORBIDDEN);
    }

    // Someone outside the workspace, and someone signed out, cannot tell that it exists.
    let outsider = s.account("o@example.com", "").await;
    for sub in ["", "/members", "/events"] {
        assert_eq!(s.call(Method::GET, &format!("{path}{sub}"), &outsider, Value::Null).await.0, StatusCode::NOT_FOUND);
    }
    let url = format!("{}/git/{ws}.git", s.base);
    for token in [outsider.as_str(), "", "putman_WRONG"] {
        assert!(!s.git(token, &s.dir.0, &["ls-remote", &url]).await.0);
    }

    // The last owner cannot leave or step down.
    let members = s.ok(Method::GET, &format!("{path}/members"), &owner, Value::Null).await;
    let id = |i: usize| members[i]["id"].as_str().unwrap().to_string();
    let (owner_path, viewer_path) = (format!("{path}/members/{}", id(0)), format!("{path}/members/{}", id(1)));
    assert_eq!(s.call(Method::DELETE, &owner_path, &owner, Value::Null).await.0, StatusCode::CONFLICT);
    assert_eq!(s.call(Method::PATCH, &owner_path, &owner, json!({ "role": "viewer" })).await.0, StatusCode::CONFLICT);

    // A new role and a removal take effect at once.
    s.ok(Method::PATCH, &viewer_path, &owner, json!({ "role": "editor" })).await;
    assert!(s.git(&viewer, &v, PUSH).await.0);
    s.ok(Method::DELETE, &viewer_path, &owner, Value::Null).await;
    assert!(!s.git(&viewer, &v, &["fetch"]).await.0);

    s.ok(Method::DELETE, &path, &owner, Value::Null).await;
    assert!(!s.git(&owner, &a, &["fetch"]).await.0);
    assert_eq!(s.ok(Method::GET, "/workspaces", &owner, Value::Null).await, json!([]));
}

#[tokio::test]
async fn invites_can_be_bound_accepted_and_revoked() {
    let s = start(Signup::Open, BIG).await;
    let owner = s.account("a@example.com", "SETUP").await;
    let ws = s.workspace(&owner).await;
    let other = s.account("b@example.com", "").await;
    let path = format!("/workspaces/{ws}/invites");
    let accept = |code: &Value| json!({ "code": code });

    let bound = s.ok(Method::POST, &path, &owner, json!({ "role": "editor", "email": "c@example.com" })).await;
    let (status, _) = s.call(Method::POST, "/invites/accept", &other, accept(&bound["code"])).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let revoked = s.ok(Method::POST, &path, &owner, json!({ "role": "editor" })).await;
    let revoke = format!("{path}/{}", revoked["id"].as_str().unwrap());
    s.ok(Method::DELETE, &revoke, &owner, Value::Null).await;
    let (status, _) = s.call(Method::POST, "/invites/accept", &other, accept(&revoked["code"])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let code = json!(s.invite(&owner, &ws, "viewer").await);
    assert_eq!(s.ok(Method::POST, "/invites/accept", &other, accept(&code)).await["role"], "viewer");
}

#[tokio::test]
async fn only_git_calls_reach_the_repository_and_large_pushes_stop() {
    let s = start(Signup::Invite, 200_000).await;
    let owner = s.account("a@example.com", "SETUP").await;
    let ws = s.workspace(&owner).await;
    let http = reqwest::Client::new();
    for path in ["config", "HEAD", "info/refs", "%2e%2e/%2e%2e/putman.db", "objects/info/packs"] {
        let url = format!("{}/git/{ws}.git/{path}", s.base);
        assert_eq!(http.get(url).bearer_auth(&owner).send().await.unwrap().status(), StatusCode::NOT_FOUND, "{path}");
    }
    let a = s.clone(&owner, &ws, "a").await;
    let blob = noise(600_000);
    s.commit(&a, "big.bin", &blob).await;
    assert!(!s.git(&owner, &a, PUSH).await.0);
    let info = s.ok(Method::GET, &format!("/workspaces/{ws}"), &owner, Value::Null).await;
    assert_eq!(info["head"], "");
}

#[tokio::test]
async fn groups_give_their_people_a_role() {
    let s = start(Signup::Open, 1 << 20).await;
    let (ann, bob) = (s.account("ann@example.com", "SETUP").await, s.account("bob@example.com", "").await);
    let ws = s.workspace(&ann).await;
    let group = s.ok(Method::POST, "/groups", &ann, json!({ "name": "Backend" })).await["id"].as_str().unwrap().to_string();
    s.ok(Method::POST, &format!("/groups/{group}/members"), &ann, json!({ "email": "bob@example.com" })).await;
    let path = format!("/workspaces/{ws}");
    assert_eq!(s.call(Method::GET, &path, &bob, Value::Null).await.0, StatusCode::NOT_FOUND);
    s.ok(Method::PUT, &format!("{path}/groups/{group}"), &ann, json!({ "role": "editor" })).await;
    assert_eq!(s.ok(Method::GET, &path, &bob, Value::Null).await["role"], "editor");
    let people = s.ok(Method::GET, &format!("{path}/members"), &ann, Value::Null).await;
    assert_eq!((&people[1]["groups"], &people[1]["direct"]), (&json!("Backend"), &json!(false)));
    // Only a lead manages the group, and one lead must stay.
    assert_eq!(s.call(Method::DELETE, &format!("/groups/{group}"), &bob, Value::Null).await.0, StatusCode::FORBIDDEN);
    let me = s.ok(Method::GET, "/me", &ann, Value::Null).await["id"].as_str().unwrap().to_string();
    assert_eq!(s.call(Method::DELETE, &format!("/groups/{group}/members/{me}"), &ann, Value::Null).await.0, StatusCode::CONFLICT);
    s.ok(Method::DELETE, &format!("{path}/groups/{group}"), &ann, Value::Null).await;
    assert_eq!(s.call(Method::GET, &path, &bob, Value::Null).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn api_keys_are_limited_to_what_they_allow() {
    let s = start(Signup::Open, 1 << 20).await;
    let ann = s.account("ann@example.com", "SETUP").await;
    let ws = s.workspace(&ann).await;
    let make = async |write: bool| {
        let made = s.ok(Method::POST, "/keys", &ann, json!({ "name": "ci", "write": write, "days": 30 })).await;
        (made["id"].as_str().unwrap().to_string(), made["key"].as_str().unwrap().to_string())
    };
    let ((id, read), (_, write)) = (make(false).await, make(true).await);
    let path = format!("/workspaces/{ws}");
    s.ok(Method::GET, &path, &read, Value::Null).await;
    let rename = json!({ "name": "Renamed" });
    assert_eq!(s.call(Method::PATCH, &path, &read, rename.clone()).await.0, StatusCode::FORBIDDEN);
    s.ok(Method::PATCH, &path, &write, rename).await;
    // Neither key reaches the account.
    for key in [&read, &write] {
        assert_eq!(s.call(Method::GET, "/keys", key, Value::Null).await.0, StatusCode::FORBIDDEN);
        assert_eq!(s.call(Method::GET, "/sessions", key, Value::Null).await.0, StatusCode::FORBIDDEN);
        assert_eq!(s.call(Method::PATCH, "/me", key, json!({ "name": "x" })).await.0, StatusCode::FORBIDDEN);
    }
    assert!(s.git(&read, &s.dir.0, &["clone", &format!("{}/git/{ws}.git", s.base), "with-key"]).await.0);
    s.ok(Method::DELETE, &format!("/keys/{id}"), &ann, Value::Null).await;
    assert_eq!(s.call(Method::GET, &path, &read, Value::Null).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn two_step_sign_in_needs_a_code() {
    let s = start(Signup::Open, 1 << 20).await;
    let ann = s.account("ann@example.com", "SETUP").await;
    let pw = "long enough pw";
    assert_eq!(s.call(Method::POST, "/me/2fa/start", &ann, json!({ "password": "wrong password" })).await.0, StatusCode::FORBIDDEN);
    let secret = s.ok(Method::POST, "/me/2fa/start", &ann, json!({ "password": pw })).await["secret"].as_str().unwrap().to_string();
    assert_eq!(s.call(Method::POST, "/me/2fa/enable", &ann, json!({ "code": "000000x" })).await.0, StatusCode::FORBIDDEN);
    let codes = s.ok(Method::POST, "/me/2fa/enable", &ann, json!({ "code": putman_server::code_now(&secret) })).await;
    let recovery = codes["recovery"][0].as_str().unwrap().to_string();
    let login = |code: String| json!({ "email": "ann@example.com", "password": pw, "code": code });
    let (status, reply) = s.call(Method::POST, "/login", "", login(String::new())).await;
    assert_eq!((status, &reply["error"]["code"]), (StatusCode::FORBIDDEN, &json!("code_required")));
    s.ok(Method::POST, "/login", "", login(recovery.clone())).await;
    // A recovery code works once.
    assert_eq!(s.call(Method::POST, "/login", "", login(recovery)).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn links_open_without_an_account_until_they_are_removed() {
    let s = start(Signup::Open, 1 << 20).await;
    let (ann, bob) = (s.account("ann@example.com", "SETUP").await, s.account("bob@example.com", "").await);
    let ws = s.workspace(&ann).await;
    let body = |text: &str| json!({ "workspace": ws, "kind": "docs", "title": "API", "content_type": "text/html", "content": text });
    assert_eq!(s.call(Method::POST, "/shares", &bob, body("x")).await.0, StatusCode::NOT_FOUND);
    let made = s.ok(Method::POST, "/shares", &ann, body("<h1>One</h1>")).await;
    let (id, url) = (made["id"].as_str().unwrap(), format!("{}{}", s.base, made["path"].as_str().unwrap()));
    let page = reqwest::get(&url).await.unwrap();
    assert!(page.headers()["content-security-policy"].to_str().unwrap().starts_with("sandbox"));
    assert_eq!(page.text().await.unwrap(), "<h1>One</h1>");
    s.ok(Method::PUT, &format!("/shares/{id}"), &ann, body("<h1>Two</h1>")).await;
    assert_eq!(reqwest::get(&url).await.unwrap().text().await.unwrap(), "<h1>Two</h1>");
    let links = s.ok(Method::GET, &format!("/shares?workspace={ws}"), &ann, Value::Null).await;
    assert_eq!(links[0]["views"], 2);
    assert_eq!(s.call(Method::DELETE, &format!("/shares/{id}"), &bob, Value::Null).await.0, StatusCode::NOT_FOUND);
    s.ok(Method::DELETE, &format!("/shares/{id}"), &ann, Value::Null).await;
    assert_eq!(reqwest::get(&url).await.unwrap().status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn shared_secrets_open_after_approval() {
    let s = start(Signup::Open, 1 << 20).await;
    let (ann, bob) = (s.account("ann@example.com", "SETUP").await, s.account("bob@example.com", "").await);
    let ws = s.workspace(&ann).await;
    let code = s.invite(&ann, &ws, "viewer").await;
    s.ok(Method::POST, "/invites/accept", &bob, json!({ "code": code })).await;
    let list = format!("/workspaces/{ws}/secrets");
    assert_eq!(s.call(Method::POST, &list, &bob, json!({ "name": "a", "value": "b" })).await.0, StatusCode::FORBIDDEN);
    let id = s.ok(Method::POST, &list, &ann, json!({ "name": "Stripe", "value": "sk_1" })).await["id"].as_str().unwrap().to_string();
    let value = format!("/secrets/{id}/value");
    assert_eq!(s.call(Method::GET, &value, &bob, Value::Null).await.0, StatusCode::FORBIDDEN);
    s.ok(Method::POST, &format!("/secrets/{id}/ask"), &bob, json!({ "reason": "tests" })).await;
    let waiting = s.ok(Method::GET, "/notifications", &ann, Value::Null).await;
    assert_eq!((&waiting[0]["kind"], &waiting[0]["title"]), (&json!("secret"), &json!("Stripe")));
    let uid = s.ok(Method::GET, "/me", &bob, Value::Null).await["id"].as_str().unwrap().to_string();
    let decide = format!("/secrets/{id}/access/{uid}");
    assert_eq!(s.call(Method::PUT, &decide, &bob, json!({ "allow": true })).await.0, StatusCode::FORBIDDEN);
    s.ok(Method::PUT, &decide, &ann, json!({ "allow": true })).await;
    assert_eq!(s.ok(Method::GET, &value, &bob, Value::Null).await["value"], "sk_1");
    assert!(s.ok(Method::GET, &list, &bob, Value::Null).await[0]["people"].as_array().unwrap().is_empty());
    s.ok(Method::PUT, &decide, &ann, json!({ "allow": false })).await;
    assert_eq!(s.call(Method::GET, &value, &bob, Value::Null).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_fork_returns_its_changes_through_a_pull_request() {
    let s = start(Signup::Open, 1 << 20).await;
    let (ann, bob) = (s.account("ann@example.com", "SETUP").await, s.account("bob@example.com", "").await);
    let ws = s.workspace(&ann).await;
    let code = s.invite(&ann, &ws, "viewer").await;
    s.ok(Method::POST, "/invites/accept", &bob, json!({ "code": code })).await;
    // Writes a file in a fresh clone and pushes it.
    let push = async |token: &str, id: &str, file: &str, text: &str| {
        let dir = format!("c{}", uuid::Uuid::new_v4());
        assert!(s.git(token, &s.dir.0, &["clone", "-q", &format!("{}/git/{id}.git", s.base), &dir]).await.0);
        let at = s.dir.0.join(&dir);
        std::fs::write(at.join(file), text).unwrap();
        s.git(token, &at, &["checkout", "-q", "-B", "main"]).await;
        s.git(token, &at, &["add", "."]).await;
        let commit = s.git(token, &at, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "x"]).await;
        assert!(commit.0, "{}", commit.1);
        let sent = s.git(token, &at, &["push", "-q", "origin", "main"]).await;
        assert!(sent.0, "{}", sent.1);
    };
    push(&ann, &ws, "a.txt", "one\n").await;
    let fork = s.ok(Method::POST, &format!("/workspaces/{ws}/fork"), &bob, json!({ "name": "Bob's copy" })).await;
    let fork = fork["id"].as_str().unwrap().to_string();
    let pulls = format!("/workspaces/{ws}/pulls");
    let ask = json!({ "source": fork, "title": "Say two" });
    assert_eq!(s.call(Method::POST, &pulls, &bob, ask.clone()).await.0, StatusCode::BAD_REQUEST);
    push(&bob, &fork, "a.txt", "two\n").await;
    let compare = s.ok(Method::GET, &format!("/workspaces/{fork}/compare"), &bob, Value::Null).await;
    assert_eq!((&compare["ahead"], &compare["behind"], &compare["files"][0]["path"]), (&json!(1), &json!(0), &json!("a.txt")));
    let id = s.ok(Method::POST, &pulls, &bob, ask).await["id"].as_str().unwrap().to_string();
    let pull = format!("/pulls/{id}");
    assert_eq!(s.call(Method::POST, &format!("{pull}/merge"), &bob, json!({})).await.0, StatusCode::FORBIDDEN);
    assert_eq!(s.call(Method::POST, &format!("{pull}/notes"), &bob, json!({ "verdict": "approved" })).await.0, StatusCode::BAD_REQUEST);
    s.ok(Method::POST, &format!("{pull}/notes"), &ann, json!({ "verdict": "approved", "text": "Good" })).await;

    // Both sides change the same line: the merge asks which one to keep.
    push(&ann, &ws, "a.txt", "three\n").await;
    let shown = s.ok(Method::GET, &pull, &ann, Value::Null).await;
    assert!(shown["changes"]["patch"].as_str().unwrap().contains("+two"), "{shown}");
    let (status, reply) = s.call(Method::POST, &format!("{pull}/merge"), &ann, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(reply["error"]["message"].as_str().unwrap().contains("a.txt"));
    s.ok(Method::POST, &format!("{pull}/merge"), &ann, json!({ "prefer": "theirs" })).await;
    assert_eq!(s.ok(Method::GET, &pull, &bob, Value::Null).await["status"], "merged");
    let (_, log) = s.git(&ann, &s.dir.0, &["ls-remote", &format!("{}/git/{ws}.git", s.base)]).await;
    assert!(!log.contains("refs/putman"), "{log}");
    // The fork catches up, and nothing is left to send.
    s.ok(Method::POST, &format!("/workspaces/{fork}/update"), &bob, json!({})).await;
    let compare = s.ok(Method::GET, &format!("/workspaces/{fork}/compare"), &bob, Value::Null).await;
    assert_eq!((&compare["behind"], &compare["files"]), (&json!(0), &json!([])));
}

#[tokio::test]
async fn listed_workspaces_can_be_found_and_asked_for() {
    let s = start(Signup::Open, 1 << 20).await;
    let (ann, bob) = (s.account("ann@example.com", "SETUP").await, s.account("bob@example.com", "").await);
    let ws = s.workspace(&ann).await;
    let ask = format!("/workspaces/{ws}/access");
    assert_eq!(s.ok(Method::GET, "/network", &bob, Value::Null).await, json!([]));
    assert_eq!(s.call(Method::POST, &ask, &bob, json!({})).await.0, StatusCode::NOT_FOUND);
    s.ok(Method::PATCH, &format!("/workspaces/{ws}"), &ann, json!({ "name": "Team API", "listed": true })).await;
    assert_eq!(s.ok(Method::GET, "/network", &bob, Value::Null).await[0]["role"], Value::Null);
    s.ok(Method::POST, &ask, &bob, json!({ "note": "please" })).await;
    let who = s.ok(Method::GET, &ask, &ann, Value::Null).await;
    let uid = who[0]["id"].as_str().unwrap();
    s.ok(Method::PUT, &format!("{ask}/{uid}"), &ann, json!({ "role": "viewer" })).await;
    assert_eq!(s.ok(Method::GET, "/network", &bob, Value::Null).await[0]["role"], "viewer");
    assert_eq!(s.ok(Method::GET, "/usage", &bob, Value::Null).await["workspaces"][0]["members"], 2);
}
