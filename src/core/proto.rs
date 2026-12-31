//! Protobuf without generated code: reads `.proto` files and server descriptors, turns JSON into
//! messages and back.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use prost_types::field_descriptor_proto::{Label, Type};
use prost_types::{
    DescriptorProto, EnumDescriptorProto, EnumValueDescriptorProto, FieldDescriptorProto, FieldOptions, FileDescriptorProto,
    MessageOptions, MethodDescriptorProto, OneofDescriptorProto, ServiceDescriptorProto,
};
use serde_json::{json, Map, Value};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

// ---------------------------------------------------------------------- Files

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    /// Names, with dots, and numbers.
    Word(String),
    Text(String),
    Sign(char),
}

fn tokens(src: &str) -> Result<Vec<(usize, Tok)>, String> {
    let c: Vec<char> = src.chars().collect();
    let (mut out, mut i, mut line) = (Vec::new(), 0, 1);
    while i < c.len() {
        match c[i] {
            '\n' => {
                line += 1;
                i += 1;
            }
            ch if ch.is_whitespace() => i += 1,
            '/' if c.get(i + 1) == Some(&'/') => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '/' if c.get(i + 1) == Some(&'*') => {
                i += 2;
                while i < c.len() && !(c[i] == '*' && c.get(i + 1) == Some(&'/')) {
                    line += usize::from(c[i] == '\n');
                    i += 1;
                }
                i += 2;
            }
            quote @ ('"' | '\'') => {
                let mut text = String::new();
                i += 1;
                while i < c.len() && c[i] != quote {
                    if c[i] == '\\' {
                        i += 1;
                    }
                    if c.get(i) == Some(&'\n') || i >= c.len() {
                        break;
                    }
                    text.push(c[i]);
                    i += 1;
                }
                if c.get(i) != Some(&quote) {
                    return Err(format!("line {line}: a text is not closed"));
                }
                i += 1;
                out.push((line, Tok::Text(text)));
            }
            ch if ch.is_alphanumeric() || ch == '_' || ch == '.' => {
                let start = i;
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '.') {
                    i += 1;
                }
                out.push((line, Tok::Word(c[start..i].iter().collect())));
            }
            ch => {
                out.push((line, Tok::Sign(ch)));
                i += 1;
            }
        }
    }
    Ok(out)
}

struct Reader {
    all: Vec<(usize, Tok)>,
    at: usize,
}

impl Reader {
    fn fail<T>(&self, what: &str) -> Result<T, String> {
        let line = self.all.get(self.at).or(self.all.last()).map_or(1, |t| t.0);
        Err(format!("line {line}: {what}"))
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.all.get(self.at).map(|t| t.1.clone());
        self.at += 1;
        t
    }

    fn is(&self, sign: char) -> bool {
        self.all.get(self.at).is_some_and(|t| t.1 == Tok::Sign(sign))
    }

    fn eat(&mut self, sign: char) -> bool {
        let hit = self.is(sign);
        self.at += usize::from(hit);
        hit
    }

    fn need(&mut self, sign: char) -> Result<(), String> {
        if self.eat(sign) { Ok(()) } else { self.fail(&format!("expected {sign}")) }
    }

    fn word(&mut self) -> Result<String, String> {
        match self.all.get(self.at) {
            Some((_, Tok::Word(w))) => {
                let w = w.clone();
                self.at += 1;
                Ok(w)
            }
            _ => self.fail("expected a name"),
        }
    }

    fn text(&mut self) -> Result<String, String> {
        match self.next() {
            Some(Tok::Text(t)) => Ok(t),
            _ => {
                self.at -= 1;
                self.fail("expected a text in quotes")
            }
        }
    }

    fn peek_word(&self, word: &str) -> bool {
        matches!(self.all.get(self.at), Some((_, Tok::Word(w))) if w == word)
    }

    fn number(&mut self) -> Result<i32, String> {
        let minus = self.eat('-');
        let w = self.word()?;
        let n = match w.strip_prefix("0x").or(w.strip_prefix("0X")) {
            Some(hex) => i64::from_str_radix(hex, 16).ok(),
            None => w.parse::<i64>().ok(),
        };
        match n {
            Some(n) => Ok((if minus { -n } else { n }) as i32),
            None => self.fail("expected a number"),
        }
    }

    /// Skips to the end of a statement, over its `{ … }` when it has one.
    fn skip(&mut self) {
        let mut depth = 0;
        while let Some(t) = self.next() {
            match t {
                Tok::Sign('{') => depth += 1,
                Tok::Sign('}') => {
                    depth -= 1;
                    if depth <= 0 {
                        self.eat(';');
                        return;
                    }
                }
                Tok::Sign(';') if depth == 0 => return,
                _ => {}
            }
        }
    }
}

/// Reads one `.proto` file. Type names stay as written until [`Schema::build`].
pub fn parse(name: &str, src: &str) -> Result<FileDescriptorProto, String> {
    let mut r = Reader { all: tokens(src)?, at: 0 };
    let mut file = FileDescriptorProto { name: Some(name.to_string()), ..Default::default() };
    while r.at < r.all.len() {
        if r.eat(';') {
            continue;
        }
        match r.word()?.as_str() {
            "syntax" | "edition" => {
                r.need('=')?;
                file.syntax = Some(r.text()?);
                r.need(';')?;
            }
            "package" => {
                file.package = Some(r.word()?);
                r.need(';')?;
            }
            "import" => {
                if r.peek_word("public") || r.peek_word("weak") {
                    r.at += 1;
                }
                file.dependency.push(r.text()?);
                r.need(';')?;
            }
            "message" => file.message_type.push(message(&mut r)?),
            "enum" => file.enum_type.push(enumeration(&mut r)?),
            "service" => file.service.push(service(&mut r)?),
            "option" | "extend" => r.skip(),
            other => {
                let text = format!("unexpected “{other}”");
                r.at -= 1;
                return r.fail(&text);
            }
        }
    }
    Ok(file)
}

fn scalar(name: &str) -> Option<Type> {
    Some(match name {
        "double" => Type::Double,
        "float" => Type::Float,
        "int32" => Type::Int32,
        "int64" => Type::Int64,
        "uint32" => Type::Uint32,
        "uint64" => Type::Uint64,
        "sint32" => Type::Sint32,
        "sint64" => Type::Sint64,
        "fixed32" => Type::Fixed32,
        "fixed64" => Type::Fixed64,
        "sfixed32" => Type::Sfixed32,
        "sfixed64" => Type::Sfixed64,
        "bool" => Type::Bool,
        "string" => Type::String,
        "bytes" => Type::Bytes,
        _ => return None,
    })
}

fn set_type(f: &mut FieldDescriptorProto, name: &str) {
    match scalar(name) {
        Some(t) => f.r#type = Some(t as i32),
        None => f.type_name = Some(name.to_string()),
    }
}

/// Name, number and options of a field; its type is read already.
fn field(r: &mut Reader, type_name: &str, label: Label) -> Result<FieldDescriptorProto, String> {
    let name = r.word()?;
    r.need('=')?;
    let mut f = FieldDescriptorProto { name: Some(name), number: Some(r.number()?), label: Some(label as i32), ..Default::default() };
    set_type(&mut f, type_name);
    if r.eat('[') {
        let mut options = FieldOptions::default();
        while !r.eat(']') {
            match r.next() {
                Some(Tok::Word(w)) if r.is('=') => {
                    r.at += 1;
                    match (w.as_str(), r.all.get(r.at).map(|t| t.1.clone())) {
                        ("packed", Some(Tok::Word(v))) => options.packed = Some(v == "true"),
                        ("json_name", Some(Tok::Text(v))) => f.json_name = Some(v),
                        ("deprecated", Some(Tok::Word(v))) => options.deprecated = Some(v == "true"),
                        _ => {}
                    }
                    // A value may be a whole { … } block.
                    if r.is('{') {
                        let mut depth = 0;
                        while let Some(t) = r.next() {
                            depth += match t {
                                Tok::Sign('{') => 1,
                                Tok::Sign('}') => -1,
                                _ => 0,
                            };
                            if depth == 0 {
                                break;
                            }
                        }
                    }
                }
                Some(_) => {}
                None => return r.fail("] is missing"),
            }
        }
        f.options = Some(options);
    }
    r.need(';')?;
    Ok(f)
}

fn message(r: &mut Reader) -> Result<DescriptorProto, String> {
    let mut m = DescriptorProto { name: Some(r.word()?), ..Default::default() };
    r.need('{')?;
    message_body(r, &mut m, None)?;
    Ok(m)
}

fn camel(name: &str) -> String {
    let mut up = false;
    name.chars()
        .filter_map(|c| {
            if c == '_' {
                up = true;
                return None;
            }
            Some(if std::mem::take(&mut up) { c.to_ascii_uppercase() } else { c })
        })
        .collect()
}

fn message_body(r: &mut Reader, m: &mut DescriptorProto, oneof: Option<i32>) -> Result<(), String> {
    while !r.eat('}') {
        if r.eat(';') {
            continue;
        }
        if r.at >= r.all.len() {
            return r.fail("} is missing");
        }
        let word = r.word()?;
        match word.as_str() {
            "message" => m.nested_type.push(message(r)?),
            "enum" => m.enum_type.push(enumeration(r)?),
            "option" | "reserved" | "extensions" | "extend" => r.skip(),
            "oneof" => {
                m.oneof_decl.push(OneofDescriptorProto { name: Some(r.word()?), options: None });
                r.need('{')?;
                message_body(r, m, Some(m.oneof_decl.len() as i32 - 1))?;
            }
            "map" if r.eat('<') => {
                let key = r.word()?;
                r.need(',')?;
                let value = r.word()?;
                r.need('>')?;
                let mut f = field(r, "", Label::Repeated)?;
                let entry = {
                    let n = camel(f.name());
                    let mut c = n.chars();
                    c.next().map(|x| x.to_ascii_uppercase().to_string()).unwrap_or_default() + c.as_str() + "Entry"
                };
                let side = |name: &str, number, kind: &str| {
                    let mut f = FieldDescriptorProto {
                        name: Some(name.into()),
                        number: Some(number),
                        label: Some(Label::Optional as i32),
                        ..Default::default()
                    };
                    set_type(&mut f, kind);
                    f
                };
                m.nested_type.push(DescriptorProto {
                    name: Some(entry.clone()),
                    field: vec![side("key", 1, &key), side("value", 2, &value)],
                    options: Some(MessageOptions { map_entry: Some(true), ..Default::default() }),
                    ..Default::default()
                });
                f.type_name = Some(entry);
                m.field.push(f);
            }
            _ => {
                let labels = ["repeated", "optional", "required"];
                let (label, type_name) = if labels.contains(&word.as_str()) { (Some(word), r.word()?) } else { (None, word) };
                if type_name == "group" {
                    return r.fail("groups are not supported");
                }
                let kind = match label.as_deref() {
                    Some("repeated") => Label::Repeated,
                    Some("required") => Label::Required,
                    _ => Label::Optional,
                };
                let mut f = field(r, &type_name, kind)?;
                f.oneof_index = oneof;
                f.proto3_optional = (label.as_deref() == Some("optional")).then_some(true);
                m.field.push(f);
            }
        }
    }
    Ok(())
}

fn enumeration(r: &mut Reader) -> Result<EnumDescriptorProto, String> {
    let mut e = EnumDescriptorProto { name: Some(r.word()?), ..Default::default() };
    r.need('{')?;
    while !r.eat('}') {
        if r.eat(';') {
            continue;
        }
        let name = r.word()?;
        if matches!(name.as_str(), "option" | "reserved") && !r.is('=') {
            r.skip();
            continue;
        }
        r.need('=')?;
        e.value.push(EnumValueDescriptorProto { name: Some(name), number: Some(r.number()?), options: None });
        if r.eat('[') {
            while r.at < r.all.len() && !r.eat(']') {
                r.at += 1;
            }
        }
        r.need(';')?;
    }
    Ok(e)
}

/// `( stream? Type )`
fn rpc_side(r: &mut Reader) -> Result<(bool, String), String> {
    r.need('(')?;
    let first = r.word()?;
    let out = if first == "stream" && !r.is(')') { (true, r.word()?) } else { (false, first) };
    r.need(')')?;
    Ok(out)
}

fn service(r: &mut Reader) -> Result<ServiceDescriptorProto, String> {
    let mut s = ServiceDescriptorProto { name: Some(r.word()?), ..Default::default() };
    r.need('{')?;
    while !r.eat('}') {
        if r.eat(';') {
            continue;
        }
        if r.word()? != "rpc" {
            r.skip();
            continue;
        }
        let name = r.word()?;
        let input = rpc_side(r)?;
        if r.word()? != "returns" {
            return r.fail("expected returns");
        }
        let output = rpc_side(r)?;
        if r.is('{') { r.skip() } else { r.need(';')? }
        s.method.push(MethodDescriptorProto {
            name: Some(name),
            input_type: Some(input.1),
            output_type: Some(output.1),
            client_streaming: Some(input.0),
            server_streaming: Some(output.0),
            options: None,
        });
    }
    Ok(s)
}

const TIMESTAMP: &str = "message Timestamp { int64 seconds = 1; int32 nanos = 2; } ";
const WRAPPERS: &str = "message DoubleValue { double value = 1; } message FloatValue { float value = 1; } message Int64Value { int64 value = 1; } message UInt64Value { uint64 value = 1; } message Int32Value { int32 value = 1; } message UInt32Value { uint32 value = 1; } message BoolValue { bool value = 1; } message StringValue { string value = 1; } message BytesValue { bytes value = 1; }";
const STRUCT: &str = "message Struct { map<string, Value> fields = 1; } message Value { oneof kind { NullValue null_value = 1; double number_value = 2; string string_value = 3; bool bool_value = 4; Struct struct_value = 5; ListValue list_value = 6; } } enum NullValue { NULL_VALUE = 0; } message ListValue { repeated Value values = 1; }";

/// Google's common types, which files import without shipping them.
pub fn builtin(name: &str) -> Option<String> {
    let body = match name {
        "google/protobuf/timestamp.proto" => TIMESTAMP,
        "google/protobuf/duration.proto" => "message Duration { int64 seconds = 1; int32 nanos = 2; }",
        "google/protobuf/empty.proto" => "message Empty {}",
        "google/protobuf/any.proto" => "message Any { string type_url = 1; bytes value = 2; }",
        "google/protobuf/field_mask.proto" => "message FieldMask { repeated string paths = 1; }",
        "google/protobuf/wrappers.proto" => WRAPPERS,
        "google/protobuf/struct.proto" => STRUCT,
        _ => return None,
    };
    Some(format!("syntax = \"proto3\"; package google.protobuf; {body}"))
}

/// Reads files with everything they import. Also gives the imports that were not found.
pub fn load(files: &[String], folders: &[String]) -> Result<(Schema, Vec<String>), String> {
    let (mut done, mut missing) = (HashSet::new(), Vec::new());
    let mut out = Vec::new();
    // Name as imported, and the place when known.
    let mut queue: Vec<(String, Option<PathBuf>)> = files.iter().map(|f| (f.clone(), Some(PathBuf::from(f)))).collect();
    let mut folders: Vec<PathBuf> = folders.iter().filter(|f| !f.trim().is_empty()).map(PathBuf::from).collect();
    for f in files {
        // The folder of a file and those above it are where its imports usually start.
        folders.extend(Path::new(f).ancestors().skip(1).take(5).map(Path::to_path_buf));
    }
    while let Some((name, place)) = queue.pop() {
        let place = place.or_else(|| folders.iter().map(|d| d.join(&name)).find(|p| p.is_file()));
        let key = place.as_ref().and_then(|p| p.canonicalize().ok()).map_or_else(|| name.clone(), |p| p.display().to_string());
        if !done.insert(key) {
            continue;
        }
        let text = match &place {
            Some(p) => std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?,
            None => match builtin(&name) {
                Some(t) => t,
                None => {
                    missing.push(name);
                    continue;
                }
            },
        };
        let file = parse(&name, &text).map_err(|e| format!("{}, {e}", Path::new(&name).file_name().and_then(|n| n.to_str()).unwrap_or(&name)))?;
        queue.extend(file.dependency.iter().map(|d| (d.clone(), None)));
        out.push(file);
    }
    let schema = Schema::build(&out).map_err(|e| {
        if missing.is_empty() { e } else { format!("{e}. These imports were not found: {}. Add their folder to the import paths", missing.join(", ")) }
    })?;
    Ok((schema, missing))
}

// ---------------------------------------------------------------------- Schema

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Scalar(Type),
    Message(String),
    Enum(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    pub json: String,
    pub number: u32,
    pub kind: Kind,
    pub repeated: bool,
    /// Tells "not set" from the default value.
    pub presence: bool,
    pub packed: bool,
    pub oneof: Option<i32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub fields: Vec<Field>,
    pub map_entry: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Method {
    pub name: String,
    pub input: String,
    pub output: String,
    pub client_stream: bool,
    pub server_stream: bool,
}

impl Method {
    pub fn kind(&self) -> &'static str {
        match (self.client_stream, self.server_stream) {
            (false, false) => "Unary",
            (false, true) => "Server streaming",
            (true, false) => "Client streaming",
            (true, true) => "Bidirectional streaming",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    pub name: String,
    pub methods: Vec<Method>,
}

/// Names are full and start without a dot: `helloworld.HelloRequest`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Schema {
    pub messages: BTreeMap<String, Message>,
    pub enums: BTreeMap<String, Vec<(String, i32)>>,
    pub services: Vec<Service>,
}

fn join(scope: &str, name: &str) -> String {
    if scope.is_empty() { name.to_string() } else { format!("{scope}.{name}") }
}

impl Schema {
    pub fn build(files: &[FileDescriptorProto]) -> Result<Self, String> {
        let mut s = Schema::default();
        let mut raw: Vec<(String, &DescriptorProto, bool)> = Vec::new();
        for f in files {
            let proto3 = !matches!(f.syntax(), "" | "proto2");
            let mut todo: Vec<(String, &DescriptorProto)> = f.message_type.iter().map(|m| (join(f.package(), m.name()), m)).collect();
            let enums = |s: &mut Schema, scope: &str, list: &[EnumDescriptorProto]| {
                for e in list {
                    s.enums.insert(join(scope, e.name()), e.value.iter().map(|v| (v.name().to_string(), v.number())).collect());
                }
            };
            enums(&mut s, f.package(), &f.enum_type);
            while let Some((name, m)) = todo.pop() {
                enums(&mut s, &name, &m.enum_type);
                todo.extend(m.nested_type.iter().map(|n| (join(&name, n.name()), n)));
                s.messages.insert(name.clone(), Message::default());
                raw.push((name, m, proto3));
            }
        }
        for (name, m, proto3) in raw {
            let fields = m
                .field
                .iter()
                .map(|f| {
                    let kind = match &f.type_name {
                        Some(t) => s.find(&name, t).ok_or_else(|| format!("{name} uses the unknown type {t}"))?,
                        None => Kind::Scalar(f.r#type()),
                    };
                    let repeated = f.label() == Label::Repeated;
                    Ok(Field {
                        name: f.name().to_string(),
                        json: f.json_name.clone().unwrap_or_else(|| camel(f.name())),
                        number: f.number() as u32,
                        repeated,
                        presence: !repeated && (matches!(kind, Kind::Message(_)) || !proto3 || f.oneof_index.is_some() || f.proto3_optional()),
                        packed: f.options.as_ref().and_then(|o| o.packed).unwrap_or(proto3),
                        oneof: f.oneof_index.filter(|_| !f.proto3_optional()),
                        kind,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            let map_entry = m.options.as_ref().is_some_and(|o| o.map_entry());
            s.messages.insert(name, Message { fields, map_entry });
        }
        for f in files {
            for sv in &f.service {
                let full = join(f.package(), sv.name());
                let mut methods = Vec::new();
                for m in &sv.method {
                    let side = |t: &str| match s.find(&full, t) {
                        Some(Kind::Message(n)) => Ok(n),
                        _ => Err(format!("{full}/{} uses the unknown type {t}", m.name())),
                    };
                    methods.push(Method {
                        name: m.name().to_string(),
                        input: side(m.input_type())?,
                        output: side(m.output_type())?,
                        client_stream: m.client_streaming(),
                        server_stream: m.server_streaming(),
                    });
                }
                s.services.push(Service { name: full, methods });
            }
        }
        s.services.sort_by(|a, b| a.name.cmp(&b.name));
        s.services.dedup_by(|a, b| a.name == b.name);
        Ok(s)
    }

    /// A type as seen from `scope`: the innermost scope that has it wins.
    fn find(&self, scope: &str, name: &str) -> Option<Kind> {
        let known = |n: &str| {
            if self.messages.contains_key(n) {
                Some(Kind::Message(n.to_string()))
            } else {
                self.enums.contains_key(n).then(|| Kind::Enum(n.to_string()))
            }
        };
        if let Some(full) = name.strip_prefix('.') {
            return known(full);
        }
        let mut scope = scope;
        loop {
            if let Some(k) = known(&join(scope, name)) {
                return Some(k);
            }
            if scope.is_empty() {
                return None;
            }
            scope = scope.rfind('.').map_or("", |i| &scope[..i]);
        }
    }

    /// `pkg.Service/Method`, also with a dot or a leading slash.
    pub fn method(&self, path: &str) -> Option<(&Service, &Method)> {
        let path = path.trim().trim_start_matches('/');
        let (service, method) = path.rsplit_once('/').or_else(|| path.rsplit_once('.'))?;
        let s = self.services.iter().find(|s| s.name == service)?;
        Some((s, s.methods.iter().find(|m| m.name == method)?))
    }

    // ------------------------------------------------------------------ JSON → message

    pub fn encode(&self, name: &str, v: &Value) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        if let Some(short) = name.strip_prefix("google.protobuf.") {
            if let Some(simple) = well_known_in(short, v)? {
                return self.encode_fields(name, simple.as_object().unwrap_or(&Map::new()));
            }
            if short == "Any" {
                let mut o = v.as_object().cloned().unwrap_or_default();
                let url = o.remove("@type").and_then(|t| t.as_str().map(str::to_string)).ok_or("Any needs an “@type” such as type.googleapis.com/pkg.Message")?;
                let inner = url.rsplit('/').next().unwrap_or_default().to_string();
                let body = if inner.starts_with("google.protobuf.") { o.remove("value").unwrap_or(json!({})) } else { Value::Object(o) };
                let bytes = self.encode(&inner, &body)?;
                put_bytes(&mut out, 1, url.as_bytes());
                put_bytes(&mut out, 2, &bytes);
                return Ok(out);
            }
        }
        match v {
            Value::Null => Ok(out),
            Value::Object(o) => self.encode_fields(name, o),
            _ => Err(format!("{name} needs an object {{ }}")),
        }
    }

    fn encode_fields(&self, name: &str, o: &Map<String, Value>) -> Result<Vec<u8>, String> {
        let m = self.messages.get(name).ok_or_else(|| format!("The message {name} is not known"))?;
        let mut out = Vec::new();
        for (key, v) in o {
            let Some(f) = m.fields.iter().find(|f| f.json == *key || f.name == *key) else {
                let names: Vec<_> = m.fields.iter().map(|f| f.name.as_str()).collect();
                return Err(format!("{name} has no field “{key}”. Its fields: {}", if names.is_empty() { "none".into() } else { names.join(", ") }));
            };
            if v.is_null() && f.kind != Kind::Message("google.protobuf.Value".into()) {
                continue;
            }
            let at = |e: String| format!("{key}: {e}");
            if let Some(entry) = self.map_of(f) {
                let map = v.as_object().ok_or_else(|| at("needs an object { }".into()))?;
                for (k, v) in map {
                    let mut item = Vec::new();
                    self.put(&mut item, &entry.fields[0], &Value::String(k.clone())).map_err(at)?;
                    self.put(&mut item, &entry.fields[1], v).map_err(at)?;
                    put_bytes(&mut out, f.number, &item);
                }
            } else if f.repeated {
                let list = v.as_array().ok_or_else(|| at("needs a list [ ]".into()))?;
                if f.packed && !matches!(f.kind, Kind::Message(_) | Kind::Scalar(Type::String | Type::Bytes)) {
                    let mut all = Vec::new();
                    for v in list {
                        let mut one = Vec::new();
                        self.put(&mut one, f, v).map_err(at)?;
                        // The value without its tag.
                        let mut rest = &one[..];
                        varint(&mut rest)?;
                        all.extend_from_slice(rest);
                    }
                    if !all.is_empty() {
                        put_bytes(&mut out, f.number, &all);
                    }
                } else {
                    for v in list {
                        self.put(&mut out, f, v).map_err(at)?;
                    }
                }
            } else {
                self.put(&mut out, f, v).map_err(at)?;
            }
        }
        Ok(out)
    }

    fn map_of(&self, f: &Field) -> Option<&Message> {
        match &f.kind {
            Kind::Message(n) if f.repeated => self.messages.get(n).filter(|m| m.map_entry && m.fields.len() == 2),
            _ => None,
        }
    }

    /// One value with its tag.
    fn put(&self, out: &mut Vec<u8>, f: &Field, v: &Value) -> Result<(), String> {
        let int = || -> Result<i128, String> {
            match v {
                Value::Number(n) => n.as_i64().map(i128::from).or(n.as_u64().map(i128::from)).or(n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i128)),
                Value::String(s) => s.trim().parse().ok(),
                _ => None,
            }
            .ok_or_else(|| format!("{v} is not a whole number"))
        };
        let float = || -> Result<f64, String> {
            match v {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => match s.as_str() {
                    "Infinity" => Some(f64::INFINITY),
                    "-Infinity" => Some(f64::NEG_INFINITY),
                    other => other.parse().ok(),
                },
                _ => None,
            }
            .ok_or_else(|| format!("{v} is not a number"))
        };
        let within = |n: i128, low: i128, high: i128| if n < low || n > high { Err(format!("{n} is out of range")) } else { Ok(n) };
        let tag = |out: &mut Vec<u8>, wire: u32| put_varint(out, u64::from(f.number << 3 | wire));
        match &f.kind {
            Kind::Message(n) => put_bytes(out, f.number, &self.encode(n, v)?),
            Kind::Enum(n) => {
                let values = self.enums.get(n).ok_or("unknown enum")?;
                let number = match v {
                    Value::String(s) => values.iter().find(|x| x.0 == *s).map(|x| i128::from(x.1)).ok_or_else(|| {
                        format!("“{s}” is not one of {}", values.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(", "))
                    })?,
                    _ => int()?,
                };
                tag(out, 0);
                put_varint(out, number as i64 as u64);
            }
            Kind::Scalar(t) => match t {
                Type::String => put_bytes(out, f.number, v.as_str().map_or_else(|| v.to_string(), str::to_string).as_bytes()),
                Type::Bytes => {
                    let text = v.as_str().ok_or("needs Base64 text")?;
                    let bytes = B64.decode(text).or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(text.trim_end_matches('='))).map_err(|_| "is not valid Base64")?;
                    put_bytes(out, f.number, &bytes);
                }
                Type::Bool => {
                    let b = v.as_bool().or(match v.as_str() {
                        Some("true") => Some(true),
                        Some("false") => Some(false),
                        _ => None,
                    });
                    tag(out, 0);
                    put_varint(out, u64::from(b.ok_or_else(|| format!("{v} is not true or false"))?));
                }
                Type::Double => {
                    let n = float()?;
                    tag(out, 1);
                    out.extend(n.to_le_bytes());
                }
                Type::Float => {
                    let n = float()? as f32;
                    tag(out, 5);
                    out.extend(n.to_le_bytes());
                }
                Type::Int32 | Type::Sint32 | Type::Sfixed32 => {
                    let n = within(int()?, i32::MIN.into(), i32::MAX.into())? as i32;
                    match t {
                        Type::Sfixed32 => {
                            tag(out, 5);
                            out.extend(n.to_le_bytes());
                        }
                        Type::Sint32 => {
                            tag(out, 0);
                            put_varint(out, u64::from((n << 1 ^ n >> 31) as u32));
                        }
                        _ => {
                            tag(out, 0);
                            put_varint(out, i64::from(n) as u64);
                        }
                    }
                }
                Type::Int64 | Type::Sint64 | Type::Sfixed64 => {
                    let n = within(int()?, i64::MIN.into(), i64::MAX.into())? as i64;
                    match t {
                        Type::Sfixed64 => {
                            tag(out, 1);
                            out.extend(n.to_le_bytes());
                        }
                        Type::Sint64 => {
                            tag(out, 0);
                            put_varint(out, (n << 1 ^ n >> 63) as u64);
                        }
                        _ => {
                            tag(out, 0);
                            put_varint(out, n as u64);
                        }
                    }
                }
                Type::Uint32 | Type::Fixed32 => {
                    let n = within(int()?, 0, u32::MAX.into())? as u32;
                    if *t == Type::Fixed32 {
                        tag(out, 5);
                        out.extend(n.to_le_bytes());
                    } else {
                        tag(out, 0);
                        put_varint(out, n.into());
                    }
                }
                Type::Uint64 | Type::Fixed64 => {
                    let n = within(int()?, 0, u64::MAX.into())? as u64;
                    if *t == Type::Fixed64 {
                        tag(out, 1);
                        out.extend(n.to_le_bytes());
                    } else {
                        tag(out, 0);
                        put_varint(out, n);
                    }
                }
                Type::Group | Type::Message | Type::Enum => return Err("is not supported".into()),
            },
        }
        Ok(())
    }

    // ------------------------------------------------------------------ message → JSON

    pub fn decode(&self, name: &str, bytes: &[u8]) -> Result<Value, String> {
        let m = self.messages.get(name).ok_or_else(|| format!("The message {name} is not known"))?;
        let mut out = Map::new();
        let mut rest = bytes;
        while !rest.is_empty() {
            let tag = varint(&mut rest)?;
            let (number, wire) = ((tag >> 3) as u32, (tag & 7) as u8);
            let raw = take(&mut rest, wire)?;
            let Some(f) = m.fields.iter().find(|f| f.number == number) else { continue };
            if let (Some(entry), Raw::Bytes(b)) = (self.map_of(f), &raw) {
                let Value::Object(mut pair) = self.decode_entry(entry, b)? else { continue };
                let key = pair.remove("key").map(|k| k.as_str().map_or_else(|| k.to_string(), str::to_string)).unwrap_or_default();
                let slot = out.entry(f.json.clone()).or_insert_with(|| json!({}));
                slot[key] = pair.remove("value").unwrap_or(Value::Null);
            } else if f.repeated {
                let mut items = Vec::new();
                match (&raw, wire_of(&f.kind)) {
                    // Packed: the values follow each other.
                    (Raw::Bytes(b), w) if w != 2 => {
                        let mut b = *b;
                        while !b.is_empty() {
                            items.push(self.value(&f.kind, &take(&mut b, w)?)?);
                        }
                    }
                    _ => items.push(self.value(&f.kind, &raw)?),
                }
                if let Value::Array(list) = out.entry(f.json.clone()).or_insert_with(|| json!([])) {
                    list.extend(items);
                }
            } else {
                out.insert(f.json.clone(), self.value(&f.kind, &raw)?);
            }
        }
        if let Some(short) = name.strip_prefix("google.protobuf.") {
            if short == "Any" {
                let url = out.get("typeUrl").and_then(Value::as_str).unwrap_or_default().to_string();
                let inner = url.rsplit('/').next().unwrap_or_default();
                let body = B64.decode(out.get("value").and_then(Value::as_str).unwrap_or_default()).unwrap_or_default();
                return Ok(match self.decode(inner, &body) {
                    Ok(Value::Object(mut o)) => {
                        o.insert("@type".into(), url.into());
                        Value::Object(o)
                    }
                    Ok(other) => json!({ "@type": url, "value": other }),
                    Err(_) => json!({ "@type": url, "value": out.get("value") }),
                });
            }
            if let Some(v) = well_known_out(short, &out) {
                return Ok(v);
            }
        }
        // Fields without presence show their default, as they were not sent.
        let mut full = Map::new();
        for f in &m.fields {
            match out.remove(&f.json) {
                Some(v) => {
                    full.insert(f.json.clone(), v);
                }
                None if f.presence => {}
                None => {
                    let empty = if self.map_of(f).is_some() { json!({}) } else if f.repeated { json!([]) } else { self.zero(&f.kind) };
                    full.insert(f.json.clone(), empty);
                }
            }
        }
        Ok(Value::Object(full))
    }

    fn decode_entry(&self, entry: &Message, mut b: &[u8]) -> Result<Value, String> {
        let mut out = json!({ "key": self.zero(&entry.fields[0].kind), "value": self.zero(&entry.fields[1].kind) });
        while !b.is_empty() {
            let tag = varint(&mut b)?;
            let raw = take(&mut b, (tag & 7) as u8)?;
            match tag >> 3 {
                1 => out["key"] = self.value(&entry.fields[0].kind, &raw)?,
                2 => out["value"] = self.value(&entry.fields[1].kind, &raw)?,
                _ => {}
            }
        }
        Ok(out)
    }

    fn value(&self, kind: &Kind, raw: &Raw) -> Result<Value, String> {
        let wrong = || "The answer does not match the schema".to_string();
        Ok(match (kind, raw) {
            (Kind::Message(n), Raw::Bytes(b)) => self.decode(n, b)?,
            (Kind::Enum(n), Raw::Varint(v)) => {
                let number = *v as i64 as i32;
                self.enums.get(n).and_then(|e| e.iter().find(|x| x.1 == number)).map_or(json!(number), |x| json!(x.0))
            }
            (Kind::Scalar(t), raw) => match (t, raw) {
                (Type::String, Raw::Bytes(b)) => json!(String::from_utf8_lossy(b)),
                (Type::Bytes, Raw::Bytes(b)) => json!(B64.encode(b)),
                (Type::Bool, Raw::Varint(v)) => json!(*v != 0),
                (Type::Int32, Raw::Varint(v)) => json!(*v as i64 as i32),
                (Type::Int64, Raw::Varint(v)) => json!((*v as i64).to_string()),
                (Type::Uint32, Raw::Varint(v)) => json!(*v as u32),
                (Type::Uint64, Raw::Varint(v)) => json!(v.to_string()),
                (Type::Sint32, Raw::Varint(v)) => json!((*v as u32 >> 1) as i32 ^ -((*v & 1) as i32)),
                (Type::Sint64, Raw::Varint(v)) => json!(((v >> 1) as i64 ^ -((v & 1) as i64)).to_string()),
                (Type::Fixed32, Raw::Four(b)) => json!(u32::from_le_bytes(*b)),
                (Type::Sfixed32, Raw::Four(b)) => json!(i32::from_le_bytes(*b)),
                (Type::Float, Raw::Four(b)) => {
                    let f = f32::from_le_bytes(*b);
                    // Through text, so 0.1 does not become 0.10000000149.
                    number(f.to_string().parse().unwrap_or(f.into()))
                }
                (Type::Fixed64, Raw::Eight(b)) => json!(u64::from_le_bytes(*b).to_string()),
                (Type::Sfixed64, Raw::Eight(b)) => json!(i64::from_le_bytes(*b).to_string()),
                (Type::Double, Raw::Eight(b)) => number(f64::from_le_bytes(*b)),
                _ => return Err(wrong()),
            },
            _ => return Err(wrong()),
        })
    }

    fn zero(&self, kind: &Kind) -> Value {
        match kind {
            Kind::Message(_) => Value::Null,
            Kind::Enum(n) => self.enums.get(n).and_then(|e| e.first()).map_or(json!(0), |x| json!(x.0)),
            Kind::Scalar(t) => match t {
                Type::String | Type::Bytes => json!(""),
                Type::Bool => json!(false),
                Type::Int64 | Type::Uint64 | Type::Sint64 | Type::Fixed64 | Type::Sfixed64 => json!("0"),
                Type::Float | Type::Double => json!(0.0),
                _ => json!(0),
            },
        }
    }

    /// A message to start from, with every field and one item in each list.
    pub fn sample(&self, name: &str) -> Value {
        self.sample_at(name, 0)
    }

    fn sample_at(&self, name: &str, depth: usize) -> Value {
        match name {
            "google.protobuf.Timestamp" => return json!("2026-01-01T00:00:00Z"),
            "google.protobuf.Duration" => return json!("1.5s"),
            "google.protobuf.Struct" => return json!({ "key": "value" }),
            "google.protobuf.Value" => return json!("value"),
            "google.protobuf.FieldMask" => return json!("name"),
            "google.protobuf.Any" => return json!({ "@type": "type.googleapis.com/" }),
            _ => {}
        }
        let mut out = Map::new();
        let mut used = HashSet::new();
        for f in self.messages.get(name).into_iter().flat_map(|m| &m.fields) {
            // Only one field of a oneof can be set.
            if f.oneof.is_some_and(|o| !used.insert(o)) {
                continue;
            }
            let one = |kind: &Kind| match kind {
                Kind::Message(n) if depth < 4 => self.sample_at(n, depth + 1),
                Kind::Message(_) => json!({}),
                Kind::Scalar(Type::String) => json!("string"),
                other => self.zero(other),
            };
            let v = match self.map_of(f) {
                Some(entry) => json!({ "key": one(&entry.fields[1].kind) }),
                None if f.repeated => json!([one(&f.kind)]),
                None => one(&f.kind),
            };
            out.insert(f.json.clone(), v);
        }
        Value::Object(out)
    }
}

fn number(f: f64) -> Value {
    if f.is_nan() {
        json!("NaN")
    } else if f.is_infinite() {
        json!(if f > 0.0 { "Infinity" } else { "-Infinity" })
    } else {
        json!(f)
    }
}

/// Well-known types written in their short form, as an object with their real fields.
fn well_known_in(short: &str, v: &Value) -> Result<Option<Value>, String> {
    Ok(match (short, v) {
        ("Timestamp", Value::String(s)) => {
            let t = chrono::DateTime::parse_from_rfc3339(s).map_err(|_| format!("“{s}” is not a time such as 2026-01-31T10:00:00Z"))?;
            Some(json!({ "seconds": t.timestamp(), "nanos": t.timestamp_subsec_nanos() }))
        }
        ("Duration", Value::String(s)) => {
            let n: f64 = s.trim_end_matches('s').parse().map_err(|_| format!("“{s}” is not a duration such as 1.5s"))?;
            Some(json!({ "seconds": n.trunc() as i64, "nanos": (n.fract() * 1e9).round() as i64 }))
        }
        ("FieldMask", Value::String(s)) => Some(json!({ "paths": s.split(',').map(str::trim).filter(|p| !p.is_empty()).collect::<Vec<_>>() })),
        ("Struct", Value::Object(_)) => Some(json!({ "fields": v })),
        ("ListValue", Value::Array(_)) => Some(json!({ "values": v })),
        ("Value", v) => Some(match v {
            Value::Null => json!({ "null_value": 0 }),
            Value::Bool(b) => json!({ "bool_value": b }),
            Value::Number(n) => json!({ "number_value": n }),
            Value::String(s) => json!({ "string_value": s }),
            Value::Array(_) => json!({ "list_value": v }),
            Value::Object(_) => json!({ "struct_value": v }),
        }),
        (w, v) if w.ends_with("Value") && w != "ListValue" && !v.is_object() => Some(json!({ "value": v })),
        _ => None,
    })
}

fn well_known_out(short: &str, o: &Map<String, Value>) -> Option<Value> {
    let int = |k: &str| o.get(k).map_or(0, |v| v.as_i64().or(v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0));
    Some(match short {
        "Timestamp" => {
            let t = chrono::DateTime::from_timestamp(int("seconds"), int("nanos") as u32)?;
            json!(t.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true))
        }
        "Duration" => json!(format!("{}s", int("seconds") as f64 + int("nanos") as f64 / 1e9)),
        "FieldMask" => json!(o.get("paths").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(",")),
        "Struct" => o.get("fields").cloned().unwrap_or(json!({})),
        "ListValue" => o.get("values").cloned().unwrap_or(json!([])),
        "Value" => o.iter().next().map_or(Value::Null, |(k, v)| if k == "nullValue" { Value::Null } else { v.clone() }),
        "DoubleValue" | "FloatValue" => o.get("value").cloned().unwrap_or(json!(0.0)),
        "Int64Value" | "UInt64Value" => o.get("value").cloned().unwrap_or(json!("0")),
        "Int32Value" | "UInt32Value" => o.get("value").cloned().unwrap_or(json!(0)),
        "BoolValue" => o.get("value").cloned().unwrap_or(json!(false)),
        "StringValue" | "BytesValue" => o.get("value").cloned().unwrap_or(json!("")),
        _ => return None,
    })
}

// ---------------------------------------------------------------------- Wire

enum Raw<'a> {
    Varint(u64),
    Four([u8; 4]),
    Eight([u8; 8]),
    Bytes(&'a [u8]),
}

fn wire_of(kind: &Kind) -> u8 {
    match kind {
        Kind::Message(_) | Kind::Scalar(Type::String | Type::Bytes) => 2,
        Kind::Scalar(Type::Double | Type::Fixed64 | Type::Sfixed64) => 1,
        Kind::Scalar(Type::Float | Type::Fixed32 | Type::Sfixed32) => 5,
        _ => 0,
    }
}

fn put_varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn put_bytes(out: &mut Vec<u8>, number: u32, bytes: &[u8]) {
    put_varint(out, u64::from(number << 3 | 2));
    put_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn varint(b: &mut &[u8]) -> Result<u64, String> {
    let mut n = 0u64;
    for i in 0..10 {
        let (&x, rest) = b.split_first().ok_or("The message ends too early")?;
        *b = rest;
        n |= u64::from(x & 0x7f) << (7 * i);
        if x & 0x80 == 0 {
            return Ok(n);
        }
    }
    Err("The message is damaged".into())
}

fn take<'a>(b: &mut &'a [u8], wire: u8) -> Result<Raw<'a>, String> {
    let mut part = |n: usize| -> Result<&'a [u8], String> {
        if b.len() < n {
            return Err("The message ends too early".into());
        }
        let (a, rest) = b.split_at(n);
        *b = rest;
        Ok(a)
    };
    Ok(match wire {
        1 => Raw::Eight(part(8)?.try_into().unwrap_or_default()),
        5 => Raw::Four(part(4)?.try_into().unwrap_or_default()),
        0 => Raw::Varint(varint(b)?),
        2 => {
            let n = varint(b)? as usize;
            if b.len() < n {
                return Err("The message ends too early".into());
            }
            let (a, rest) = b.split_at(n);
            *b = rest;
            Raw::Bytes(a)
        }
        _ => return Err("The message is damaged".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"
        // A shop
        syntax = "proto3";
        package shop.v1;
        import "google/protobuf/timestamp.proto";
        import "google/protobuf/struct.proto";
        import "google/protobuf/wrappers.proto";
        option go_package = "x";
        service Orders {
          rpc Get (GetRequest) returns (Order) { option (google.api.http) = { get: "/v1/{id}" }; }
          rpc Watch (stream GetRequest) returns (stream .shop.v1.Order);
        }
        message GetRequest { string id = 1 [(rules).string = { min_len: 1 }, json_name = "orderId"]; }
        message Order {
          reserved 9, 10 to 12;
          enum State { UNKNOWN = 0; PAID = 1 [deprecated = true]; }
          message Line { string sku = 1; int32 count = 2; sint64 change = 3; }
          State state = 1;
          repeated Line lines = 2;
          map<string, double> prices = 3;
          repeated int32 codes = 4;
          oneof way { string mail = 5; bytes blob = 6; }
          optional bool gift = 7;
          google.protobuf.Timestamp made_at = 8;
          google.protobuf.Struct extra = 13;
          google.protobuf.Int64Value big = 14;
          uint64 total = 15;
          float rate = 16;
        }
    "#;

    fn schema() -> Schema {
        let mut files = vec![parse("shop.proto", SRC).unwrap()];
        for d in files[0].dependency.clone() {
            files.push(parse(&d, &builtin(&d).unwrap()).unwrap());
        }
        Schema::build(&files).unwrap()
    }

    #[test]
    fn a_file_is_read() {
        let s = schema();
        let (_, get) = s.method("shop.v1.Orders/Get").unwrap();
        assert_eq!((get.kind(), get.input.as_str()), ("Unary", "shop.v1.GetRequest"));
        assert_eq!(s.method("shop.v1.Orders/Watch").unwrap().1.kind(), "Bidirectional streaming");
        assert_eq!(s.messages["shop.v1.GetRequest"].fields[0].json, "orderId");
        assert_eq!(s.enums["shop.v1.Order.State"][1], ("PAID".to_string(), 1));
        assert!(parse("x", "message A { string a = 1 }").unwrap_err().starts_with("line 1"));
    }

    #[test]
    fn messages_survive_the_round_trip() {
        let s = schema();
        let order = json!({
            "state": "PAID",
            "lines": [{ "sku": "a", "count": -2, "change": "-5" }, { "sku": "", "count": 0, "change": "0" }],
            "prices": { "eur": 1.5 },
            "codes": [1, 300, -1],
            "blob": "AQI=",
            "gift": false,
            "madeAt": "2026-01-02T03:04:05.500Z",
            "extra": { "a": [1.0, null, { "b": true }] },
            "big": "9007199254740993",
            "total": "18446744073709551615",
            "rate": 0.1
        });
        let bytes = s.encode("shop.v1.Order", &order).unwrap();
        assert_eq!(s.decode("shop.v1.Order", &bytes).unwrap(), order);
        // Known bytes: field 1 as text "ab".
        assert_eq!(s.encode("shop.v1.GetRequest", &json!({ "id": "ab" })).unwrap(), [0x0a, 2, b'a', b'b']);
        // prost reads the same Struct.
        let st = s.encode("google.protobuf.Struct", &json!({ "a": 1 })).unwrap();
        let read = <prost_types::Struct as prost::Message>::decode(&st[..]).unwrap();
        assert!(read.fields.contains_key("a"));
    }

    #[test]
    fn mistakes_name_the_field() {
        let s = schema();
        let e = |v| s.encode("shop.v1.Order", &v).unwrap_err();
        assert!(e(json!({ "stat": 1 })).contains("no field “stat”"));
        assert!(e(json!({ "lines": [{ "count": 99999999999i64 }] })).starts_with("lines: count: 99999999999"));
        assert!(e(json!({ "state": "NOPE" })).contains("UNKNOWN, PAID"));
        assert!(s.encode("shop.v1.Order", &s.sample("shop.v1.Order")).is_ok());
    }
}
