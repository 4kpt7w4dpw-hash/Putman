//! Runs a flow: every block takes the value of the block before it and hands on its own.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use uuid::Uuid;

use super::pipeline::{send_request_with_options, SendOptions};
use crate::core::items::{Block, BlockKind, Flow};
use crate::core::sandbox::{run_js_sandbox_ex, SandboxExtras};
use crate::core::{
    find_request_across, resolve_ancestor_auth, AppSettings, Collection, CookieJar, RequestDraft, ResponseView,
    VariableContext,
};

/// Blocks run at most this often, so a loop in the drawing ends.
const MAX_STEPS: usize = 5_000;

/// Everything a run reads from the workspace.
#[derive(Clone)]
pub struct FlowEnv {
    pub collections: Vec<Collection>,
    pub vars: VariableContext,
    pub settings: AppSettings,
    pub cookies: CookieJar,
    pub root: std::path::PathBuf,
}

/// Last result of one block.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlockRun {
    pub times: usize,
    pub running: bool,
    pub input: Value,
    pub output: Value,
    /// Port the value left through.
    pub port: String,
    pub error: Option<String>,
    pub ms: u128,
}

pub type Results = HashMap<Uuid, BlockRun>;

struct Runner<'a> {
    flow: &'a Flow,
    env: FlowEnv,
    cancel: Arc<AtomicBool>,
    results: &'a Mutex<Results>,
    steps: RefCell<usize>,
    outputs: RefCell<Vec<Value>>,
}

/// Ports a block can hand its value to.
pub fn ports(kind: &BlockKind) -> &'static [&'static str] {
    match kind {
        BlockKind::Condition { .. } => &["true", "false"],
        BlockKind::Request { .. } => &["out", "fail"],
        BlockKind::Output => &[],
        _ => &["out"],
    }
}

/// Runs from `from` (or the start block). Returns the values that reached an Output block.
pub fn run(
    flow: &Flow,
    env: FlowEnv,
    from: Option<Uuid>,
    input: Value,
    cancel: Arc<AtomicBool>,
    results: &Mutex<Results>,
) -> Result<Vec<Value>, String> {
    let start = match from {
        Some(id) => flow.blocks.iter().find(|b| b.id == id),
        None => flow.blocks.iter().find(|b| b.kind == BlockKind::Start),
    };
    let start = start.ok_or("The flow has no Start block")?;
    let mut runner = Runner { flow, env, cancel, results, steps: RefCell::new(0), outputs: RefCell::new(Vec::new()) };
    runner.step(start, input)?;
    Ok(runner.outputs.into_inner())
}

impl Runner<'_> {
    fn note(&self, id: Uuid, change: impl FnOnce(&mut BlockRun)) {
        change(self.results.lock().unwrap_or_else(|e| e.into_inner()).entry(id).or_default());
    }

    fn step(&mut self, first: &Block, input: Value) -> Result<(), String> {
        // A list instead of recursion: a long flow must not use up the stack.
        let mut waiting = vec![(first.id, input)];
        while let Some((id, input)) = waiting.pop() {
            let Some(block) = self.flow.blocks.iter().find(|b| b.id == id) else { continue };
            if self.cancel.load(Ordering::SeqCst) {
                return Err("Stopped".into());
            }
            *self.steps.borrow_mut() += 1;
            if *self.steps.borrow() > MAX_STEPS {
                return Err(format!("Stopped after {MAX_STEPS} steps. Does the flow go in a circle?"));
            }
            self.note(id, |r| {
                r.times += 1;
                r.running = true;
                r.error = None;
                r.input = input.clone();
            });
            let started = Instant::now();
            let done = self.block(block, input);
            let ms = started.elapsed().as_millis();
            let (port, values) = match done {
                Ok(d) => d,
                Err(e) => {
                    self.note(id, |r| {
                        r.running = false;
                        r.ms = ms;
                        r.error = Some(e.clone());
                    });
                    // Someone handles the error when "fail" leads anywhere.
                    if !self.flow.links.iter().any(|l| l.from == id && l.port == "fail") {
                        return Err(e);
                    }
                    ("fail", vec![json!({"error": e})])
                }
            };
            self.note(id, |r| {
                r.running = false;
                r.ms = ms;
                r.port = port.into();
                r.output = if block.kind == BlockKind::ForEach { Value::Array(values.clone()) } else { values.first().cloned().unwrap_or_default() };
            });
            // The last one is taken first, so put them in backwards.
            let next: Vec<Uuid> = self.flow.links.iter().filter(|l| l.from == id && l.port == port).map(|l| l.to).collect();
            for value in values.into_iter().rev() {
                waiting.extend(next.iter().rev().map(|to| (*to, value.clone())));
            }
        }
        Ok(())
    }

    fn block(&mut self, block: &Block, input: Value) -> Result<(&'static str, Vec<Value>), String> {
        Ok(match &block.kind {
            BlockKind::Start | BlockKind::Log => ("out", vec![input]),
            BlockKind::Output => {
                self.outputs.borrow_mut().push(input.clone());
                ("out", vec![input])
            }
            BlockKind::Value { text } => {
                let filled = self.with_input(&input).resolve_string(text);
                ("out", vec![serde_json::from_str(&filled).unwrap_or(Value::String(filled))])
            }
            BlockKind::Select { path } => ("out", vec![select(&input, path).ok_or_else(|| format!("The value has no {path}"))?]),
            BlockKind::Evaluate { code } => ("out", vec![self.evaluate(code, &input)?]),
            BlockKind::Condition { code } => {
                let v = self.evaluate(code, &input)?;
                let yes = !matches!(&v, Value::Null | Value::Bool(false)) && v != json!(0) && v != json!("");
                (if yes { "true" } else { "false" }, vec![input])
            }
            BlockKind::ForEach => match input {
                Value::Array(list) => ("out", list),
                _ => return Err("For each needs a list. Add a Select block that picks one.".into()),
            },
            BlockKind::Delay { ms } => {
                let end = Instant::now() + Duration::from_millis(*ms);
                while Instant::now() < end && !self.cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis((*ms).min(50)));
                }
                ("out", vec![input])
            }
            BlockKind::Request { request_id } => {
                let id = request_id.ok_or("Pick a request for this block")?;
                let mut vars = self.with_input(&input);
                let view = send_saved(&self.env.collections, id, &mut vars, &mut self.env.cookies, &self.env.settings, &self.env.root, self.cancel.clone())?;
                // Scripts of the request may have set variables for later blocks.
                self.env.vars = VariableContext { local: self.env.vars.local.clone(), ..vars };
                if let Some(e) = &view.error {
                    return Err(e.clone());
                }
                let headers: serde_json::Map<String, Value> = view.headers.iter().map(|(k, v)| (k.to_lowercase(), v.clone().into())).collect();
                let body = serde_json::from_str(&view.body).unwrap_or(Value::String(view.body));
                let failed = view.status >= 400;
                let out = json!({"status": view.status, "headers": headers, "body": body, "ms": view.elapsed_ms as u64});
                if failed && !self.flow.links.iter().any(|l| l.from == block.id && l.port == "fail") {
                    return Err(format!("The server answered {}", view.status));
                }
                (if failed { "fail" } else { "out" }, vec![out])
            }
        })
    }

    /// Fields of the incoming object are variables: `{"id": 7}` fills `{{id}}`.
    fn with_input(&self, input: &Value) -> VariableContext {
        let mut vars = self.env.vars.clone();
        let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
        for (k, v) in input.as_object().into_iter().flatten() {
            vars.local.insert(k.clone(), text(v));
        }
        vars.local.insert("value".into(), text(input));
        vars
    }

    fn evaluate(&self, code: &str, input: &Value) -> Result<Value, String> {
        let mut vars = self.env.vars.clone();
        // A line break ends a comment at the end of the expression.
        let script = format!("var value = {input}; pm.variables.set('__flow', JSON.stringify(({code}\n)));");
        let out = run_js_sandbox_ex(&script, "flow", &mut vars, None, &SandboxExtras::default());
        if let Some(e) = out.error {
            return Err(e);
        }
        Ok(vars.local.get("__flow").and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default())
    }
}

/// `body.items[0].id` inside a value.
pub fn select(value: &Value, path: &str) -> Option<Value> {
    let path = path.trim().replace('[', ".").replace(']', "");
    let mut at = value;
    for part in path.split('.').map(|p| p.trim_matches(['"', '\'', ' '])).filter(|p| !p.is_empty() && *p != "$" && *p != "value") {
        at = match at {
            Value::Array(a) => a.get(part.parse::<usize>().ok()?)?,
            other => other.get(part)?,
        };
    }
    Some(at.clone())
}

/// Sends a saved request the way the workbench does: with the scripts and the auth above it.
pub fn send_saved(
    collections: &[Collection],
    id: Uuid,
    vars: &mut VariableContext,
    cookies: &mut CookieJar,
    settings: &AppSettings,
    root: &std::path::Path,
    cancel: Arc<AtomicBool>,
) -> Result<ResponseView, String> {
    let (col_id, draft): (Uuid, &RequestDraft) = find_request_across(collections, id).ok_or("The request was deleted")?;
    let col = collections.iter().find(|c| c.id == col_id).ok_or("The collection was deleted")?;
    vars.collection = col.variables_map();
    let folders = crate::core::folder_path_to_request(col, id);
    let above: Vec<(&str, &str)> = std::iter::once((col.pre_request_script.as_str(), col.test_script.as_str()))
        .chain(folders.iter().map(|f| (f.pre_request_script.as_str(), f.test_script.as_str())))
        .collect();
    let auth = resolve_ancestor_auth(collections, id);
    let name = auth.as_ref().map(|(_, o)| o.name.clone()).unwrap_or_default();
    let filled = |s: &&str| !s.trim().is_empty();
    send_request_with_options(
        draft,
        vars,
        SendOptions {
            collection_auth: Some(&col.auth),
            ancestor_auth: auth.as_ref().map(|(a, _)| (a, name.as_str())),
            cookie_jar: Some(cookies),
            app_settings: Some(settings),
            inherited_pre: above.iter().map(|a| a.0).filter(filled).collect(),
            inherited_post: above.iter().rev().map(|a| a.1).filter(filled).collect(),
            cancel: Some(cancel),
            workspace_root: Some(root),
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ Deployed flows

#[derive(Clone, Debug, PartialEq)]
pub struct Visit {
    pub at: chrono::DateTime<chrono::Utc>,
    pub request: String,
    pub status: u16,
    pub ms: u128,
    pub note: String,
}

/// A flow that answers HTTP requests on this computer.
pub struct Deployment {
    pub port: u16,
    stop: Arc<AtomicBool>,
    pub visits: Arc<Mutex<Vec<Visit>>>,
}

impl Drop for Deployment {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

pub fn deploy(flow: Flow, env: FlowEnv, port: u16) -> Result<Deployment, String> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let (stop, visits) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Vec::new())));
    let (done, log) = (stop.clone(), visits.clone());
    let shared = Arc::new((flow, env));
    std::thread::spawn(move || {
        while !done.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let (shared, log, cancel) = (shared.clone(), log.clone(), done.clone());
                    std::thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        let _ = answer(stream, &shared.0, &shared.1, cancel, &log);
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => break,
            }
        }
    });
    Ok(Deployment { port, stop, visits })
}

fn answer(mut stream: TcpStream, flow: &Flow, env: &FlowEnv, cancel: Arc<AtomicBool>, log: &Mutex<Vec<Visit>>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let req = crate::core::mock_server::read_request(&mut stream)?;
    let started = Instant::now();
    let want = format!("/{}", flow.path.trim().trim_matches('/'));
    let same_path = format!("/{}", req.path.trim_matches('/')) == want;
    let headers: serde_json::Map<String, Value> = req.headers.iter().map(|(k, v)| (k.to_lowercase(), v.clone().into())).collect();
    let query: serde_json::Map<String, Value> =
        url::form_urlencoded::parse(req.query.as_bytes()).map(|(k, v)| (k.into_owned(), v.into_owned().into())).collect();
    let input = json!({
        "method": req.method,
        "query": query,
        "headers": headers,
        "body": serde_json::from_str(&req.body).unwrap_or(Value::String(req.body.clone())),
    });
    let (status, body, note) = if !same_path {
        (404, json!({"error": format!("This flow answers at {want}")}), "Another path".to_string())
    } else {
        match run(flow, env.clone(), None, input, cancel, &Mutex::new(Results::new())) {
            Ok(out) => (200, out.last().cloned().unwrap_or(Value::Null), String::new()),
            Err(e) => (500, json!({"error": e}), e),
        }
    };
    {
        let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
        log.push(Visit { at: chrono::Utc::now(), request: format!("{} {}", req.method, req.path), status, ms: started.elapsed().as_millis(), note });
        let extra = log.len().saturating_sub(200);
        log.drain(..extra);
    }
    let text = body.to_string();
    write!(
        stream,
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        if status == 200 { "OK" } else { "Error" },
        text.len()
    )?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::items::Link;
    use crate::core::mock_server::start_mock;
    use std::io::Read;

    fn env(collections: Vec<Collection>) -> FlowEnv {
        FlowEnv {
            collections,
            vars: VariableContext::default(),
            settings: AppSettings::default(),
            cookies: CookieJar::default(),
            root: std::env::temp_dir(),
        }
    }

    fn flow(kinds: Vec<BlockKind>, links: &[(usize, &str, usize)]) -> Flow {
        let blocks: Vec<Block> = kinds.into_iter().map(|kind| Block { id: Uuid::new_v4(), x: 0.0, y: 0.0, kind }).collect();
        let links = links.iter().map(|(a, p, b)| Link { from: blocks[*a].id, port: p.to_string(), to: blocks[*b].id }).collect();
        Flow { blocks, links, path: "go".into() }
    }

    fn go(flow: &Flow, env: FlowEnv, input: Value) -> (Result<Vec<Value>, String>, Results) {
        let results = Mutex::new(Results::new());
        let out = run(flow, env, None, input, Arc::default(), &results);
        (out, results.into_inner().unwrap())
    }

    #[test]
    fn values_pass_through_lists_and_conditions() {
        let f = flow(
            vec![
                BlockKind::Start,
                BlockKind::Select { path: "items".into() },
                BlockKind::ForEach,
                BlockKind::Condition { code: "value.n > 1 // big ones".into() },
                BlockKind::Evaluate { code: "{ twice: value.n * 2 }".into() },
                BlockKind::Output,
            ],
            &[(0, "out", 1), (1, "out", 2), (2, "out", 3), (3, "true", 4), (4, "out", 5)],
        );
        let (out, results) = go(&f, env(vec![]), json!({"items": [{"n": 1}, {"n": 2}, {"n": 3}]}));
        assert_eq!(out.unwrap(), [json!({"twice": 4}), json!({"twice": 6})]);
        assert_eq!(results[&f.blocks[3].id].times, 3);
        assert_eq!(select(&json!({"a": [{"b": 5}]}), "a[0].b"), Some(json!(5)));
    }

    #[test]
    fn a_circle_ends() {
        let f = flow(vec![BlockKind::Start, BlockKind::Log], &[(0, "out", 1), (1, "out", 1)]);
        assert!(go(&f, env(vec![]), Value::Null).0.unwrap_err().contains("circle"));
    }

    #[test]
    fn requests_use_the_value_and_a_deployed_flow_answers() {
        use crate::core::items::{Mock, MockAnswer};
        let mock = Mock {
            routes: vec![
                MockAnswer { path: "/users/7".into(), body: "{\"name\":\"Ann\"}".into(), ..Default::default() },
                MockAnswer { path: "/users/8".into(), status: 404, body: "{}".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        let server = start_mock(crate::core::mock_server::routes_of_mock(&mock, None, &[]), 0).unwrap();
        let mut col = Collection::new("c");
        let req = RequestDraft { url: format!("http://127.0.0.1:{}/users/{{{{id}}}}", server.port), ..Default::default() };
        let id = req.id;
        col.add_request(req);
        let f = flow(
            vec![
                BlockKind::Start,
                BlockKind::Select { path: "query".into() },
                BlockKind::Request { request_id: Some(id) },
                BlockKind::Select { path: "body.name".into() },
                BlockKind::Output,
            ],
            &[(0, "out", 1), (1, "out", 2), (2, "out", 3), (3, "out", 4)],
        );
        let (out, _) = go(&f, env(vec![col.clone()]), json!({"query": {"id": 8}}));
        assert!(out.unwrap_err().contains("404"));
        let live = deploy(f, env(vec![col]), 0).unwrap();
        let ask = |target: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", live.port)).unwrap();
            write!(s, "GET {target} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut text = String::new();
            s.read_to_string(&mut text).unwrap();
            text
        };
        assert!(ask("/go?id=7").ends_with("\"Ann\""));
        assert!(ask("/other").starts_with("HTTP/1.1 404"));
        assert_eq!(live.visits.lock().unwrap().len(), 2);
        server.stop();
    }
}
