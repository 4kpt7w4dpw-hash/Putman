//! gRPC over HTTP/2, with the schema from `.proto` files or server reflection.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use bytes::Bytes;
use http_body_util::{BodyExt, StreamBody};
use hyper::body::Frame;
use hyper::client::conn::http2;
use hyper_util::rt::{TokioExecutor, TokioIo};
use prost::Message as _;
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

use crate::core::proto::{self, Schema};

type Pairs = Vec<(String, String)>;
type Body = http_body_util::combinators::UnsyncBoxBody<Bytes, Infallible>;

const CONNECT: Duration = Duration::from_secs(15);
const STRUCT: &str = "google.protobuf.Struct";

#[derive(Debug, Clone, Default)]
pub struct GrpcUnaryResult {
    pub status: String,
    pub grpc_status: i32,
    pub grpc_message: String,
    pub body_json: String,
    pub elapsed_ms: u128,
    pub error: Option<String>,
    pub log: Vec<String>,
    pub headers: Pairs,
    pub trailers: Pairs,
}

/// Where to call and how.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GrpcTarget {
    /// `localhost:50051`, `grpc://`, `grpcs://`, `http://` or `https://`.
    pub endpoint: String,
    /// `package.Service/Method`
    pub method: String,
    pub metadata: Pairs,
    pub skip_verify: bool,
    /// 0 waits without end.
    pub timeout_ms: u64,
    /// `.proto` files. Empty asks the server for its schema.
    pub protos: Vec<String>,
    pub folders: Vec<String>,
}

pub enum GrpcEvent {
    Headers(Pairs),
    Message(Bytes),
    End { status: i32, message: String, trailers: Pairs },
}

pub fn status_name(code: i32) -> &'static str {
    [
        "OK", "CANCELLED", "UNKNOWN", "INVALID_ARGUMENT", "DEADLINE_EXCEEDED", "NOT_FOUND", "ALREADY_EXISTS", "PERMISSION_DENIED",
        "RESOURCE_EXHAUSTED", "FAILED_PRECONDITION", "ABORTED", "OUT_OF_RANGE", "UNIMPLEMENTED", "INTERNAL", "UNAVAILABLE", "DATA_LOSS",
        "UNAUTHENTICATED",
    ]
    .get(code as usize)
    .copied()
    .unwrap_or("UNKNOWN")
}

/// TLS that trusts public authorities, or anyone when `skip` is set.
pub fn tls_config(skip: bool, http2: bool) -> Result<Arc<tokio_rustls::rustls::ClientConfig>, String> {
    use tokio_rustls::rustls::{crypto::ring, ClientConfig, RootCertStore};
    let provider = Arc::new(ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().map_err(|e| e.to_string())?;
    let mut config = if skip {
        builder.dangerous().with_custom_certificate_verifier(Arc::new(AnyCertificate)).with_no_client_auth()
    } else {
        builder.with_root_certificates(RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() }).with_no_client_auth()
    };
    if http2 {
        config.alpn_protocols = vec![b"h2".to_vec()];
    }
    Ok(Arc::new(config))
}

/// For requests whose "SSL certificate verification" is off.
#[derive(Debug)]
struct AnyCertificate;

mod no_verify {
    use tokio_rustls::rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use tokio_rustls::rustls::{crypto::ring, DigitallySignedStruct, Error, SignatureScheme};

    impl ServerCertVerifier for super::AnyCertificate {
        fn verify_server_cert(&self, _: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, Error> {
            Ok(ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
            Ok(HandshakeSignatureValid::assertion())
        }
        fn verify_tls13_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
            Ok(HandshakeSignatureValid::assertion())
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            ring::default_provider().signature_verification_algorithms.supported_schemes()
        }
    }
}

struct Place {
    host: String,
    port: u16,
    tls: bool,
}

fn place(endpoint: &str) -> Result<Place, String> {
    let e = endpoint.trim().trim_end_matches('/');
    let (tls, rest) = match e.split_once("://") {
        Some(("https" | "grpcs", r)) => (true, r),
        Some(("http" | "grpc", r)) => (false, r),
        Some((other, _)) => return Err(format!("{other}:// is not a gRPC address")),
        None => (e.ends_with(":443"), e),
    };
    let rest = rest.split('/').next().unwrap_or_default();
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) if !p.contains(']') => (h, p.parse().map_err(|_| format!("“{p}” is not a port"))?),
        _ => (rest, if tls { 443 } else { 80 }),
    };
    if host.is_empty() {
        return Err("Enter the address of the server, such as localhost:50051".into());
    }
    Ok(Place { host: host.to_string(), port, tls })
}

async fn connect(t: &GrpcTarget) -> Result<(http2::SendRequest<Body>, String), String> {
    let p = place(&t.endpoint)?;
    let at = format!("{}:{}", p.host, p.port);
    let host = p.host.trim_matches(['[', ']']).to_string();
    let tcp = tokio::time::timeout(CONNECT, TcpStream::connect((host.as_str(), p.port)))
        .await
        .map_err(|_| format!("{at} did not answer"))?
        .map_err(|e| format!("Could not connect to {at}: {e}"))?;
    let _ = tcp.set_nodelay(true);
    let sender = if p.tls {
        let name = tokio_rustls::rustls::pki_types::ServerName::try_from(host).map_err(|e| e.to_string())?;
        let tls = tokio_rustls::TlsConnector::from(tls_config(t.skip_verify, true)?).connect(name, tcp).await.map_err(|e| format!("TLS with {at}: {e}"))?;
        let (sender, conn) = http2::handshake(TokioExecutor::new(), TokioIo::new(tls)).await.map_err(|e| format!("{at} does not speak HTTP/2: {e}"))?;
        tokio::spawn(conn);
        sender
    } else {
        let (sender, conn) = http2::handshake(TokioExecutor::new(), TokioIo::new(tcp)).await.map_err(|e| format!("{at} does not speak HTTP/2: {e}"))?;
        tokio::spawn(conn);
        sender
    };
    Ok((sender, format!("{}://{at}", if p.tls { "https" } else { "http" })))
}

fn pairs(h: &hyper::HeaderMap) -> Pairs {
    h.iter().map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect()
}

fn frame(msg: &[u8]) -> Bytes {
    let mut out = Vec::with_capacity(5 + msg.len());
    out.push(0);
    out.extend((msg.len() as u32).to_be_bytes());
    out.extend_from_slice(msg);
    out.into()
}

/// Takes whole messages out of the bytes received so far.
fn unframe(buffer: &mut Vec<u8>) -> Result<Vec<Bytes>, String> {
    let (mut out, mut at) = (Vec::new(), 0);
    while let Some(head) = buffer.get(at..at + 5) {
        let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
        let Some(body) = buffer.get(at + 5..at + 5 + len) else { break };
        out.push(if head[0] == 1 {
            let mut plain = Vec::new();
            flate2::read::GzDecoder::new(body).read_to_end(&mut plain).map_err(|e| format!("The server compressed a message in an unknown way: {e}"))?;
            plain.into()
        } else {
            Bytes::copy_from_slice(body)
        });
        at += 5 + len;
    }
    buffer.drain(..at);
    Ok(out)
}

/// Runs one call of any kind. The request ends when `input` is closed.
pub async fn call(t: &GrpcTarget, method: &str, input: UnboundedReceiver<Vec<u8>>, mut on: impl FnMut(GrpcEvent)) -> Result<(), String> {
    let (mut sender, base) = connect(t).await?;
    let stream = futures_util::stream::unfold(input, |mut rx| async move {
        let msg = rx.recv().await?;
        Some((Ok::<_, Infallible>(Frame::data(frame(&msg))), rx))
    });
    let mut req = hyper::Request::builder()
        .method(hyper::Method::POST)
        .uri(format!("{base}/{}", method.trim_start_matches('/')))
        .header("content-type", "application/grpc")
        .header("te", "trailers")
        .header("grpc-accept-encoding", "identity,gzip")
        .header("user-agent", "PutMan grpc");
    if t.timeout_ms > 0 {
        req = req.header("grpc-timeout", format!("{}m", t.timeout_ms.min(99_999_999)));
    }
    for (k, v) in &t.metadata {
        let own = ["content-type", "te", "user-agent"].iter().any(|x| k.eq_ignore_ascii_case(x));
        if let (false, Ok(k), Ok(v)) = (own, hyper::header::HeaderName::from_bytes(k.trim().as_bytes()), hyper::header::HeaderValue::from_str(v)) {
            req = req.header(k, v);
        }
    }
    let req = req.body(StreamBody::new(stream).boxed_unsync()).map_err(|e| e.to_string())?;
    let work = async {
        let res = sender.send_request(req).await.map_err(|e| format!("The call failed: {e}"))?;
        let (parts, mut body) = res.into_parts();
        let headers = pairs(&parts.headers);
        // A call refused at once has its status in the headers.
        let mut end = parts.headers.contains_key("grpc-status").then(|| parts.headers.clone());
        on(GrpcEvent::Headers(headers));
        if !parts.status.is_success() {
            return Err(format!("The server answered HTTP {}, not gRPC", parts.status));
        }
        let mut buffer = Vec::new();
        while let Some(f) = body.frame().await {
            let f = f.map_err(|e| format!("The connection broke: {e}"))?;
            match f.into_data() {
                Ok(data) => {
                    buffer.extend_from_slice(&data);
                    for m in unframe(&mut buffer)? {
                        on(GrpcEvent::Message(m));
                    }
                }
                Err(f) => end = f.into_trailers().ok().or(end),
            }
        }
        let end = end.unwrap_or_default();
        let text = |k: &str| end.get(k).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        let message = urlencoding::decode(&text("grpc-message")).map(|c| c.into_owned()).unwrap_or_else(|_| text("grpc-message"));
        // Without a status the server ended the call in a wrong way.
        on(GrpcEvent::End { status: text("grpc-status").parse().unwrap_or(2), message, trailers: pairs(&end) });
        Ok(())
    };
    if t.timeout_ms == 0 {
        return work.await;
    }
    tokio::time::timeout(Duration::from_millis(t.timeout_ms), work).await.map_err(|_| format!("No answer after {} ms", t.timeout_ms))?
}

// ---------------------------------------------------------------------- Schema

const REFLECTION: &str = r#"syntax = "proto3";
message Req { string host = 1; string file_by_filename = 3; string file_containing_symbol = 4; string list_services = 7; }
message Res { Files file_descriptor_response = 4; List list_services_response = 6; Fault error_response = 7; }
message Files { repeated bytes file_descriptor_proto = 1; }
message List { repeated Entry service = 1; }
message Entry { string name = 1; }
message Fault { int32 error_code = 1; string error_message = 2; }"#;

async fn ask(t: &GrpcTarget, service: &str, s: &Schema, questions: Vec<Value>) -> Result<Vec<Value>, String> {
    let (tx, rx) = unbounded_channel();
    for q in &questions {
        let _ = tx.send(s.encode("Req", q)?);
    }
    drop(tx);
    let (mut out, mut fault) = (Vec::new(), None);
    let t = GrpcTarget { timeout_ms: 15_000, ..t.clone() };
    call(&t, &format!("{service}/ServerReflectionInfo"), rx, |e| match e {
        GrpcEvent::Message(m) => out.extend(s.decode("Res", &m)),
        GrpcEvent::End { status, message, .. } if status != 0 => fault = Some((status, message)),
        _ => {}
    })
    .await?;
    match fault {
        Some((status, message)) if out.is_empty() => Err(format!("{} {message}", status_name(status))),
        _ => Ok(out),
    }
}

/// Asks the server for its services and their types.
pub async fn reflect(t: &GrpcTarget) -> Result<Schema, String> {
    let s = Schema::build(&[proto::parse("reflection", REFLECTION)?])?;
    let mut service = "grpc.reflection.v1.ServerReflection";
    let first = vec![json!({ "listServices": "*" })];
    let list = match ask(t, service, &s, first.clone()).await {
        Ok(l) => l,
        Err(e) if e.starts_with("UNIMPLEMENTED") || e.starts_with("UNKNOWN") => {
            service = "grpc.reflection.v1alpha.ServerReflection";
            ask(t, service, &s, first).await.map_err(|e| format!("The server does not offer reflection ({e}). Choose a .proto file instead"))?
        }
        Err(e) => return Err(e),
    };
    let names: Vec<String> = list
        .iter()
        .flat_map(|r| r["listServicesResponse"]["service"].as_array().cloned().unwrap_or_default())
        .filter_map(|n| n["name"].as_str().map(str::to_string))
        .filter(|n| !n.starts_with("grpc.reflection."))
        .collect();
    let mut files: HashMap<String, prost_types::FileDescriptorProto> = HashMap::new();
    let mut questions: Vec<Value> = names.iter().map(|n| json!({ "fileContainingSymbol": n })).collect();
    // Files name the files they need; those the server left out are asked for next.
    for _ in 0..12 {
        if questions.is_empty() {
            break;
        }
        for r in ask(t, service, &s, std::mem::take(&mut questions)).await? {
            for f in r["fileDescriptorResponse"]["fileDescriptorProto"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                let bytes = base64::engine::general_purpose::STANDARD.decode(f).unwrap_or_default();
                let file = prost_types::FileDescriptorProto::decode(&bytes[..]).map_err(|e| format!("The schema of the server is damaged: {e}"))?;
                files.insert(file.name().to_string(), file);
            }
        }
        let mut needed: Vec<String> = files.values().flat_map(|f| f.dependency.clone()).filter(|d| !files.contains_key(d)).collect();
        needed.sort();
        needed.dedup();
        questions = needed.into_iter().map(|d| json!({ "fileByFilename": d })).collect();
    }
    let schema = Schema::build(&files.into_values().collect::<Vec<_>>())?;
    if schema.services.is_empty() {
        return Err("The server lists no services".into());
    }
    Ok(schema)
}

static SCHEMAS: Mutex<Option<HashMap<String, Arc<Schema>>>> = Mutex::new(None);

fn key(t: &GrpcTarget) -> String {
    if t.protos.is_empty() { t.endpoint.trim().to_string() } else { format!("{:?}{:?}", t.protos, t.folders) }
}

/// The schema when it was read before.
pub fn known_schema(t: &GrpcTarget) -> Option<Arc<Schema>> {
    SCHEMAS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&key(t)).cloned()
}

pub async fn schema_of(t: &GrpcTarget, again: bool) -> Result<Arc<Schema>, String> {
    if let (false, Some(s)) = (again, known_schema(t)) {
        return Ok(s);
    }
    let schema = if t.protos.is_empty() {
        reflect(t).await?
    } else {
        let (protos, folders) = (t.protos.clone(), t.folders.clone());
        tokio::task::spawn_blocking(move || proto::load(&protos, &folders)).await.map_err(|e| e.to_string())??.0
    };
    let schema = Arc::new(schema);
    SCHEMAS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(key(t), schema.clone());
    Ok(schema)
}

// ---------------------------------------------------------------------- One request, one answer

/// One message in, one or more out. Several answers come as a list.
pub async fn unary(t: &GrpcTarget, body: &str) -> GrpcUnaryResult {
    let started = Instant::now();
    let mut r = GrpcUnaryResult { status: "ERROR".into(), grpc_status: -1, ..Default::default() };
    if let Err(e) = unary_into(t, body, &mut r).await {
        r.log.push(format!("grpc error: {e}"));
        r.error = Some(e);
    }
    r.elapsed_ms = started.elapsed().as_millis();
    r.log.push(format!("grpc: {} ({} ms)", r.status, r.elapsed_ms));
    r
}

async fn unary_into(t: &GrpcTarget, body: &str, r: &mut GrpcUnaryResult) -> Result<(), String> {
    r.log.push(format!("grpc: {}/{} with {} metadata", t.endpoint.trim_end_matches('/'), t.method.trim_start_matches('/'), t.metadata.len()));
    let json: Value = if body.trim().is_empty() { json!({}) } else { serde_json::from_str(body).map_err(|e| format!("The message is not valid JSON: {e}"))? };
    let (schema, input, output) = match schema_of(t, false).await {
        Ok(s) => {
            let (_, m) = s.method(&t.method).ok_or_else(|| format!("The schema has no method “{}”", t.method))?;
            let names = (m.input.clone(), m.output.clone());
            (s, names.0, names.1)
        }
        // A server without reflection: send the JSON as google.protobuf.Struct.
        Err(e) if t.protos.is_empty() => {
            r.log.push(format!("grpc: no schema ({e}). The message is sent as {STRUCT}"));
            let file = proto::parse("struct", &proto::builtin("google/protobuf/struct.proto").unwrap_or_default())?;
            (Arc::new(Schema::build(&[file])?), STRUCT.to_string(), STRUCT.to_string())
        }
        Err(e) => return Err(e),
    };
    let list = match json {
        Value::Array(l) if input != STRUCT => l,
        other => vec![other],
    };
    let (tx, rx) = unbounded_channel();
    for one in &list {
        let _ = tx.send(schema.encode(&input, one)?);
    }
    drop(tx);
    let (mut answers, mut end) = (Vec::new(), None);
    let mut headers = Vec::new();
    call(t, &t.method, rx, |e| match e {
        GrpcEvent::Headers(h) => headers = h,
        GrpcEvent::Message(m) => answers.push(schema.decode(&output, &m).unwrap_or_else(|e| json!({ "error": e, "raw": base64::engine::general_purpose::STANDARD.encode(&m) }))),
        GrpcEvent::End { status, message, trailers } => end = Some((status, message, trailers)),
    })
    .await?;
    let (status, message, trailers) = end.ok_or("The call ended without a status")?;
    r.headers = headers;
    r.trailers = trailers;
    r.grpc_status = status;
    r.status = format!("{status} {}", status_name(status));
    let body = if answers.len() == 1 { answers.remove(0) } else { Value::Array(answers) };
    if body != json!([]) {
        r.body_json = serde_json::to_string_pretty(&body).unwrap_or_default();
    }
    if status != 0 {
        r.error = Some(format!("{status} {}{}{message}", status_name(status), if message.is_empty() { "" } else { ": " }));
    }
    r.grpc_message = message;
    Ok(())
}

/// Same as [`unary`], for code that is not async.
pub fn grpc_unary_target(t: GrpcTarget, body: String) -> GrpcUnaryResult {
    std::thread::spawn(move || crate::core::live::runtime().block_on(unary(&t, &body))).join().unwrap_or_else(|_| GrpcUnaryResult {
        status: "ERROR".into(),
        grpc_status: -1,
        error: Some("The gRPC call stopped unexpectedly".into()),
        ..Default::default()
    })
}

/// Call by address, `pkg.Svc/Method` and JSON body.
pub fn grpc_unary_with_headers(endpoint: &str, method: &str, json_body: &str, headers: &[(String, String)]) -> GrpcUnaryResult {
    let t = GrpcTarget { endpoint: endpoint.into(), method: method.into(), metadata: headers.to_vec(), timeout_ms: 30_000, ..Default::default() };
    grpc_unary_target(t, json_body.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_taken_apart() {
        let mut b = [frame(b"hello"), frame(b""), frame(b"abc")].concat();
        b.truncate(b.len() - 1);
        assert_eq!(unframe(&mut b).unwrap(), [Bytes::from_static(b"hello"), Bytes::new()]);
        assert_eq!(b.len(), 7);
    }

    #[test]
    fn addresses() {
        let p = |e: &str| place(e).map(|p| (p.host, p.port, p.tls)).unwrap();
        assert_eq!(p("localhost:50051"), ("localhost".into(), 50051, false));
        assert_eq!(p("grpcs://api.dev/x"), ("api.dev".into(), 443, true));
        assert_eq!(p("api.dev:443"), ("api.dev".into(), 443, true));
        assert_eq!(p("http://[::1]:80"), ("[::1]".into(), 80, false));
        assert!(place("ftp://x").is_err());
    }

    /// A small server that answers every call with the request it got, twice.
    #[test]
    fn a_call_reaches_a_server() {
        use hyper::service::service_fn;
        let rt = crate::core::live::runtime();
        let r = rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move {
                while let Ok((tcp, _)) = listener.accept().await {
                    let service = service_fn(|req: hyper::Request<hyper::body::Incoming>| async move {
                        if req.uri().path().contains("reflection") {
                            let body = StreamBody::new(futures_util::stream::iter(Vec::<Result<Frame<Bytes>, Infallible>>::new())).boxed_unsync();
                            return Ok::<_, Infallible>(hyper::Response::builder().header("grpc-status", "12").body(body).unwrap());
                        }
                        let asked = req.headers().get("x-who").cloned().unwrap();
                        let got = req.into_body().collect().await.unwrap().to_bytes();
                        let mut t = hyper::HeaderMap::new();
                        t.insert("grpc-status", "0".parse().unwrap());
                        t.insert("x-who", asked);
                        let parts = vec![Ok(Frame::data(got.clone())), Ok(Frame::data(got)), Ok(Frame::trailers(t))];
                        Ok(hyper::Response::new(StreamBody::new(futures_util::stream::iter(parts)).boxed_unsync()))
                    });
                    tokio::spawn(hyper::server::conn::http2::Builder::new(TokioExecutor::new()).serve_connection(TokioIo::new(tcp), service));
                }
            });
            let t = GrpcTarget {
                endpoint: format!("127.0.0.1:{port}"),
                method: "a.B/C".into(),
                metadata: vec![("x-who".into(), "me".into())],
                timeout_ms: 5_000,
                ..Default::default()
            };
            unary(&t, r#"{"a":1,"b":["x"]}"#).await
        });
        assert_eq!(r.error, None);
        assert_eq!(serde_json::from_str::<Value>(&r.body_json).unwrap(), json!([{ "a": 1.0, "b": ["x"] }, { "a": 1.0, "b": ["x"] }]));
        assert!(r.trailers.contains(&("x-who".to_string(), "me".to_string())));
    }
}
