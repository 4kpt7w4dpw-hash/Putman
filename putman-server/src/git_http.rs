//! Workspace data over git's smart HTTP protocol. `git http-backend` does the protocol work;
//! this module decides who may read or write.

use std::{io, path::PathBuf, process::Stdio, time::Duration};

use axum::{
    body::Body,
    extract::{Path, Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode},
    response::Response,
};
use futures_util::{StreamExt, TryStreamExt};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::{Child, Command},
};
use tokio_util::io::{ReaderStream, StreamReader};
use uuid::Uuid;

use crate::{
    api::{require_role, Role},
    auth::User,
    db::{log_event, now},
    error::{ApiError, ApiResult},
    App,
};

/// Longest time one git transfer may take.
const GIT_TIMEOUT: Duration = Duration::from_secs(600);
/// A fetch only sends commit ids, so its request is small.
const MAX_FETCH_REQUEST: u64 = 32 * 1024 * 1024;

fn repos_dir(app: &App) -> PathBuf {
    app.data_dir.join("repos")
}

pub fn repo_path(app: &App, id: &str) -> PathBuf {
    repos_dir(app).join(format!("{id}.git"))
}

pub fn git(app: &App) -> Command {
    let mut cmd = Command::new("git");
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &app.data_dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}

pub async fn run(mut cmd: Command) -> ApiResult<String> {
    let out = cmd.output().await?;
    if !out.status.success() {
        return Err(ApiError::internal(format!("git: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub async fn create_repo(app: &App, id: &str) -> ApiResult<()> {
    let path = repo_path(app, id);
    let mut init = git(app);
    init.args(["init", "--quiet", "--bare", "--initial-branch=main"]).arg(&path);
    run(init).await?;
    configure(app, &path).await
}

/// Starts a workspace with the content and history of another one.
pub async fn copy_repo(app: &App, from: &str, id: &str) -> ApiResult<()> {
    create_repo(app, id).await?;
    if head_of(app, from).await.is_empty() {
        return Ok(());
    }
    let mut fetch = git(app);
    fetch.arg("--git-dir").arg(repo_path(app, id)).args(["fetch", "--quiet"]).arg(repo_path(app, from));
    fetch.arg("refs/heads/main:refs/heads/main");
    run(fetch).await.map(|_| ())
}

async fn configure(app: &App, path: &std::path::Path) -> ApiResult<()> {
    let max = app.max_push_bytes.to_string();
    for (key, value) in [
        // History is shared: nobody rewrites or deletes it.
        ("receive.denyNonFastForwards", "true"),
        ("receive.denyDeletes", "true"),
        ("receive.fsckObjects", "true"),
        ("receive.maxInputSize", max.as_str()),
        // Content of other workspaces, kept here for pull requests.
        ("transfer.hideRefs", "refs/putman"),
    ] {
        let mut set = git(app);
        set.arg("--git-dir").arg(path).args(["config", key, value]);
        run(set).await?;
    }
    Ok(())
}

/// Current commit of `main`, or empty when nothing was pushed yet.
pub async fn head_of(app: &App, id: &str) -> String {
    let mut cmd = git(app);
    cmd.arg("--git-dir")
        .arg(repos_dir(app).join(format!("{id}.git")))
        .args(["rev-parse", "--verify", "--quiet", "refs/heads/main"]);
    run(cmd).await.unwrap_or_default()
}

/// The only three calls a git client needs. Returns whether the call writes.
fn is_write(method: &Method, rest: &str, query: &str) -> Option<bool> {
    match (method.as_str(), rest, query) {
        ("GET", "info/refs", "service=git-upload-pack") => Some(false),
        ("GET", "info/refs", "service=git-receive-pack") => Some(true),
        ("POST", "git-upload-pack", "") => Some(false),
        ("POST", "git-receive-pack", "") => Some(true),
        _ => None,
    }
}

fn text(headers: &HeaderMap, name: HeaderName) -> &str {
    headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default()
}

pub async fn handle(
    State(app): State<App>,
    user: User,
    Path((repo, rest)): Path<(String, String)>,
    req: Request,
) -> ApiResult<Response> {
    let missing = || ApiError::not_found("Workspace not found.");
    let id = repo
        .strip_suffix(".git")
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(missing)?
        .to_string();
    let query = req.uri().query().unwrap_or_default().to_string();
    let write = is_write(req.method(), &rest, &query).ok_or_else(missing)?;
    let (ws, uid) = (id.clone(), user.id.clone());
    let needed = if write { Role::Editor } else { Role::Viewer };
    app.db.run(move |tx| require_role(tx, &ws, &uid, needed)).await?;

    let pushing = req.method() == Method::POST && write;
    let mut cmd = git(&app);
    cmd.arg("http-backend")
        .stdin(Stdio::piped())
        .env("GIT_PROJECT_ROOT", repos_dir(&app))
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("PATH_INFO", format!("/{id}.git/{rest}"))
        .env("REQUEST_METHOD", req.method().as_str())
        .env("QUERY_STRING", &query)
        .env("CONTENT_TYPE", text(req.headers(), header::CONTENT_TYPE))
        .env("HTTP_CONTENT_ENCODING", text(req.headers(), header::CONTENT_ENCODING))
        // Without this, http-backend refuses pushes.
        .env("REMOTE_USER", &user.id);
    let protocol = text(req.headers(), HeaderName::from_static("git-protocol"));
    if !protocol.is_empty() && protocol.chars().all(|c| c.is_ascii_alphanumeric() || "=:".contains(c)) {
        cmd.env("GIT_PROTOCOL", protocol);
    }

    let mut child = cmd.spawn()?;
    let mut stdin = child.stdin.take().ok_or_else(|| ApiError::internal("git has no stdin"))?;
    let stdout = child.stdout.take().ok_or_else(|| ApiError::internal("git has no stdout"))?;
    let mut stderr = child.stderr.take().ok_or_else(|| ApiError::internal("git has no stderr"))?;
    let limit = if pushing { app.max_push_bytes } else { MAX_FETCH_REQUEST };
    let body = req.into_body().into_data_stream().map_err(io::Error::other);
    let sender = tokio::spawn(async move {
        // Reading one byte past the limit is how we notice a body that is too large.
        let mut body = StreamReader::new(body).take(limit + 1);
        let sent = tokio::time::timeout(GIT_TIMEOUT, tokio::io::copy(&mut body, &mut stdin)).await;
        matches!(sent, Ok(Ok(n)) if n <= limit)
    });
    tokio::spawn(async move {
        let mut log = String::new();
        let _ = (&mut stderr).take(8 * 1024).read_to_string(&mut log).await;
        if !log.trim().is_empty() {
            eprintln!("git http-backend: {}", log.trim());
        }
        let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
    });

    if !pushing {
        let mut out = BufReader::new(stdout);
        let builder = tokio::time::timeout(GIT_TIMEOUT, read_cgi_head(&mut out))
            .await
            .map_err(ApiError::internal)??;
        return builder.body(stream_body(out, child)).map_err(ApiError::internal);
    }

    // A push runs in its own task so the new version is recorded even if the client goes away.
    let task = tokio::spawn(async move {
        let work = async {
            let mut out = BufReader::new(stdout);
            let builder = read_cgi_head(&mut out).await?;
            let mut reply = Vec::new();
            out.read_to_end(&mut reply).await?;
            child.wait().await?;
            if !sender.await.unwrap_or(false) {
                eprintln!("push to {id} did not arrive in full");
            }
            record_push(&app, &id, &user).await?;
            builder.body(Body::from(reply)).map_err(ApiError::internal)
        };
        tokio::time::timeout(GIT_TIMEOUT, work).await.map_err(ApiError::internal)?
    });
    task.await.map_err(ApiError::internal)?
}

pub async fn record_push(app: &App, id: &str, user: &User) -> ApiResult<()> {
    let head = head_of(app, id).await;
    let (id, name) = (id.to_string(), user.name.clone());
    app.db
        .run(move |tx| {
            let changed = tx.execute(
                "UPDATE workspaces SET head = ?1, updated_at = ?2 WHERE id = ?3 AND head <> ?1",
                rusqlite::params![head, now(), id],
            )?;
            if changed > 0 {
                log_event(tx, &id, &name, "workspace.synced", head.get(..10).unwrap_or(&head))?;
            }
            Ok(())
        })
        .await
}

/// Turns the CGI header block into a response builder and leaves `out` at the body.
async fn read_cgi_head(out: &mut (impl AsyncBufReadExt + Unpin)) -> ApiResult<axum::http::response::Builder> {
    let mut builder = Response::builder().status(StatusCode::OK);
    let mut seen_any = false;
    loop {
        let mut line = String::new();
        if out.read_line(&mut line).await? == 0 {
            return Err(ApiError::internal("git http-backend ended early"));
        }
        let line = line.trim_end();
        if line.is_empty() {
            if seen_any {
                return Ok(builder);
            }
            continue;
        }
        seen_any = true;
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        if name.eq_ignore_ascii_case("status") {
            let code = value.split(' ').next().and_then(|c| c.parse::<u16>().ok()).unwrap_or(500);
            builder = builder.status(code);
        } else if let (Ok(n), Ok(v)) = (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(value)) {
            builder = builder.header(n, v);
        }
    }
}

/// Streams git's output. The child is stopped when the client disconnects.
fn stream_body(out: impl tokio::io::AsyncRead + Send + 'static, child: Child) -> Body {
    let mut child = Some(child);
    Body::from_stream(ReaderStream::new(out).map(move |chunk| {
        let _keep_running = &mut child;
        chunk
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_smart_http_calls_are_served() {
        let (get, post) = (Method::GET, Method::POST);
        assert_eq!(is_write(&get, "info/refs", "service=git-upload-pack"), Some(false));
        assert_eq!(is_write(&get, "info/refs", "service=git-receive-pack"), Some(true));
        assert_eq!(is_write(&post, "git-receive-pack", ""), Some(true));
        assert_eq!(is_write(&get, "info/refs", ""), None);
        assert_eq!(is_write(&get, "config", ""), None);
        assert_eq!(is_write(&get, "../other.git/HEAD", ""), None);
        assert_eq!(is_write(&get, "info/refs", "service=git-upload-pack&service=git-receive-pack"), None);
    }

    #[tokio::test]
    async fn cgi_head_sets_status_and_headers() {
        let mut raw: &[u8] = b"Status: 403 Forbidden\r\nContent-Type: text/plain\r\n\r\nbody";
        let res = read_cgi_head(&mut raw).await.unwrap().body(()).unwrap();
        assert_eq!(res.status(), 403);
        assert_eq!(res.headers()["content-type"], "text/plain");
        assert_eq!(raw, b"body");
    }
}
