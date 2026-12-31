//! GraphQL schema introspection fetcher, parser, and operation snippet generator.

use serde_json::{json, Value};

pub const INTROSPECTION_QUERY: &str = r#"query IntrospectionQuery {
  __schema {
    queryType { name }
    mutationType { name }
    subscriptionType { name }
    types {
      kind
      name
      description
      fields(includeDeprecated: false) {
        name
        description
        args {
          name
          type { ...TypeRef }
        }
        type { ...TypeRef }
      }
      inputFields {
        name
        type { ...TypeRef }
      }
      enumValues(includeDeprecated: false) {
        name
      }
    }
  }
}

fragment TypeRef on __Type {
  kind
  name
  ofType {
    kind
    name
    ofType {
      kind
      name
      ofType {
        kind
        name
      }
    }
  }
}"#;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphqlFieldArg {
    pub name: String,
    pub type_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphqlField {
    pub name: String,
    pub return_type: String,
    pub description: String,
    pub args: Vec<GraphqlFieldArg>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphqlType {
    pub kind: String,
    pub name: String,
    pub description: String,
    pub fields: Vec<GraphqlField>,
    pub enum_values: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphqlSchema {
    pub query_type: Option<String>,
    pub mutation_type: Option<String>,
    pub subscription_type: Option<String>,
    pub types: Vec<GraphqlType>,
}

impl GraphqlSchema {
    pub fn find_type(&self, name: &str) -> Option<&GraphqlType> {
        let base = unwrap_type_name(name);
        self.types.iter().find(|t| t.name == base)
    }

    pub fn root_fields(&self, op: &str) -> &[GraphqlField] {
        let root_name = match op {
            "query" => self.query_type.as_deref(),
            "mutation" => self.mutation_type.as_deref(),
            "subscription" => self.subscription_type.as_deref(),
            _ => None,
        };
        root_name
            .and_then(|n| self.find_type(n))
            .map(|t| t.fields.as_slice())
            .unwrap_or(&[])
    }
}

pub fn unwrap_type_name(t: &str) -> &str {
    t.trim().trim_matches(|c| c == '[' || c == ']' || c == '!')
}

fn format_type_ref(v: &Value) -> String {
    let kind = v.get("kind").and_then(|x| x.as_str()).unwrap_or("");
    let name = v.get("name").and_then(|x| x.as_str()).unwrap_or("");
    if !name.is_empty() {
        return name.to_string();
    }
    if let Some(inner) = v.get("ofType") {
        let inner_str = format_type_ref(inner);
        return match kind {
            "NON_NULL" => format!("{inner_str}!"),
            "LIST" => format!("[{inner_str}]"),
            _ => inner_str,
        };
    }
    "Unknown".to_string()
}

pub fn parse_introspection_json(json_str: &str) -> Result<GraphqlSchema, String> {
    let root: Value =
        serde_json::from_str(json_str.trim()).map_err(|e| format!("Invalid JSON: {e}"))?;
    if let Some(errs) = root.get("errors").and_then(|e| e.as_array()) {
        if let Some(msg) = errs
            .first()
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
        {
            return Err(format!("GraphQL error: {msg}"));
        }
    }
    let schema = root
        .pointer("/data/__schema")
        .or_else(|| root.get("__schema"))
        .ok_or_else(|| "Response does not contain data.__schema".to_string())?;

    let query_type = schema
        .pointer("/queryType/name")
        .and_then(|v| v.as_str())
        .map(String::from);
    let mutation_type = schema
        .pointer("/mutationType/name")
        .and_then(|v| v.as_str())
        .map(String::from);
    let subscription_type = schema
        .pointer("/subscriptionType/name")
        .and_then(|v| v.as_str())
        .map(String::from);

    let mut types = Vec::new();
    if let Some(arr) = schema.get("types").and_then(|t| t.as_array()) {
        for ty in arr {
            let name = ty.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.is_empty() || name.starts_with("__") {
                continue;
            }
            let kind = ty
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("OBJECT")
                .to_string();
            let description = ty
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();

            let mut fields = Vec::new();
            let field_arr = ty
                .get("fields")
                .and_then(|f| f.as_array())
                .or_else(|| ty.get("inputFields").and_then(|f| f.as_array()));
            if let Some(f_arr) = field_arr {
                for f in f_arr {
                    let fname = f.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    if fname.is_empty() {
                        continue;
                    }
                    let fdesc = f
                        .get("description")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let return_type = f
                        .get("type")
                        .map(format_type_ref)
                        .unwrap_or_else(|| "Unknown".into());
                    let mut args = Vec::new();
                    if let Some(a_arr) = f.get("args").and_then(|a| a.as_array()) {
                        for a in a_arr {
                            if let Some(aname) = a.get("name").and_then(|v| v.as_str()) {
                                let atype = a
                                    .get("type")
                                    .map(format_type_ref)
                                    .unwrap_or_else(|| "String".into());
                                args.push(GraphqlFieldArg {
                                    name: aname.to_string(),
                                    type_name: atype,
                                });
                            }
                        }
                    }
                    fields.push(GraphqlField {
                        name: fname.to_string(),
                        return_type,
                        description: fdesc,
                        args,
                    });
                }
            }

            let mut enum_values = Vec::new();
            if let Some(e_arr) = ty.get("enumValues").and_then(|e| e.as_array()) {
                for ev in e_arr {
                    if let Some(ename) = ev.get("name").and_then(|v| v.as_str()) {
                        enum_values.push(ename.to_string());
                    }
                }
            }

            types.push(GraphqlType {
                kind,
                name: name.to_string(),
                description,
                fields,
                enum_values,
            });
        }
    }

    Ok(GraphqlSchema {
        query_type,
        mutation_type,
        subscription_type,
        types,
    })
}

/// Build an executable GraphQL operation + JSON variables snippet for a root field.
pub fn build_operation_snippet(
    op_kind: &str,
    field: &GraphqlField,
    schema: &GraphqlSchema,
) -> (String, String) {
    let mut op_name: String = field
        .name
        .chars()
        .enumerate()
        .map(|(i, c)| if i == 0 { c.to_ascii_uppercase() } else { c })
        .collect();
    if op_name.is_empty() {
        op_name = "Operation".into();
    }

    let var_defs = if field.args.is_empty() {
        String::new()
    } else {
        let parts: Vec<String> = field
            .args
            .iter()
            .map(|a| format!("${}: {}", a.name, a.type_name))
            .collect();
        format!("({})", parts.join(", "))
    };

    let arg_pass = if field.args.is_empty() {
        String::new()
    } else {
        let parts: Vec<String> = field
            .args
            .iter()
            .map(|a| format!("{}: ${}", a.name, a.name))
            .collect();
        format!("({})", parts.join(", "))
    };

    let selection = if let Some(ret_ty) = schema.find_type(&field.return_type) {
        let scalar_fields: Vec<&str> = ret_ty
            .fields
            .iter()
            .filter(|sub| {
                let base = unwrap_type_name(&sub.return_type);
                matches!(base, "ID" | "String" | "Int" | "Float" | "Boolean")
                    || schema
                        .find_type(base)
                        .is_some_and(|t| matches!(t.kind.as_str(), "SCALAR" | "ENUM"))
            })
            .take(6)
            .map(|sub| sub.name.as_str())
            .collect();
        if scalar_fields.is_empty() {
            String::new()
        } else {
            format!(" {{\n    {}\n  }}", scalar_fields.join("\n    "))
        }
    } else {
        String::new()
    };

    let query = format!(
        "{op_kind} {op_name}{var_defs} {{\n  {}{arg_pass}{selection}\n}}",
        field.name
    );

    let vars_json = if field.args.is_empty() {
        "{}".to_string()
    } else {
        let mut map = serde_json::Map::new();
        for a in &field.args {
            let base = unwrap_type_name(&a.type_name);
            let default_val = match base {
                "Int" => json!(0),
                "Float" => json!(0.0),
                "Boolean" => json!(false),
                _ => json!(""),
            };
            map.insert(a.name.clone(), default_val);
        }
        serde_json::to_string_pretty(&Value::Object(map)).unwrap_or_else(|_| "{}".into())
    };

    (query, vars_json)
}

pub async fn fetch_introspection_schema(
    url: String,
    headers: Vec<(String, String)>,
) -> Result<GraphqlSchema, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("Enter a GraphQL endpoint URL first.".into());
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|e| format!("HTTP client: {e}"))?;

    let mut req = client
        .post(trimmed)
        .header("Content-Type", "application/json")
        .json(&json!({ "query": INTROSPECTION_QUERY }));

    for (k, v) in headers {
        let kt = k.trim();
        if !kt.is_empty() && !kt.eq_ignore_ascii_case("content-type") {
            req = req.header(kt, v);
        }
    }

    let resp = req.send().await.map_err(|e| format!("Request failed: {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("Read body failed: {e}"))?;
    if !status.is_success() {
        return Err(format!("HTTP {status}: {}", text.chars().take(160).collect::<String>()));
    }
    parse_introspection_json(&text)
}

// ------------------------------------------------------------------ Reading documents

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token<'a> {
    Name(&'a str),
    Punct(char),
    Spread,
}

/// Names and signs with their place. Strings, numbers and comments are left out.
fn tokens(text: &str) -> Vec<(usize, Token<'_>)> {
    let b = text.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let c = b[i];
        if c == b'#' {
            i += text[i..].find('\n').unwrap_or(text.len() - i);
        } else if text[i..].starts_with("\"\"\"") {
            i += 3 + text[i + 3..].find("\"\"\"").map_or(text.len() - i - 3, |n| n + 3);
        } else if c == b'"' {
            i += 1;
            while i < b.len() && b[i] != b'"' && b[i] != b'\n' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let end = i + text[i..].bytes().take_while(|c| c.is_ascii_alphanumeric() || *c == b'_').count();
            out.push((i, Token::Name(&text[i..end])));
            i = end;
        } else if text[i..].starts_with("...") {
            out.push((i, Token::Spread));
            i += 3;
        } else {
            if b"{}()[]:!=|&@$".contains(&c) {
                out.push((i, Token::Punct(c as char)));
            }
            i += 1;
        }
    }
    out
}

/// Kind and name of every operation: `("query", "Users")`. The name is empty when there is none.
pub fn operations(text: &str) -> Vec<(String, String)> {
    let (mut depth, mut out) = (0, Vec::new());
    let all = tokens(text);
    for (i, (_, t)) in all.iter().enumerate() {
        match t {
            Token::Punct('{' | '(') => {
                if depth == 0 && *t == Token::Punct('{') && (i == 0 || all[i - 1].1 == Token::Punct('}')) {
                    out.push(("query".into(), String::new()));
                }
                depth += 1;
            }
            Token::Punct('}' | ')') => depth -= 1,
            Token::Name(kind @ ("query" | "mutation" | "subscription")) if depth == 0 && (i == 0 || all[i - 1].1 == Token::Punct('}')) => {
                let name = match all.get(i + 1) {
                    Some((_, Token::Name(n))) => (*n).to_string(),
                    _ => String::new(),
                };
                out.push(((*kind).to_string(), name));
            }
            _ => {}
        }
    }
    out
}

/// Walks through the selections of a document and tells which type each field belongs to.
struct Walk<'a> {
    text: &'a str,
    all: Vec<(usize, Token<'a>)>,
    at: usize,
    schema: &'a GraphqlSchema,
    /// Line and message.
    problems: Vec<(usize, String)>,
    /// Range and type of every selection.
    scopes: Vec<(usize, usize, String)>,
}

impl<'a> Walk<'a> {
    fn run(text: &'a str, schema: &'a GraphqlSchema) -> Self {
        let mut w = Self { text, all: tokens(text), at: 0, schema, problems: Vec::new(), scopes: Vec::new() };
        while let Some((place, t)) = w.next() {
            let kind = match t {
                Token::Punct('{') => {
                    w.at -= 1;
                    "query"
                }
                Token::Name("fragment") => {
                    w.next();
                    w.next();
                    let on = w.name();
                    w.until_selection();
                    w.selection(on);
                    continue;
                }
                Token::Name(k @ ("query" | "mutation" | "subscription")) => k,
                Token::Name(other) => {
                    w.problem(place, format!("Unexpected “{other}”. A document starts with query, mutation, subscription or fragment"));
                    break;
                }
                _ => continue,
            };
            let root = match kind {
                "mutation" => &schema.mutation_type,
                "subscription" => &schema.subscription_type,
                _ => &schema.query_type,
            };
            if root.is_none() {
                w.problem(place, format!("The schema has no {kind} operations"));
            }
            w.until_selection();
            w.selection(root.clone());
        }
        let open = w.all.iter().fold(0i32, |n, (_, t)| n + match t { Token::Punct('{') => 1, Token::Punct('}') => -1, _ => 0 });
        if open != 0 {
            w.problem(text.len(), if open > 0 { "A closing } is missing".into() } else { "There is one } too many".into() });
        }
        w
    }

    fn next(&mut self) -> Option<(usize, Token<'a>)> {
        let t = self.all.get(self.at).copied();
        self.at += 1;
        t
    }

    fn peek(&self) -> Option<Token<'a>> {
        self.all.get(self.at).map(|t| t.1)
    }

    fn name(&mut self) -> Option<String> {
        match self.next() {
            Some((_, Token::Name(n))) => Some(n.to_string()),
            _ => None,
        }
    }

    fn problem(&mut self, place: usize, text: String) {
        let line = self.text[..place.min(self.text.len())].matches('\n').count() + 1;
        self.problems.push((line, text));
    }

    /// Skips variables, arguments and directives.
    fn until_selection(&mut self) {
        while self.peek().is_some_and(|t| t != Token::Punct('{')) {
            if !self.brackets() {
                self.at += 1;
            }
        }
    }

    /// Skips one group in round brackets.
    fn brackets(&mut self) -> bool {
        if self.peek() != Some(Token::Punct('(')) {
            return false;
        }
        let mut depth = 0;
        while let Some((_, t)) = self.next() {
            match t {
                Token::Punct('(') => depth += 1,
                Token::Punct(')') => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
        }
        true
    }

    fn after_field(&mut self) {
        self.brackets();
        while self.peek() == Some(Token::Punct('@')) {
            self.at += 2;
            self.brackets();
        }
    }

    fn selection(&mut self, of: Option<String>) {
        let Some((from, Token::Punct('{'))) = self.next() else { return };
        let slot = self.scopes.len();
        if let Some(t) = &of {
            self.scopes.push((from + 1, self.text.len(), unwrap_type_name(t).to_string()));
        }
        while let Some((place, t)) = self.next() {
            match t {
                Token::Punct('}') => {
                    if of.is_some() {
                        self.scopes[slot].1 = place;
                    }
                    return;
                }
                Token::Spread => {
                    let on = if self.peek() == Some(Token::Name("on")) {
                        self.at += 1;
                        self.name()
                    } else {
                        if matches!(self.peek(), Some(Token::Name(_))) {
                            self.at += 1;
                        }
                        of.clone()
                    };
                    self.after_field();
                    if self.peek() == Some(Token::Punct('{')) {
                        self.selection(on);
                    }
                }
                Token::Name(mut name) => {
                    if self.peek() == Some(Token::Punct(':')) {
                        self.at += 1;
                        if let Some((_, Token::Name(real))) = self.next() {
                            name = real;
                        }
                    }
                    let parent = of.as_deref().and_then(|t| self.schema.find_type(t));
                    let field = parent.and_then(|t| t.fields.iter().find(|f| f.name == name));
                    if let (Some(t), None) = (parent, field) {
                        if !name.starts_with("__") {
                            let near = t.fields.iter().find(|f| f.name.to_lowercase().contains(&name.to_lowercase()));
                            let hint = near.map(|f| format!(". Did you mean “{}”?", f.name)).unwrap_or_default();
                            let text = format!("{} has no field “{name}”{hint}", t.name);
                            self.problem(place, text);
                        }
                    }
                    let result = field.map(|f| f.return_type.clone());
                    self.after_field();
                    let nested = self.peek() == Some(Token::Punct('{'));
                    let has_fields = result.as_deref().and_then(|t| self.schema.find_type(t)).map(|t| !t.fields.is_empty() || t.kind == "UNION");
                    if has_fields == Some(true) && !nested {
                        self.problem(place, format!("“{name}” needs a selection of fields in {{ }}"));
                    }
                    if nested {
                        self.selection(result);
                    }
                }
                Token::Punct(_) => {}
            }
        }
    }
}

/// Unknown fields and missing selections, with their line.
pub fn validate(text: &str, schema: &GraphqlSchema) -> Vec<(usize, String)> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    let mut found = Walk::run(text, schema).problems;
    found.sort();
    found.truncate(30);
    found
}

/// Fields that fit at the cursor and start with the word before it.
pub fn suggest(text: &str, cursor: usize, schema: &GraphqlSchema) -> Vec<GraphqlField> {
    let cursor = crate::core::snap_to_char_boundary(text, cursor.min(text.len()));
    let word: String = text[..cursor].chars().rev().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<Vec<_>>().into_iter().rev().collect();
    let walk = Walk::run(text, schema);
    // The innermost selection is the one that starts last.
    let scope = walk.scopes.iter().filter(|(a, b, _)| *a <= cursor && cursor <= *b).max_by_key(|s| s.0);
    let Some(t) = scope.and_then(|s| schema.find_type(&s.2)) else { return Vec::new() };
    let low = word.to_lowercase();
    t.fields.iter().filter(|f| f.name.to_lowercase().starts_with(&low) && f.name != word).take(12).cloned().collect()
}

/// Reads a schema written as SDL (`type Query { … }`).
pub fn parse_sdl(text: &str) -> Result<GraphqlSchema, String> {
    let all = tokens(text);
    let mut schema = GraphqlSchema { query_type: None, mutation_type: None, subscription_type: None, types: Vec::new() };
    let mut i = 0;
    let name = |i: usize| match all.get(i) {
        Some((_, Token::Name(n))) => Some((*n).to_string()),
        _ => None,
    };
    let punct = |i: usize, c: char| all.get(i).is_some_and(|t| t.1 == Token::Punct(c));
    // A type such as [User!]! and the place after it.
    let type_ref = |mut i: usize| {
        let mut out = String::new();
        while let Some((_, t)) = all.get(i) {
            match t {
                Token::Punct(c @ ('[' | ']' | '!')) => out.push(*c),
                Token::Name(n) if !out.contains(|c: char| c.is_alphanumeric()) => out.push_str(n),
                _ => break,
            }
            i += 1;
        }
        (out, i)
    };
    while i < all.len() {
        let kind = match name(i).as_deref() {
            Some("schema") => {
                while i < all.len() && !punct(i, '}') {
                    if let (Some(op), true, Some(t)) = (name(i), punct(i + 1, ':'), name(i + 2)) {
                        match op.as_str() {
                            "query" => schema.query_type = Some(t),
                            "mutation" => schema.mutation_type = Some(t),
                            "subscription" => schema.subscription_type = Some(t),
                            _ => {}
                        }
                    }
                    i += 1;
                }
                continue;
            }
            Some("type") => "OBJECT",
            Some("interface") => "INTERFACE",
            Some("input") => "INPUT_OBJECT",
            Some("enum") => "ENUM",
            Some("union") => "UNION",
            Some("scalar") => "SCALAR",
            _ => {
                i += 1;
                continue;
            }
        };
        let Some(type_name) = name(i + 1) else { return Err(format!("A name is missing after {}", name(i).unwrap_or_default())) };
        i += 2;
        let mut t = GraphqlType { kind: kind.into(), name: type_name, description: String::new(), fields: Vec::new(), enum_values: Vec::new() };
        if !matches!(kind, "UNION" | "SCALAR") {
            // `implements` and directives come before the fields.
            while i < all.len() && !punct(i, '{') {
                if matches!(name(i).as_deref(), Some("type" | "input" | "enum" | "interface" | "union" | "scalar" | "extend")) {
                    break;
                }
                i += 1;
            }
            if punct(i, '{') {
                i += 1;
                while i < all.len() && !punct(i, '}') {
                    let Some(field) = name(i) else { i += 1; continue };
                    i += 1;
                    if kind == "ENUM" {
                        t.enum_values.push(field);
                        continue;
                    }
                    let mut args = Vec::new();
                    if punct(i, '(') {
                        i += 1;
                        while i < all.len() && !punct(i, ')') {
                            if let (Some(arg), true) = (name(i), punct(i + 1, ':')) {
                                let (type_name, next) = type_ref(i + 2);
                                args.push(GraphqlFieldArg { name: arg, type_name });
                                i = next;
                            } else {
                                i += 1;
                            }
                        }
                        i += 1;
                    }
                    if punct(i, ':') {
                        let (return_type, next) = type_ref(i + 1);
                        i = next;
                        t.fields.push(GraphqlField { name: field, return_type, description: String::new(), args });
                    }
                    // Default values and directives of an input field.
                    while i < all.len() && !punct(i, '}') && (punct(i, '=') || punct(i, '@')) {
                        i += 2;
                        while i < all.len() && punct(i, '(') {
                            while i < all.len() && !punct(i, ')') {
                                i += 1;
                            }
                            i += 1;
                        }
                    }
                }
            }
        }
        match schema.types.iter_mut().find(|x| x.name == t.name) {
            Some(old) => old.fields.extend(t.fields),
            None => schema.types.push(t),
        }
    }
    if schema.types.is_empty() {
        return Err("No types were found. Expected a schema such as type Query { … }".into());
    }
    let has = |n: &str| schema.types.iter().any(|t| t.name == n).then(|| n.to_string());
    let (q, m, u) = (has("Query"), has("Mutation"), has("Subscription"));
    schema.query_type = schema.query_type.or(q);
    schema.mutation_type = schema.mutation_type.or(m);
    schema.subscription_type = schema.subscription_type.or(u);
    Ok(schema)
}

/// A schema file: the answer to an introspection query, or SDL.
pub fn parse_schema(text: &str) -> Result<GraphqlSchema, String> {
    if text.trim_start().starts_with('{') { parse_introspection_json(text) } else { parse_sdl(text) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_INTROSPECTION: &str = r#"{
      "data": {
        "__schema": {
          "queryType": { "name": "Query" },
          "mutationType": { "name": "Mutation" },
          "subscriptionType": null,
          "types": [
            {
              "kind": "OBJECT",
              "name": "Query",
              "description": "",
              "fields": [
                {
                  "name": "user",
                  "description": "Fetch a user by ID",
                  "args": [
                    { "name": "id", "type": { "kind": "NON_NULL", "name": null, "ofType": { "kind": "SCALAR", "name": "ID", "ofType": null } } }
                  ],
                  "type": { "kind": "OBJECT", "name": "User", "ofType": null }
                }
              ],
              "inputFields": null,
              "enumValues": null
            },
            {
              "kind": "OBJECT",
              "name": "Mutation",
              "description": "",
              "fields": [
                {
                  "name": "createUser",
                  "description": "Create user",
                  "args": [
                    { "name": "email", "type": { "kind": "NON_NULL", "name": null, "ofType": { "kind": "SCALAR", "name": "String", "ofType": null } } },
                    { "name": "age", "type": { "kind": "SCALAR", "name": "Int", "ofType": null } }
                  ],
                  "type": { "kind": "OBJECT", "name": "User", "ofType": null }
                }
              ],
              "inputFields": null,
              "enumValues": null
            },
            {
              "kind": "OBJECT",
              "name": "User",
              "description": "",
              "fields": [
                { "name": "id", "description": "", "args": [], "type": { "kind": "NON_NULL", "name": null, "ofType": { "kind": "SCALAR", "name": "ID", "ofType": null } } },
                { "name": "email", "description": "", "args": [], "type": { "kind": "SCALAR", "name": "String", "ofType": null } }
              ],
              "inputFields": null,
              "enumValues": null
            },
            {
              "kind": "OBJECT",
              "name": "__Schema",
              "description": "Built-in",
              "fields": [],
              "inputFields": null,
              "enumValues": null
            }
          ]
        }
      }
    }"#;

    #[test]
    fn parse_introspection_and_build_snippets() {
        let schema = parse_introspection_json(SAMPLE_INTROSPECTION).expect("should parse");
        assert_eq!(schema.query_type.as_deref(), Some("Query"));
        assert_eq!(schema.mutation_type.as_deref(), Some("Mutation"));
        // __Schema built-in filtered out
        assert!(schema.types.iter().all(|t| !t.name.starts_with("__")));

        let q_fields = schema.root_fields("query");
        assert_eq!(q_fields.len(), 1);
        assert_eq!(q_fields[0].args[0].type_name, "ID!");

        let (q, vars) = build_operation_snippet("query", &q_fields[0], &schema);
        assert!(q.contains("query User($id: ID!)"));
        assert!(q.contains("user(id: $id)"));
        assert!(q.contains("email"));
        assert!(vars.contains("\"id\": \"\""));

        let m_fields = schema.root_fields("mutation");
        let (mq, mvars) = build_operation_snippet("mutation", &m_fields[0], &schema);
        assert!(mq.contains("mutation CreateUser($email: String!, $age: Int)"));
        assert!(mvars.contains("\"age\": 0"));
    }

    const SDL: &str = r#"
        """People"""
        type User implements Node @key(fields: "id") { id: ID!, name: String  friends(first: Int = 3, after: String): [User!]! }
        enum Role { ADMIN GUEST }
        input Filter { name: String = "a" @deprecated(reason: "x"), role: Role }
        type Query { user(id: ID!): User  users(filter: Filter): [User] version: String }
        extend type Query { me: User }
    "#;

    #[test]
    fn sdl_is_read() {
        let s = parse_schema(SDL).unwrap();
        let fields = |t: &str| s.find_type(t).unwrap().fields.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        assert_eq!(fields("Query"), ["user", "users", "version", "me"]);
        assert_eq!(fields("User"), ["id", "name", "friends"]);
        assert_eq!(fields("Filter"), ["name", "role"]);
        assert_eq!(s.find_type("Role").unwrap().enum_values, ["ADMIN", "GUEST"]);
        assert_eq!(s.find_type("User").unwrap().fields[2].args.len(), 2);
        assert_eq!(s.find_type("User").unwrap().fields[2].return_type, "[User!]!");
    }

    #[test]
    fn documents_are_checked_against_the_schema() {
        let s = parse_schema(SDL).unwrap();
        let good = "query A($id: ID!) { u: user(id: $id) { ...F ... on User { name } __typename } } fragment F on User { id }\nmutation B { x }";
        assert_eq!(operations(good), [("query".into(), "A".into()), ("mutation".into(), "B".into())]);
        assert_eq!(validate(&good[..good.find('\n').unwrap()], &s), []);
        let bad = validate("{\n  user(id: 1) {\n    nam\n  }\n  me\n}", &s);
        assert_eq!(bad.iter().map(|b| b.0).collect::<Vec<_>>(), [3, 5]);
        assert!(bad[0].1.contains("“name”"));
        let text = "{ user(id: 1) { fr } }";
        let names: Vec<_> = suggest(text, text.find("fr").unwrap() + 2, &s).into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["friends"]);
    }
}
