//! OpenAPI documents: reading them, their outline and problems, turning them into collections,
//! and keeping a spec and its collection in step in both directions.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use serde_yaml::{Mapping, Value as Yaml};

use super::collection::{Collection, CollectionItem, Folder};
use super::impex::ImpexError;
use super::request::{AuthType, BodyMode, FormDataField, HttpMethod, KeyValue, RawLanguage, RequestDraft, SavedExample};

pub const METHODS: [&str; 7] = ["get", "post", "put", "patch", "delete", "head", "options"];
/// Schemas nested deeper than this are cut off, so recursive ones end.
const MAX_DEPTH: usize = 6;

/// JSON or YAML text as data.
pub fn parse(text: &str) -> Result<Value, String> {
    if text.trim_start().starts_with('{') {
        serde_json::from_str(text).map_err(|e| format!("Line {}: {e}", e.line()))
    } else {
        serde_yaml::from_str(text).map_err(|e| match e.location() {
            Some(l) => format!("Line {}: {e}", l.line()),
            None => e.to_string(),
        })
    }
}

fn parse_ordered(text: &str) -> Result<Yaml, String> {
    // YAML reads JSON too, and keeps the order of keys.
    serde_yaml::from_str(text).map_err(|e| e.to_string())
}

fn write_like(text: &str, doc: &Yaml) -> Result<String, String> {
    if text.trim_start().starts_with('{') {
        serde_json::to_string_pretty(doc).map_err(|e| e.to_string())
    } else {
        serde_yaml::to_string(doc).map_err(|e| e.to_string())
    }
}

/// The same document written as the other format, or tidied up.
pub fn convert(text: &str, to_json: bool) -> Result<String, String> {
    write_like(if to_json { "{" } else { "" }, &parse_ordered(text)?)
}

// ------------------------------------------------------------------ References

/// Follows `$ref` inside the document.
pub fn follow<'a>(root: &'a Value, mut value: &'a Value) -> &'a Value {
    for _ in 0..16 {
        let Some(target) = value.get("$ref").and_then(Value::as_str) else { return value };
        match target.strip_prefix('#').and_then(|p| root.pointer(p)) {
            Some(v) => value = v,
            None => return value,
        }
    }
    value
}

fn text_of(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_string()
}

/// Sample value of a schema.
pub fn sample(root: &Value, schema: &Value, depth: usize) -> Value {
    let schema = follow(root, schema);
    if let Some(v) = schema.get("example").or_else(|| schema.get("default")).or_else(|| schema.get("const")) {
        return v.clone();
    }
    if let Some(v) = schema.get("examples").and_then(Value::as_array).and_then(|a| a.first()) {
        return v.clone();
    }
    if let Some(v) = schema.get("enum").and_then(Value::as_array).and_then(|a| a.first()) {
        return v.clone();
    }
    if depth >= MAX_DEPTH {
        return Value::Null;
    }
    if let Some(all) = schema.get("allOf").and_then(Value::as_array) {
        let mut merged = serde_json::Map::new();
        for part in all.iter().chain(schema.get("properties").is_some().then_some(schema)) {
            let part = if std::ptr::eq(part, schema) { object_sample(root, part, depth) } else { sample(root, part, depth + 1) };
            match part {
                Value::Object(o) => merged.extend(o),
                other if merged.is_empty() && all.len() == 1 => return other,
                _ => {}
            }
        }
        return Value::Object(merged);
    }
    if let Some(first) = ["oneOf", "anyOf"].iter().find_map(|k| schema.get(k)?.as_array()?.first()) {
        return sample(root, first, depth + 1);
    }
    let kind = match schema.get("type") {
        Some(Value::String(s)) => s.as_str(),
        // OpenAPI 3.1 allows a list: ["string", "null"].
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).find(|t| *t != "null").unwrap_or("null"),
        _ if schema.get("properties").is_some() => "object",
        _ if schema.get("items").is_some() => "array",
        _ => "",
    };
    match kind {
        "object" => object_sample(root, schema, depth),
        "array" => Value::Array(schema.get("items").map(|i| sample(root, i, depth + 1)).into_iter().collect()),
        "integer" | "number" => schema.get("minimum").cloned().unwrap_or_else(|| 0.into()),
        "boolean" => true.into(),
        "null" => Value::Null,
        "string" => match schema.get("format").and_then(Value::as_str).unwrap_or_default() {
            "date-time" => "2026-01-01T00:00:00Z",
            "date" => "2026-01-01",
            "email" => "user@example.com",
            "uuid" => "00000000-0000-0000-0000-000000000000",
            "uri" | "url" => "https://example.com",
            _ => "string",
        }
        .into(),
        _ => Value::Null,
    }
}

fn object_sample(root: &Value, schema: &Value, depth: usize) -> Value {
    let props = schema.get("properties").and_then(Value::as_object);
    Value::Object(props.into_iter().flatten().map(|(k, v)| (k.clone(), sample(root, v, depth + 1))).collect())
}

fn plain(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Example of a media type, or one made from its schema.
fn media_sample(root: &Value, media: &Value) -> Value {
    if let Some(v) = media.get("example") {
        return v.clone();
    }
    if let Some(first) = media.get("examples").and_then(Value::as_object).and_then(|o| o.values().next()) {
        if let Some(v) = follow(root, first).get("value") {
            return v.clone();
        }
    }
    media.get("schema").map(|s| sample(root, s, 0)).unwrap_or_default()
}

fn body_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

// ------------------------------------------------------------------ Outline and problems

#[derive(Clone, Debug, PartialEq)]
pub struct OutlineRow {
    pub section: &'static str,
    pub label: String,
    /// Method of an operation.
    pub method: String,
    pub pointer: String,
}

fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

pub fn operation_pointer(path: &str, method: &str) -> String {
    format!("/paths/{}/{}", escape(path), method.to_lowercase())
}

pub fn outline(root: &Value) -> Vec<OutlineRow> {
    let row = |section, label: &str, method: &str, pointer: String| OutlineRow {
        section,
        label: label.into(),
        method: method.to_uppercase(),
        pointer,
    };
    let mut rows = Vec::new();
    for (key, label) in [("info", "Info"), ("servers", "Servers"), ("tags", "Tags"), ("security", "Security")] {
        if root.get(key).is_some() {
            rows.push(row("General", label, "", format!("/{key}")));
        }
    }
    for (path, method, _) in operations(root) {
        rows.push(row("Paths", &path, &method, operation_pointer(&path, &method)));
    }
    let parts = [
        ("schemas", "Schemas"),
        ("parameters", "Parameters"),
        ("requestBodies", "Request bodies"),
        ("responses", "Responses"),
        ("headers", "Headers"),
        ("examples", "Examples"),
        ("securitySchemes", "Security schemes"),
    ];
    for (key, section) in parts {
        for name in root.pointer(&format!("/components/{key}")).and_then(Value::as_object).into_iter().flatten().map(|(k, _)| k) {
            rows.push(row(section, name, "", format!("/components/{key}/{}", escape(name))));
        }
    }
    for name in root.get("definitions").and_then(Value::as_object).into_iter().flatten().map(|(k, _)| k) {
        rows.push(row("Schemas", name, "", format!("/definitions/{}", escape(name))));
    }
    rows
}

fn operations(root: &Value) -> Vec<(String, String, &Value)> {
    let mut out = Vec::new();
    for (path, item) in root.get("paths").and_then(Value::as_object).into_iter().flatten() {
        let item = follow(root, item);
        for method in METHODS {
            if let Some(op) = item.get(method) {
                out.push((path.clone(), method.to_string(), op));
            }
        }
    }
    out
}

/// Line (from 0) where the value of `pointer` starts. Works on block YAML and on indented JSON.
pub fn line_of(text: &str, pointer: &str) -> Option<usize> {
    let want: Vec<String> = pointer.split('/').skip(1).map(|p| p.replace("~1", "/").replace("~0", "~")).collect();
    // Keys above the current line, with their indentation.
    let mut open: Vec<(usize, String)> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        let (rest, indent) = match trimmed.strip_prefix("- ") {
            Some(r) => (r, indent + 2),
            None => (trimmed, indent),
        };
        let key = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split_once(q).filter(|(_, after)| after.trim_start().starts_with(':')).map(|(k, _)| k),
            Some('#') | None => None,
            Some(_) => rest.split_once(':').filter(|(_, after)| after.is_empty() || after.starts_with(' ')).map(|(k, _)| k.trim()),
        };
        let Some(key) = key else { continue };
        open.retain(|(i, _)| *i < indent);
        open.push((indent, key.to_string()));
        if open.len() == want.len() && open.iter().zip(&want).all(|((_, a), b)| a == b) {
            return Some(n);
        }
    }
    None
}

/// `$ref` on a line of the text.
pub fn ref_on_line(line: &str) -> Option<String> {
    let after = line.split_once("$ref")?.1.trim_start_matches(['"', '\'', ':', ' ']);
    let target = after.split(['"', '\'', ' ', ',', '}']).next()?;
    target.strip_prefix('#').map(str::to_string)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub error: bool,
    pub message: String,
    pub pointer: String,
}

pub fn problems(root: &Value) -> Vec<Problem> {
    let mut out = Vec::new();
    let mut add = |error, message: String, pointer: String| out.push(Problem { error, message, pointer });
    let version = text_of(root, "openapi");
    if !version.starts_with("3.") && root.get("swagger").is_none() {
        add(true, "`openapi` must name a version such as 3.0.3".into(), String::new());
    }
    for key in ["title", "version"] {
        if root.pointer(&format!("/info/{key}")).is_none() {
            add(true, format!("`info.{key}` is missing"), "/info".into());
        }
    }
    if root.get("paths").is_none() && root.get("webhooks").is_none() && root.get("components").is_none() {
        add(true, "`paths` is missing".into(), String::new());
    }
    let mut ids = BTreeSet::new();
    for (path, method, op) in operations(root) {
        let at = operation_pointer(&path, &method);
        let name = format!("{} {path}", method.to_uppercase());
        if !path.starts_with('/') {
            add(true, format!("{path}: a path must start with /"), at.clone());
        }
        let id = text_of(op, "operationId");
        if !id.is_empty() && !ids.insert(id.clone()) {
            add(true, format!("{name}: operationId “{id}” is used twice"), at.clone());
        }
        if op.get("responses").and_then(Value::as_object).is_none_or(|o| o.is_empty()) {
            add(true, format!("{name}: no responses"), at.clone());
        }
        if text_of(op, "summary").is_empty() && text_of(op, "description").is_empty() {
            add(false, format!("{name}: no summary or description"), at.clone());
        }
        let declared: BTreeSet<String> =
            parameters(root, &path, op).iter().filter(|p| text_of(p, "in") == "path").map(|p| text_of(p, "name")).collect();
        let used: BTreeSet<String> = path.split('{').skip(1).filter_map(|p| Some(p.split_once('}')?.0.to_string())).collect();
        for p in used.difference(&declared) {
            add(true, format!("{name}: path parameter “{p}” is not described"), at.clone());
        }
        for p in declared.difference(&used) {
            add(true, format!("{name}: “{p}” is not part of the path"), at.clone());
        }
    }
    fn refs(v: &Value, at: &str, root: &Value, out: &mut Vec<Problem>) {
        match v {
            Value::Object(o) => {
                if let Some(target) = o.get("$ref").and_then(Value::as_str) {
                    if target.strip_prefix('#').is_some_and(|p| root.pointer(p).is_none()) {
                        out.push(Problem { error: true, message: format!("Nothing at {target}"), pointer: at.into() });
                    }
                }
                o.iter().for_each(|(k, v)| refs(v, &format!("{at}/{}", escape(k)), root, out));
            }
            Value::Array(a) => a.iter().for_each(|v| refs(v, at, root, out)),
            _ => {}
        }
    }
    refs(root, "", root, &mut out);
    out
}

// ------------------------------------------------------------------ Spec to collection

fn parameters<'a>(root: &'a Value, path: &str, op: &'a Value) -> Vec<&'a Value> {
    let own: Vec<&Value> = op.get("parameters").and_then(Value::as_array).into_iter().flatten().map(|p| follow(root, p)).collect();
    let item = root.get("paths").and_then(|p| p.get(path)).map(|i| follow(root, i));
    let shared = item.and_then(|i| i.get("parameters")).and_then(Value::as_array).into_iter().flatten().map(|p| follow(root, p));
    let same = |a: &Value, b: &Value| a.get("name") == b.get("name") && a.get("in") == b.get("in");
    let missing: Vec<&Value> = shared.filter(|s| !own.iter().any(|o| same(o, s))).collect();
    missing.into_iter().chain(own).collect()
}

/// `/users/{id}` as Postman writes it: `/users/:id`.
fn path_with_colons(path: &str) -> String {
    let mut out = String::new();
    for (i, part) in path.split('{').enumerate() {
        match part.split_once('}') {
            Some((name, rest)) if i > 0 => out += &format!(":{name}{rest}"),
            _ if i > 0 => out += &format!("{{{part}"),
            _ => out += part,
        }
    }
    out
}

fn base_url(root: &Value) -> String {
    if let Some(server) = root.pointer("/servers/0") {
        let mut url = text_of(server, "url");
        for (name, var) in server.get("variables").and_then(Value::as_object).into_iter().flatten() {
            url = url.replace(&format!("{{{name}}}"), &text_of(var, "default"));
        }
        return url.trim_end_matches('/').to_string();
    }
    // Swagger 2.
    let host = text_of(root, "host");
    if host.is_empty() {
        return String::new();
    }
    let scheme = root.pointer("/schemes/0").and_then(Value::as_str).unwrap_or("https");
    format!("{scheme}://{host}{}", text_of(root, "basePath").trim_end_matches('/'))
}

fn request_of(root: &Value, base: &str, path: &str, method: &str, op: &Value) -> RequestDraft {
    let mut r = RequestDraft {
        method: HttpMethod::from_name(method),
        url: format!("{base}{}", path_with_colons(path)),
        description: text_of(op, "description"),
        ..Default::default()
    };
    r.name = [text_of(op, "summary"), text_of(op, "operationId")]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{} {path}", method.to_uppercase()));
    r.params.clear();
    r.headers.retain(|h| !h.key.is_empty());
    let mut form = Vec::new();
    for p in parameters(root, path, op) {
        let example = p.get("example").cloned().unwrap_or_else(|| sample(root, p.get("schema").unwrap_or(p), 0));
        let required = p.get("required").and_then(Value::as_bool).unwrap_or(false);
        let row = KeyValue { enabled: required, description: text_of(p, "description"), ..KeyValue::new(text_of(p, "name"), plain(&example)) };
        match text_of(p, "in").as_str() {
            "path" => r.path_params.push(KeyValue { enabled: true, ..row }),
            "query" => r.params.push(row),
            "header" => r.headers.push(row),
            "cookie" => r.headers.push(KeyValue { key: "Cookie".into(), value: format!("{}={}", row.key, row.value), ..row }),
            // Swagger 2.
            "body" => {
                r.body_mode = BodyMode::Raw;
                r.raw_language = RawLanguage::Json;
                r.body = body_text(&sample(root, p.get("schema").unwrap_or(&Value::Null), 0));
            }
            "formData" => form.push((row, text_of(p, "type") == "file")),
            _ => {}
        }
    }
    if let Some(content) = op.get("requestBody").map(|b| follow(root, b)).and_then(|b| b.get("content")).and_then(Value::as_object) {
        let picked = content.iter().find(|(k, _)| k.contains("json")).or_else(|| content.iter().next());
        if let Some((mime, media)) = picked {
            let example = media_sample(root, media);
            let fields = || example.as_object().into_iter().flatten().map(|(k, v)| KeyValue::new(k.clone(), plain(v)));
            if mime.contains("x-www-form-urlencoded") {
                r.body_mode = BodyMode::Urlencoded;
                r.body_urlencoded = fields().collect();
            } else if mime.contains("multipart") {
                let props = media.get("schema").map(|s| follow(root, s)).and_then(|s| s.get("properties"));
                let is_file = |k: &str| {
                    props.and_then(|p| p.get(k)).map(|p| follow(root, p)).is_some_and(|p| text_of(p, "format") == "binary")
                };
                form.extend(fields().map(|f| { let file = is_file(&f.key); (f, file) }));
            } else {
                r.body_mode = BodyMode::Raw;
                r.raw_language = RawLanguage::from_content_type(mime).unwrap_or_default();
                r.body = body_text(&example);
                if !mime.contains("json") {
                    r.headers.push(KeyValue::new("Content-Type", mime.clone()));
                }
            }
        }
    }
    if !form.is_empty() {
        r.body_mode = BodyMode::FormData;
        r.body_formdata = form
            .into_iter()
            .map(|(f, is_file)| FormDataField { is_file, ..FormDataField::text(f.key, if is_file { String::new() } else { f.value }) })
            .collect();
    }
    let request = Box::new(RequestDraft { examples: Vec::new(), ..r.clone() });
    for (status, resp) in op.get("responses").and_then(Value::as_object).into_iter().flatten() {
        let resp = follow(root, resp);
        // "2XX" stands for a whole range, "default" for every other status.
        let code = status.to_uppercase().replace('X', "0").parse().unwrap_or(500);
        let media = resp.get("content").and_then(Value::as_object).and_then(|c| {
            c.iter().find(|(k, _)| k.contains("json")).or_else(|| c.iter().next())
        });
        let old = resp.get("schema").map(|s| sample(root, s, 0));
        let (headers, body) = match (media, old) {
            (Some((mime, m)), _) => (vec![("Content-Type".to_string(), mime.clone())], body_text(&media_sample(root, m))),
            (None, Some(v)) => (vec![("Content-Type".to_string(), "application/json".to_string())], body_text(&v)),
            (None, None) => (Vec::new(), String::new()),
        };
        let name = Some(text_of(resp, "description")).filter(|d| !d.is_empty()).unwrap_or_else(|| status.clone());
        r.examples.push(SavedExample {
            id: uuid::Uuid::new_v4(),
            name,
            status: code,
            status_text: String::new(),
            headers,
            body,
            request: Some(request.clone()),
            description: String::new(),
        });
    }
    r
}

/// One request per operation, in folders by tag. The server address goes to `baseUrl`.
pub fn to_collection(text: &str) -> Result<Collection, ImpexError> {
    let root = parse(text).map_err(|e| ImpexError::Json(format!("OpenAPI: {e}")))?;
    if root.get("paths").and_then(Value::as_object).is_none() {
        return Err(ImpexError::Unsupported("not an OpenAPI document: `paths` is missing".into()));
    }
    let title = root.pointer("/info/title").and_then(Value::as_str).unwrap_or("OpenAPI import");
    let mut col = Collection::new(title);
    col.description = root.pointer("/info/description").and_then(Value::as_str).unwrap_or_default().to_string();
    let base = base_url(&root);
    let prefix = if base.is_empty() { String::new() } else { "{{baseUrl}}".to_string() };
    if !base.is_empty() {
        col.variables.push(KeyValue::new("baseUrl", base));
    }
    set_auth(&root, &mut col);
    for (path, method, op) in operations(&root) {
        let r = request_of(&root, &prefix, &path, &method, op);
        put_by_tag(&mut col, op.pointer("/tags/0").and_then(Value::as_str), r, &root);
    }
    Ok(col)
}

fn set_auth(root: &Value, col: &mut Collection) {
    let Some(name) = root.pointer("/security/0").and_then(Value::as_object).and_then(|o| o.keys().next()) else { return };
    let scheme = root.pointer(&format!("/components/securitySchemes/{}", escape(name)));
    let Some(scheme) = scheme.or_else(|| root.pointer(&format!("/securityDefinitions/{}", escape(name)))) else { return };
    let auth = &mut col.auth;
    match (text_of(scheme, "type").as_str(), text_of(scheme, "scheme").to_lowercase().as_str()) {
        ("http", "bearer") => {
            auth.auth_type = AuthType::Bearer;
            auth.token = "{{token}}".into();
        }
        ("http", "basic") | ("basic", _) => {
            auth.auth_type = AuthType::Basic;
            auth.username = "{{username}}".into();
            auth.password = "{{password}}".into();
        }
        ("apiKey", _) => {
            auth.auth_type = AuthType::ApiKey;
            super::auth_fields::set(auth, "key", text_of(scheme, "name"));
            super::auth_fields::set(auth, "value", "{{apiKey}}".into());
            super::auth_fields::set(auth, "in", text_of(scheme, "in"));
        }
        ("oauth2" | "openIdConnect", _) => auth.auth_type = AuthType::Oauth2,
        _ => {}
    }
}

fn put_by_tag(col: &mut Collection, tag: Option<&str>, r: RequestDraft, root: &Value) {
    let Some(tag) = tag else { return col.add_request(r) };
    let found = col.items.iter_mut().find_map(|i| match i {
        CollectionItem::Folder(f) if f.name == tag => Some(f),
        _ => None,
    });
    match found {
        Some(f) => f.add_request(r),
        None => {
            let mut folder = Folder::new(tag);
            let about = root.get("tags").and_then(Value::as_array).into_iter().flatten().find(|t| text_of(t, "name") == tag);
            folder.description = about.map(|t| text_of(t, "description")).unwrap_or_default();
            folder.add_request(r);
            col.add_folder(folder);
        }
    }
}

// ------------------------------------------------------------------ Matching both sides

/// `/users/:id`, `/users/{id}` and `/users/{{userId}}` are the same path.
fn path_shape(url: &str) -> String {
    let after_host = match url.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("/", |i| &rest[i..]),
        // A leading variable holds the address.
        None => match url.strip_prefix("{{").and_then(|u| u.split_once("}}")) {
            Some((_, rest)) => rest,
            None => url,
        },
    };
    let path = after_host.split(['?', '#']).next().unwrap_or_default();
    let parts = path.split('/').filter(|p| !p.is_empty()).map(|p| if p.starts_with([':', '{']) { "{}" } else { p });
    format!("/{}", parts.collect::<Vec<_>>().join("/"))
}

/// Path of the server address, which a request may write out: `/v1` of `https://a.com/v1`.
fn same_operation(r: &RequestDraft, method: HttpMethod, shape: &str, prefix: &str) -> bool {
    let own = path_shape(&r.url);
    r.method == method && (own == shape || (!prefix.is_empty() && own == format!("{prefix}{shape}")))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Changed,
    Removed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub kind: ChangeKind,
    pub method: String,
    pub path: String,
    /// What differs, in words.
    pub details: Vec<String>,
}

impl Change {
    pub fn key(&self) -> String {
        format!("{} {}", self.method, self.path)
    }
}

fn requests(col: &Collection) -> Vec<&RequestDraft> {
    fn walk<'a>(items: &'a [CollectionItem], out: &mut Vec<&'a RequestDraft>) {
        for i in items {
            match i {
                CollectionItem::Request(r) => out.push(r),
                CollectionItem::Folder(f) => walk(&f.items, out),
            }
        }
    }
    let mut out = Vec::new();
    walk(&col.items, &mut out);
    out
}

fn names(rows: &[KeyValue]) -> BTreeSet<String> {
    rows.iter().filter(|r| !r.key.trim().is_empty()).map(|r| r.key.trim().to_string()).collect()
}

/// Shape of a JSON body: its keys, not its values.
fn body_keys(body: &str) -> Option<BTreeSet<String>> {
    fn walk(v: &Value, at: &str, out: &mut BTreeSet<String>) {
        match v {
            Value::Object(o) => o.iter().for_each(|(k, v)| {
                let key = if at.is_empty() { k.clone() } else { format!("{at}.{k}") };
                walk(v, &key, out);
                out.insert(key);
            }),
            Value::Array(a) => a.iter().for_each(|v| walk(v, at, out)),
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    walk(&serde_json::from_str(body).ok()?, "", &mut out);
    Some(out)
}

fn list_difference(what: &str, from: &BTreeSet<String>, to: &BTreeSet<String>, out: &mut Vec<String>) {
    let join = |s: Vec<&String>| s.into_iter().cloned().collect::<Vec<_>>().join(", ");
    let (new, gone) = (to.difference(from).collect::<Vec<_>>(), from.difference(to).collect::<Vec<_>>());
    if !new.is_empty() {
        out.push(format!("New {what}: {}", join(new)));
    }
    if !gone.is_empty() {
        out.push(format!("Removed {what}: {}", join(gone)));
    }
}

/// How `to` differs from `from`, as far as a spec describes a request.
fn differences(from: &RequestDraft, to: &RequestDraft) -> Vec<String> {
    let mut out = Vec::new();
    list_difference("query parameters", &names(&from.params), &names(&to.params), &mut out);
    // Content-Type and login headers follow from other settings.
    let headers = |r: &RequestDraft| -> BTreeSet<String> {
        names(&r.headers)
            .into_iter()
            .map(|h| h.to_lowercase())
            .filter(|h| !["content-type", "accept", "authorization", "cookie", "user-agent"].contains(&h.as_str()))
            .collect()
    };
    list_difference("headers", &headers(from), &headers(to), &mut out);
    if from.body_mode != to.body_mode {
        out.push("Another type of body".into());
    } else {
        match to.body_mode {
            BodyMode::Raw => {
                if let (Some(a), Some(b)) = (body_keys(&from.body), body_keys(&to.body)) {
                    list_difference("body fields", &a, &b, &mut out);
                }
            }
            BodyMode::Urlencoded => list_difference("body fields", &names(&from.body_urlencoded), &names(&to.body_urlencoded), &mut out),
            BodyMode::FormData => {
                let keys = |r: &RequestDraft| r.body_formdata.iter().filter(|f| !f.key.is_empty()).map(|f| f.key.clone()).collect();
                list_difference("body fields", &keys(from), &keys(to), &mut out);
            }
            _ => {}
        }
    }
    out
}

struct Pair {
    path: String,
    prefix: String,
    /// The request as the spec describes it.
    wanted: RequestDraft,
    tag: Option<String>,
}

fn pairs(root: &Value) -> Vec<Pair> {
    let base = base_url(root);
    let prefix = base.split_once("://").and_then(|(_, r)| r.find('/').map(|i| r[i..].to_string())).unwrap_or_default();
    operations(root)
        .into_iter()
        .map(|(path, method, op)| Pair {
            wanted: request_of(root, if base.is_empty() { "" } else { "{{baseUrl}}" }, &path, &method, op),
            tag: op.pointer("/tags/0").and_then(Value::as_str).map(str::to_string),
            prefix: prefix.clone(),
            path,
        })
        .collect()
}

impl Pair {
    fn is(&self, r: &RequestDraft) -> bool {
        same_operation(r, self.wanted.method, &path_shape(&self.path), &self.prefix)
    }
}

/// What the collection needs to match the spec.
pub fn compare(text: &str, col: &Collection) -> Result<Vec<Change>, String> {
    let root = parse(text)?;
    let pairs = pairs(&root);
    let have = requests(col);
    let mut out = Vec::new();
    for p in &pairs {
        let method = p.wanted.method.as_str().to_string();
        match have.iter().find(|r| p.is(r)) {
            None => out.push(Change { kind: ChangeKind::Added, method, path: p.path.clone(), details: vec![p.wanted.name.clone()] }),
            Some(r) => {
                let details = differences(r, &p.wanted);
                if !details.is_empty() {
                    out.push(Change { kind: ChangeKind::Changed, method, path: p.path.clone(), details });
                }
            }
        }
    }
    for r in have.iter().filter(|r| !r.url.trim().is_empty() && !pairs.iter().any(|p| p.is(r))) {
        out.push(Change {
            kind: ChangeKind::Removed,
            method: r.method.as_str().into(),
            path: path_shape(&r.url).replace("{}", ":param"),
            details: vec![r.name.clone()],
        });
    }
    Ok(out)
}

/// Rows of the spec, with the values the user already filled in.
fn merge_rows(have: &[KeyValue], want: &[KeyValue]) -> Vec<KeyValue> {
    want.iter()
        .map(|w| match have.iter().find(|h| h.key.eq_ignore_ascii_case(&w.key)) {
            Some(h) => KeyValue { description: if w.description.is_empty() { h.description.clone() } else { w.description.clone() }, ..h.clone() },
            None => w.clone(),
        })
        .collect()
}

fn merge_json(have: &Value, want: &Value) -> Value {
    match (have, want) {
        (Value::Object(h), Value::Object(w)) => {
            Value::Object(w.iter().map(|(k, v)| (k.clone(), h.get(k).map_or_else(|| v.clone(), |o| merge_json(o, v)))).collect())
        }
        (Value::Array(h), Value::Array(w)) if !h.is_empty() && !w.is_empty() => Value::Array(h.iter().map(|x| merge_json(x, &w[0])).collect()),
        (h, w) if std::mem::discriminant(h) == std::mem::discriminant(w) => h.clone(),
        (_, w) => w.clone(),
    }
}

/// Applies the picked changes (by [`Change::key`]) to the collection. Scripts, tests, auth and
/// filled-in values stay.
pub fn apply(text: &str, col: &mut Collection, picked: &BTreeSet<String>) -> Result<usize, String> {
    let root = parse(text)?;
    let changes = compare(text, col)?;
    let pairs = pairs(&root);
    let mut done = 0;
    if !col.variables.iter().any(|v| v.key == "baseUrl") && !base_url(&root).is_empty() {
        col.variables.push(KeyValue::new("baseUrl", base_url(&root)));
    }
    for c in changes.iter().filter(|c| picked.contains(&c.key())) {
        let pair = pairs.iter().find(|p| p.path == c.path && p.wanted.method.as_str() == c.method);
        match (c.kind, pair) {
            (ChangeKind::Added, Some(p)) => put_by_tag(col, p.tag.as_deref(), p.wanted.clone(), &root),
            (ChangeKind::Changed, Some(p)) => {
                let Some(id) = requests(col).iter().find(|r| p.is(r)).map(|r| r.id) else { continue };
                let Some(r) = col.find_request_mut(id) else { continue };
                let w = &p.wanted;
                let own_headers: Vec<KeyValue> = r
                    .headers
                    .iter()
                    .filter(|h| ["content-type", "accept", "authorization", "cookie", "user-agent"].contains(&h.key.to_lowercase().as_str()))
                    .filter(|h| !w.headers.iter().any(|x| x.key.eq_ignore_ascii_case(&h.key)))
                    .cloned()
                    .collect();
                r.headers = merge_rows(&r.headers, &w.headers);
                r.headers.extend(own_headers);
                r.params = merge_rows(&r.params, &w.params);
                r.url = r.url.split('?').next().unwrap_or_default().to_string();
                match (serde_json::from_str::<Value>(&r.body), serde_json::from_str::<Value>(&w.body)) {
                    (Ok(have), Ok(want)) if r.body_mode == BodyMode::Raw && w.body_mode == BodyMode::Raw => {
                        r.body = body_text(&merge_json(&have, &want));
                    }
                    _ if w.body_mode == BodyMode::Raw => r.body.clone_from(&w.body),
                    _ => {}
                }
                r.body_urlencoded = merge_rows(&r.body_urlencoded, &w.body_urlencoded);
                let old = std::mem::take(&mut r.body_formdata);
                r.body_formdata =
                    w.body_formdata.iter().map(|f| old.iter().find(|o| o.key == f.key).cloned().unwrap_or_else(|| f.clone())).collect();
                r.body_mode = w.body_mode;
                r.raw_language = w.raw_language;
            }
            (ChangeKind::Removed, _) => {
                fn drop_from(items: &mut Vec<CollectionItem>, id: uuid::Uuid) {
                    items.retain(|i| !matches!(i, CollectionItem::Request(r) if r.id == id));
                    items.iter_mut().for_each(|i| if let CollectionItem::Folder(f) = i { drop_from(&mut f.items, id) });
                }
                let gone = requests(col)
                    .iter()
                    .find(|r| r.method.as_str() == c.method && path_shape(&r.url).replace("{}", ":param") == c.path)
                    .map(|r| r.id);
                let Some(id) = gone else { continue };
                drop_from(&mut col.items, id);
            }
            _ => continue,
        }
        done += 1;
    }
    Ok(done)
}

/// Adds the endpoints a collection lacks. Returns how many were added and how many were there.
pub fn add_missing(text: &str, col: &mut Collection) -> Result<(usize, usize), ImpexError> {
    let root = parse(text).map_err(ImpexError::Json)?;
    let all = operations(&root).len();
    let missing: BTreeSet<String> = compare(text, col)
        .map_err(ImpexError::Json)?
        .iter()
        .filter(|c| c.kind == ChangeKind::Added)
        .map(Change::key)
        .collect();
    let added = apply(text, col, &missing).map_err(ImpexError::Json)?;
    Ok((added, all - added))
}

// ------------------------------------------------------------------ Collection to spec

fn y(s: &str) -> Yaml {
    Yaml::String(s.into())
}

fn get_or_new<'a>(at: &'a mut Yaml, key: &str) -> &'a mut Yaml {
    if !at.is_mapping() {
        *at = Yaml::Mapping(Mapping::new());
    }
    let map = at.as_mapping_mut().expect("made above");
    map.entry(y(key)).or_insert_with(|| Yaml::Mapping(Mapping::new()))
}

/// Schema of a sample value.
fn schema_of(v: &Value) -> Value {
    use serde_json::json;
    match v {
        Value::Object(o) => json!({"type": "object", "properties": o.iter().map(|(k, v)| (k.clone(), schema_of(v))).collect::<serde_json::Map<_, _>>()}),
        Value::Array(a) => json!({"type": "array", "items": a.first().map(schema_of).unwrap_or(json!({}))}),
        Value::String(_) => json!({"type": "string"}),
        Value::Bool(_) => json!({"type": "boolean"}),
        Value::Number(n) if n.is_f64() => json!({"type": "number"}),
        Value::Number(_) => json!({"type": "integer"}),
        Value::Null => json!({}),
    }
}

fn operation_of(r: &RequestDraft, tag: Option<&str>) -> (String, Value) {
    use serde_json::json;
    let shown = r.url.split("://").last().unwrap_or(&r.url);
    let path = if r.url.contains("://") {
        shown.find('/').map_or("/", |i| &shown[i..])
    } else {
        r.url.strip_prefix("{{").and_then(|u| u.split_once("}}")).map_or(r.url.as_str(), |(_, p)| p)
    };
    let mut in_path = Vec::new();
    let parts: Vec<String> = path
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .split('/')
        .filter(|p| !p.is_empty())
        .map(|p| match p.strip_prefix(':').or_else(|| p.strip_prefix("{{").and_then(|p| p.strip_suffix("}}"))) {
            Some(name) => {
                in_path.push(name.to_string());
                format!("{{{name}}}")
            }
            None => p.to_string(),
        })
        .collect();
    let field = |k: &KeyValue, place: &str| {
        let mut p = json!({"name": k.key, "in": place, "schema": {"type": "string"}});
        if place == "path" {
            p["required"] = true.into();
        }
        if !k.description.is_empty() {
            p["description"] = k.description.clone().into();
        }
        if !k.value.is_empty() && !k.value.contains("{{") {
            p["example"] = k.value.clone().into();
        }
        p
    };
    let mut params: Vec<Value> = in_path
        .iter()
        .map(|n| field(&r.path_params.iter().find(|p| p.key == *n).cloned().unwrap_or_else(|| KeyValue::new(n.clone(), "")), "path"))
        .collect();
    params.extend(r.params.iter().filter(|p| !p.key.is_empty()).map(|p| field(p, "query")));
    let skip = ["content-type", "accept", "authorization", "cookie", "user-agent"];
    params.extend(r.headers.iter().filter(|h| !h.key.is_empty() && !skip.contains(&h.key.to_lowercase().as_str())).map(|h| field(h, "header")));
    let mut op = json!({"summary": r.name});
    if !r.description.is_empty() {
        op["description"] = r.description.clone().into();
    }
    if let Some(t) = tag {
        op["tags"] = json!([t]);
    }
    if !params.is_empty() {
        op["parameters"] = params.into();
    }
    let text_fields = |keys: Vec<String>| {
        let props: serde_json::Map<String, Value> = keys.into_iter().map(|k| (k, json!({"type": "string"}))).collect();
        json!({"schema": {"type": "object", "properties": props}})
    };
    let content = match r.body_mode {
        BodyMode::Raw if !r.body.trim().is_empty() => match serde_json::from_str::<Value>(&r.body) {
            Ok(v) => Some(json!({"application/json": {"schema": schema_of(&v), "example": v}})),
            Err(_) => Some(json!({r.raw_language.content_type(): {"schema": {"type": "string"}, "example": r.body}})),
        },
        BodyMode::Urlencoded => Some(json!({"application/x-www-form-urlencoded": text_fields(r.body_urlencoded.iter().map(|f| f.key.clone()).filter(|k| !k.is_empty()).collect())})),
        BodyMode::FormData => Some(json!({"multipart/form-data": text_fields(r.body_formdata.iter().map(|f| f.key.clone()).filter(|k| !k.is_empty()).collect())})),
        _ => None,
    };
    if let Some(c) = content {
        op["requestBody"] = json!({"content": c});
    }
    let mut responses = serde_json::Map::new();
    for e in &r.examples {
        let mut one = json!({"description": if e.name.is_empty() { "Response" } else { &e.name }});
        if let Ok(v) = serde_json::from_str::<Value>(&e.body) {
            one["content"] = json!({"application/json": {"schema": schema_of(&v), "example": v}});
        }
        responses.entry(e.status.to_string()).or_insert(one);
    }
    if responses.is_empty() {
        responses.insert("200".into(), json!({"description": "Successful response"}));
    }
    op["responses"] = Value::Object(responses);
    (format!("/{}", parts.join("/")), op)
}

fn tags_of(col: &Collection) -> BTreeMap<uuid::Uuid, String> {
    fn walk(items: &[CollectionItem], tag: Option<&str>, out: &mut BTreeMap<uuid::Uuid, String>) {
        for i in items {
            match i {
                CollectionItem::Folder(f) => walk(&f.items, Some(tag.unwrap_or(&f.name)), out),
                CollectionItem::Request(r) => {
                    if let Some(t) = tag {
                        out.insert(r.id, t.to_string());
                    }
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(&col.items, None, &mut out);
    out
}

/// Writes requests the spec lacks into it, updates the picked ones and drops removed operations.
/// `picked` holds keys of [`compare`]; here "Added" means missing in the collection.
pub fn update_from_collection(text: &str, col: &Collection, picked: &BTreeSet<String>) -> Result<String, String> {
    let root = parse(text)?;
    let mut doc = parse_ordered(text)?;
    let (pairs, tags) = (pairs(&root), tags_of(col));
    for c in compare(text, col)?.iter().filter(|c| picked.contains(&c.key())) {
        let method = c.method.to_lowercase();
        if c.kind == ChangeKind::Added {
            if let Some(item) = get_or_new(&mut doc, "paths").get_mut(c.path.as_str()).and_then(Yaml::as_mapping_mut) {
                item.remove(y(&method));
                if item.is_empty() {
                    if let Some(paths) = get_or_new(&mut doc, "paths").as_mapping_mut() {
                        paths.remove(y(&c.path));
                    }
                }
            }
            continue;
        }
        let pair = pairs.iter().find(|p| p.path == c.path && p.wanted.method.as_str() == c.method);
        let request = requests(col).into_iter().find(|r| match (c.kind, pair) {
            (ChangeKind::Changed, Some(p)) => p.is(r),
            _ => r.method.as_str() == c.method && path_shape(&r.url).replace("{}", ":param") == c.path,
        });
        let Some(r) = request else { continue };
        let (path, new) = operation_of(r, tags.get(&r.id).map(String::as_str));
        let at = get_or_new(get_or_new(&mut doc, "paths"), pair.map_or(path.as_str(), |p| p.path.as_str()));
        let new = serde_yaml::to_value(new).map_err(|e| e.to_string())?;
        if c.kind == ChangeKind::Removed {
            if let Some(m) = at.as_mapping_mut() {
                m.insert(y(&method), new);
            }
            continue;
        }
        // Responses and the ids of an operation are not derived from the request.
        let op = get_or_new(at, &method);
        for key in ["parameters", "requestBody"] {
            if let (Some(op), value) = (op.as_mapping_mut(), new.get(key).cloned()) {
                match value {
                    Some(v) => op.insert(y(key), v),
                    None => op.remove(y(key)),
                };
            }
        }
    }
    write_like(text, &doc)
}

/// Spec made from a collection.
pub fn from_collection(col: &Collection) -> Result<String, String> {
    let base = col.variables.iter().find(|v| v.key.eq_ignore_ascii_case("baseUrl")).map(|v| v.value.clone()).unwrap_or_default();
    let mut text = format!(
        "openapi: 3.0.3\ninfo:\n  title: {}\n  version: 1.0.0\n",
        serde_json::to_string(&col.name).map_err(|e| e.to_string())?
    );
    if !base.is_empty() {
        text += &format!("servers:\n  - url: {}\n", serde_json::to_string(&base).map_err(|e| e.to_string())?);
    }
    text += "paths: {}\n";
    let all: BTreeSet<String> = compare(&text, col)?.iter().map(Change::key).collect();
    update_from_collection(&text, col, &all)
}

// ------------------------------------------------------------------ Visual editor

/// One operation as a form shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OperationForm {
    pub method: String,
    pub path: String,
    pub summary: String,
    pub description: String,
    pub operation_id: String,
    pub tags: String,
    pub parameters: Vec<ParamForm>,
    pub body_type: String,
    /// Schema as JSON.
    pub body_schema: String,
    pub responses: Vec<ResponseForm>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParamForm {
    pub name: String,
    pub place: String,
    pub kind: String,
    pub required: bool,
    pub description: String,
    /// Kept as it is when the parameter is a `$ref`.
    pub reference: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResponseForm {
    pub status: String,
    pub description: String,
    pub content_type: String,
    pub schema: String,
    pub reference: String,
}

fn schema_text(media: Option<(&String, &Value)>) -> (String, String) {
    let Some((mime, m)) = media else { return Default::default() };
    (mime.clone(), m.get("schema").map(body_text).unwrap_or_default())
}

pub fn read_operation(root: &Value, path: &str, method: &str) -> Option<OperationForm> {
    let op = root.get("paths")?.get(path)?.get(method.to_lowercase())?;
    let first = |v: &'_ Value| -> (String, String) { schema_text(v.get("content").and_then(Value::as_object).and_then(|c| c.iter().next())) };
    let (body_type, body_schema) = op.get("requestBody").map(|b| first(follow(root, b))).unwrap_or_default();
    Some(OperationForm {
        method: method.to_uppercase(),
        path: path.into(),
        summary: text_of(op, "summary"),
        description: text_of(op, "description"),
        operation_id: text_of(op, "operationId"),
        tags: op.get("tags").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
        parameters: op
            .get("parameters")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|p| {
                let real = follow(root, p);
                ParamForm {
                    name: text_of(real, "name"),
                    place: text_of(real, "in"),
                    kind: real.get("schema").map(|s| text_of(follow(root, s), "type")).unwrap_or_default(),
                    required: real.get("required").and_then(Value::as_bool).unwrap_or(false),
                    description: text_of(real, "description"),
                    reference: text_of(p, "$ref"),
                }
            })
            .collect(),
        body_type,
        body_schema,
        responses: op
            .get("responses")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(status, r)| {
                let real = follow(root, r);
                let (content_type, schema) = first(real);
                ResponseForm { status: status.clone(), description: text_of(real, "description"), content_type, schema, reference: text_of(r, "$ref") }
            })
            .collect(),
    })
}

/// Writes the form back. `old` is where the operation was; `None` adds a new one. Everything the
/// form does not show stays in place.
pub fn write_operation(text: &str, old: Option<(&str, &str)>, form: &OperationForm) -> Result<String, String> {
    let path = form.path.trim();
    if !path.starts_with('/') {
        return Err("The path must start with /".into());
    }
    let method = form.method.to_lowercase();
    let mut doc = parse_ordered(text)?;
    let before = doc.clone();
    let paths = get_or_new(&mut doc, "paths");
    let moved = old.is_none_or(|(p, m)| p != path || m.to_lowercase() != method);
    if moved && paths.get(path).and_then(|p| p.get(method.as_str())).is_some() {
        return Err(format!("{} {path} already exists", form.method));
    }
    let mut op = Yaml::Mapping(Mapping::new());
    if let Some((p, m)) = old {
        let m = m.to_lowercase();
        op = paths.get(p).and_then(|i| i.get(m.as_str())).cloned().unwrap_or(op);
        if moved {
            if let Some(item) = paths.get_mut(p).and_then(Yaml::as_mapping_mut) {
                item.remove(y(&m));
                if item.is_empty() {
                    paths.as_mapping_mut().map(|all| all.remove(y(p)));
                }
            }
        }
    }
    let map = op.as_mapping_mut().ok_or("The operation is not an object")?;
    let mut put = |key: &str, value: Option<Yaml>| {
        match value {
            Some(v) => map.insert(y(key), v),
            None => map.remove(y(key)),
        };
    };
    let words = |s: &str| (!s.trim().is_empty()).then(|| y(s.trim()));
    put("tags", {
        let tags: Vec<Yaml> = form.tags.split(',').map(str::trim).filter(|t| !t.is_empty()).map(y).collect();
        (!tags.is_empty()).then_some(Yaml::Sequence(tags))
    });
    put("summary", words(&form.summary));
    put("description", words(&form.description));
    put("operationId", words(&form.operation_id));

    let at = |key: &str| -> Option<Yaml> {
        let (p, m) = old?;
        before.get("paths")?.get(p)?.get(m.to_lowercase().as_str())?.get(key).cloned()
    };
    let old_params: Vec<Yaml> = at("parameters").and_then(|p| p.as_sequence().cloned()).unwrap_or_default();
    let mut params = Vec::new();
    for p in form.parameters.iter().filter(|p| !p.name.trim().is_empty() || !p.reference.is_empty()) {
        if !p.reference.is_empty() {
            params.push(serde_yaml::to_value(BTreeMap::from([("$ref", &p.reference)])).map_err(|e| e.to_string())?);
            continue;
        }
        let same = |o: &&Yaml| o.get("name").and_then(Yaml::as_str) == Some(p.name.trim()) && o.get("in").and_then(Yaml::as_str) == Some(&p.place);
        let mut new = old_params.iter().find(same).cloned().unwrap_or(Yaml::Mapping(Mapping::new()));
        let m = new.as_mapping_mut().ok_or("A parameter is not an object")?;
        m.insert(y("name"), y(p.name.trim()));
        m.insert(y("in"), y(&p.place));
        if p.required || p.place == "path" {
            m.insert(y("required"), true.into());
        } else {
            m.remove(y("required"));
        }
        match words(&p.description) {
            Some(d) => m.insert(y("description"), d),
            None => m.remove(y("description")),
        };
        let kind = if p.kind.is_empty() { "string" } else { &p.kind };
        let schema = get_or_new(&mut new, "schema");
        // A `$ref` or a combined schema has no type of its own to change.
        if schema.get("$ref").is_none() && !p.kind.is_empty() || schema.as_mapping().is_some_and(Mapping::is_empty) {
            schema.as_mapping_mut().map(|s| s.insert(y("type"), y(kind)));
        }
        params.push(new);
    }
    put("parameters", (!params.is_empty()).then_some(Yaml::Sequence(params)));

    let content = |old: Option<Yaml>, mime: &str, schema: &str| -> Result<Yaml, String> {
        let mut holder = old.filter(|o| o.get("$ref").is_none()).unwrap_or(Yaml::Mapping(Mapping::new()));
        let mime = if mime.trim().is_empty() { "application/json" } else { mime.trim() };
        let schema: Yaml = serde_yaml::from_str(schema).map_err(|e| format!("The schema is not valid: {e}"))?;
        let all = get_or_new(&mut holder, "content");
        let first = all.as_mapping().and_then(|m| m.keys().next().cloned());
        if let (Some(m), Some(first)) = (all.as_mapping_mut(), first.filter(|f| f.as_str() != Some(mime))) {
            let moved = m.remove(&first).unwrap_or(Yaml::Mapping(Mapping::new()));
            m.insert(y(mime), moved);
        }
        let media = get_or_new(all, mime);
        media.as_mapping_mut().map(|m| m.insert(y("schema"), schema));
        Ok(holder)
    };
    let old_body = at("requestBody");
    put("requestBody", match (form.body_schema.trim(), &old_body) {
        ("", _) => None,
        (_, Some(b)) if b.get("$ref").is_some() && form.body_type == "$ref" => old_body.clone(),
        (schema, _) => Some(content(old_body.clone(), &form.body_type, schema)?),
    });
    let old_responses = at("responses");
    let mut responses = Mapping::new();
    for r in form.responses.iter().filter(|r| !r.status.trim().is_empty()) {
        let key = y(r.status.trim());
        if !r.reference.is_empty() {
            responses.insert(key, serde_yaml::to_value(BTreeMap::from([("$ref", &r.reference)])).map_err(|e| e.to_string())?);
            continue;
        }
        // An unquoted 200 is a number in YAML.
        let number = r.status.trim().parse::<u64>().ok();
        let same = old_responses.as_ref().and_then(|o| o.get(r.status.trim()).or_else(|| number.and_then(|n| o.get(Yaml::from(n))))).cloned();
        let mut new = if r.schema.trim().is_empty() {
            let mut s = same.unwrap_or(Yaml::Mapping(Mapping::new()));
            s.as_mapping_mut().map(|m| m.remove(y("content")));
            s
        } else {
            content(same, &r.content_type, &r.schema)?
        };
        let about = if r.description.trim().is_empty() { "Response" } else { r.description.trim() };
        new.as_mapping_mut().map(|m| m.insert(y("description"), y(about)));
        responses.insert(key, new);
    }
    put("responses", Some(Yaml::Mapping(responses)));
    let item = get_or_new(get_or_new(&mut doc, "paths"), path);
    item.as_mapping_mut().map(|m| m.insert(y(&method), op));
    write_like(text, &doc)
}

pub fn remove_operation(text: &str, path: &str, method: &str) -> Result<String, String> {
    let mut doc = parse_ordered(text)?;
    if let Some(paths) = doc.get_mut("paths").and_then(Yaml::as_mapping_mut) {
        if let Some(item) = paths.get_mut(y(path)).and_then(Yaml::as_mapping_mut) {
            item.remove(y(&method.to_lowercase()));
            if item.is_empty() {
                paths.remove(y(path));
            }
        }
    }
    write_like(text, &doc)
}

pub const STARTER: &str = "openapi: 3.0.3
info:
  title: New API
  version: 1.0.0
servers:
  - url: https://api.example.com
paths:
  /users/{id}:
    get:
      summary: Get a user
      parameters:
        - name: id
          in: path
          required: true
          schema:
            type: string
      responses:
        '200':
          description: The user
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/User'
components:
  schemas:
    User:
      type: object
      properties:
        id:
          type: string
        name:
          type: string
";

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = r##"
openapi: 3.0.3
info: {title: Shop, version: "1"}
servers: [{url: "https://api.shop.com/v1"}]
security: [{key: []}]
paths:
  /orders/{id}:
    parameters:
      - {name: id, in: path, required: true, schema: {type: integer}}
    get:
      tags: [Orders]
      summary: One order
      parameters:
        - {name: full, in: query, schema: {type: boolean}, description: With items}
      responses:
        '200':
          description: Found
          content: {application/json: {schema: {$ref: '#/components/schemas/Order'}}}
  /orders:
    post:
      tags: [Orders]
      requestBody:
        content: {application/json: {schema: {$ref: '#/components/schemas/Order'}}}
      responses: {'201': {description: Made}}
components:
  securitySchemes: {key: {type: apiKey, in: header, name: X-Key}}
  schemas:
    Order:
      type: object
      properties:
        id: {type: integer}
        state: {type: string, enum: [open, paid]}
        parent: {$ref: '#/components/schemas/Order'}
"##;

    fn all(changes: &[Change]) -> BTreeSet<String> {
        changes.iter().map(Change::key).collect()
    }

    #[test]
    fn a_spec_becomes_a_full_collection() {
        let col = to_collection(SPEC).unwrap();
        assert_eq!(col.variables[0].value, "https://api.shop.com/v1");
        assert_eq!(col.auth.auth_type, AuthType::ApiKey);
        let CollectionItem::Folder(f) = &col.items[0] else { panic!("a folder per tag") };
        assert_eq!((f.name.as_str(), f.items.len()), ("Orders", 2));
        let r = requests(&col).into_iter().find(|r| r.name == "One order").unwrap();
        assert_eq!(r.url, "{{baseUrl}}/orders/:id");
        assert_eq!((r.params[0].key.as_str(), r.params[0].enabled), ("full", false));
        assert_eq!(r.path_params[0].key, "id");
        assert!(r.examples[0].body.contains("\"state\": \"open\""));
        assert!(compare(SPEC, &col).unwrap().is_empty(), "a fresh collection matches its spec");
    }

    #[test]
    fn changes_reach_the_collection_without_losing_edits() {
        let mut col = to_collection(SPEC).unwrap();
        let id = requests(&col).iter().find(|r| r.method == HttpMethod::Post).unwrap().id;
        let r = col.find_request_mut(id).unwrap();
        r.test_script = "keep".into();
        r.body = r#"{"id": 77, "state": "paid", "parent": null}"#.into();
        let newer = SPEC.replace("        id: {type: integer}\n", "        id: {type: integer}\n        note: {type: string}\n").replace("  /orders/{id}:", "  /bills/{id}:");
        let changes = compare(&newer, &col).unwrap();
        let kinds: Vec<_> = changes.iter().map(|c| (c.kind, c.key())).collect();
        assert!(kinds.contains(&(ChangeKind::Added, "GET /bills/{id}".into())));
        assert!(kinds.contains(&(ChangeKind::Changed, "POST /orders".into())));
        assert!(kinds.contains(&(ChangeKind::Removed, "GET /orders/:param".into())));
        apply(&newer, &mut col, &all(&changes)).unwrap();
        assert!(compare(&newer, &col).unwrap().is_empty());
        let r = col.find_request_mut(id).unwrap();
        assert_eq!(r.test_script, "keep");
        assert!(r.body.contains("77") && r.body.contains("note"));
    }

    #[test]
    fn changes_reach_the_spec() {
        let mut col = to_collection(SPEC).unwrap();
        col.add_request(RequestDraft { name: "Ping".into(), url: "{{baseUrl}}/ping?x=1".into(), ..Default::default() });
        let id = requests(&col).iter().find(|r| r.name == "One order").unwrap().id;
        col.find_request_mut(id).unwrap().params.push(KeyValue::new("lang", "en"));
        let changes = compare(SPEC, &col).unwrap();
        let text = update_from_collection(SPEC, &col, &all(&changes)).unwrap();
        assert!(compare(&text, &col).unwrap().is_empty(), "{text}");
        assert!(text.contains("/ping") && text.contains("lang"));
        assert!(text.contains("description: Found"), "responses stay");
        let made = from_collection(&col).unwrap();
        assert!(compare(&made, &col).unwrap().is_empty(), "{made}");
    }

    #[test]
    fn outline_rows_lead_to_their_line() {
        let root = parse(STARTER).unwrap();
        let rows = outline(&root);
        let line = |label: &str| {
            let row = rows.iter().find(|r| r.label == label).unwrap();
            STARTER.lines().nth(line_of(STARTER, &row.pointer).unwrap()).unwrap().trim().to_string()
        };
        assert_eq!(line("User"), "User:");
        assert_eq!(line("/users/{id}"), "get:");
        let json = convert(STARTER, true).unwrap();
        let at = line_of(&json, "/components/schemas/User").unwrap();
        assert!(json.lines().nth(at).unwrap().contains("\"User\""));
        assert!(json.find("\"openapi\"").unwrap() < json.find("\"info\"").unwrap(), "the order of keys stays");
        assert_eq!(ref_on_line("  $ref: '#/components/schemas/User'").unwrap(), "/components/schemas/User");
        assert!(problems(&root).is_empty());
        let broken = STARTER.replace("schemas/User'", "schemas/Usr'").replace("name: id", "name: key");
        let found: Vec<String> = problems(&parse(&broken).unwrap()).into_iter().map(|p| p.message).collect();
        assert_eq!(found.len(), 3, "{found:?}");
    }

    #[test]
    fn the_form_changes_only_what_it_shows() {
        let text = STARTER.replace("      summary: Get a user\n", "      summary: Get a user\n      x-owner: ann\n");
        let mut form = read_operation(&parse(&text).unwrap(), "/users/{id}", "get").unwrap();
        assert_eq!(form.parameters[0].kind, "string");
        form.path = "/people/{id}".into();
        form.summary = "Get a person".into();
        form.parameters.push(ParamForm { name: "lang".into(), place: "query".into(), kind: "string".into(), ..Default::default() });
        form.responses.push(ResponseForm { status: "404".into(), description: "Gone".into(), ..Default::default() });
        let new = write_operation(&text, Some(("/users/{id}", "get")), &form).unwrap();
        let root = parse(&new).unwrap();
        assert!(new.contains("x-owner: ann") && !new.contains("/users/{id}"));
        assert_eq!(read_operation(&root, "/people/{id}", "get").unwrap(), form);
        assert!(problems(&root).is_empty(), "{:?}", problems(&root));
        assert!(write_operation(&new, None, &form).unwrap_err().contains("already exists"));
        assert!(!remove_operation(&new, "/people/{id}", "get").unwrap().contains("/people"));
    }
}
