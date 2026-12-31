//! Opens connections and sends messages for the request on screen, with its variables filled in.

use dioxus::prelude::*;
use serde_json::{json, Value};
use uuid::Uuid;

use super::state::WorkbenchState;
use crate::core::live::{self, LiveCmd, LiveState, LiveTarget, McpLink, Socket};
use crate::core::{split_mcp_args, AuthType, GrpcTarget, RequestDraft, RequestProtocol, VariableContext};
use crate::runtime::connection_auth;
use crate::ui::ToastLevel;

/// Protocols that keep a connection open.
pub fn is_live(p: RequestProtocol) -> bool {
    use RequestProtocol as P;
    matches!(p, P::WebSocket | P::SocketIo | P::Mqtt | P::GraphqlWs | P::Mcp)
}

fn ready(st: WorkbenchState, req: &RequestDraft) -> Result<(VariableContext, Socket), String> {
    let vars = st.effective_vars_for_request(req);
    let effective = st.effective_draft_for_codegen(req);
    let resolved = crate::core::substitute_path_params(&vars.resolve_string(&req.url), &req.path_params);
    let (url, headers) = connection_auth(&effective, &vars, &resolved)?;
    // Headers PutMan lists for show are set by the connection itself.
    let shown = req.protocol.auto_generated_headers();
    let headers = headers.into_iter().filter(|(k, v)| !shown.iter().any(|(a, b)| k.eq_ignore_ascii_case(a) && v == b)).collect();
    let mut settings = req.live.clone();
    for text in [&mut settings.subprotocols, &mut settings.sio_path, &mut settings.mqtt_will_topic, &mut settings.mqtt_will_message, &mut settings.mcp_env] {
        *text = vars.resolve_string(text);
    }
    for w in settings.sio_events.iter_mut().chain(&mut settings.mqtt_topics) {
        w.name = vars.resolve_string(&w.name);
    }
    for p in settings.protos.iter_mut().chain(&mut settings.proto_folders) {
        *p = vars.resolve_string(p);
    }
    let timeout_ms = req.settings.timeout_ms;
    Ok((vars, Socket { url, headers, settings, skip_verify: !req.settings.ssl_verify, timeout_ms }))
}

pub fn grpc_target(st: WorkbenchState, req: &RequestDraft) -> Result<GrpcTarget, String> {
    let (vars, s) = ready(st, req)?;
    Ok(GrpcTarget {
        endpoint: s.url,
        method: vars.resolve_string(&req.grpc_method),
        metadata: s.headers,
        skip_verify: s.skip_verify,
        timeout_ms: s.timeout_ms,
        protos: s.settings.protos,
        folders: s.settings.proto_folders,
    })
}

fn variables(vars: &VariableContext, text: &str) -> Result<Value, String> {
    let text = vars.resolve_string(text);
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&text).map_err(|e| format!("The variables are not valid JSON: {e}"))
}

fn target(st: WorkbenchState, req: &RequestDraft) -> Result<LiveTarget, String> {
    let (vars, socket) = ready(st, req)?;
    Ok(match req.protocol {
        RequestProtocol::WebSocket => LiveTarget::WebSocket(socket),
        RequestProtocol::SocketIo => LiveTarget::SocketIo(socket),
        RequestProtocol::GraphqlWs => {
            let text = if req.graphql_ws_query.is_empty() { &req.graphql_query } else { &req.graphql_ws_query };
            let query = vars.resolve_string(text);
            let known = crate::core::graphql_schema::operations(&query);
            let operation = known.iter().find(|o| o.1 == req.graphql_operation).map(|o| o.1.clone()).unwrap_or_default();
            LiveTarget::GraphQl { socket, query, variables: variables(&vars, &req.graphql_variables)?, operation }
        }
        RequestProtocol::Mqtt => {
            let auth = st.effective_draft_for_codegen(req).auth;
            let login = (auth.auth_type == AuthType::Basic).then(|| (vars.resolve_string(&auth.username), vars.resolve_string(&auth.password)));
            LiveTarget::Mqtt { socket, client_id: vars.resolve_string(&req.mqtt_client_id), login }
        }
        RequestProtocol::Mcp => {
            let http = req.live.mcp_transport == "http";
            let env = socket.settings.mcp_env.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
            LiveTarget::Mcp(McpLink {
                command: if http { String::new() } else { vars.resolve_string(&req.mcp_command) },
                args: split_mcp_args(&vars.resolve_string(&req.mcp_args)),
                env,
                url: if http { socket.url } else { String::new() },
                headers: socket.headers,
                skip_verify: socket.skip_verify,
            })
        }
        _ => return Err("This request does not keep a connection".into()),
    })
}

pub fn connect(st: WorkbenchState, req: &RequestDraft) {
    if req.protocol == RequestProtocol::Mcp && req.live.mcp_transport != "http" && req.mcp_command.trim().is_empty() {
        st.notify("Enter the command that starts the MCP server".to_string(), ToastLevel::Error);
        return;
    }
    match target(st, req) {
        Ok(t) => {
            st.log_network(format!("{} connecting to {}", req.protocol.as_str(), if req.url.is_empty() { &req.mcp_command } else { &req.url }));
            live::open(req.id, t);
        }
        Err(e) => st.notify(e, ToastLevel::Error),
    }
}

/// Bytes of a message written as Base64 or hex.
pub fn binary(format: &str, text: &str) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    let plain: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if format == "hex" {
        if plain.len() % 2 != 0 || !plain.is_ascii() {
            return Err("Hex needs two characters for each byte".into());
        }
        return (0..plain.len()).step_by(2).map(|i| u8::from_str_radix(&plain[i..i + 2], 16).map_err(|_| format!("“{}” is not hex", &plain[i..i + 2]))).collect();
    }
    base64::engine::general_purpose::STANDARD.decode(plain).map_err(|_| "The message is not valid Base64".into())
}

/// One Socket.IO argument: JSON when it reads as JSON, else text.
fn argument(text: &str) -> Value {
    serde_json::from_str(text.trim()).unwrap_or_else(|_| Value::String(text.to_string()))
}

/// The message of the editor, ready to go.
fn message(st: WorkbenchState, req: &RequestDraft) -> Result<LiveCmd, String> {
    let vars = st.effective_vars_for_request(req);
    let l = &req.live;
    let encoded = matches!(l.format.as_str(), "base64" | "hex");
    Ok(match req.protocol {
        RequestProtocol::WebSocket | RequestProtocol::Grpc => {
            let text = vars.resolve_string(if req.protocol == RequestProtocol::Grpc { &req.body } else { &req.ws_message });
            if encoded && req.protocol == RequestProtocol::WebSocket { LiveCmd::SendBinary(binary(&l.format, &text)?) } else { LiveCmd::Send(text) }
        }
        RequestProtocol::SocketIo => {
            let event = vars.resolve_string(&req.socketio_event).trim().to_string();
            if event.is_empty() {
                return Err("Enter the name of the event".into());
            }
            let mut args: Vec<Value> = Vec::new();
            for text in std::iter::once(&req.body).chain(&l.sio_args) {
                args.push(argument(&vars.resolve_string(text)));
            }
            if args.len() == 1 && req.body.trim().is_empty() {
                args.clear();
            }
            LiveCmd::Emit { event, args, ack: l.sio_ack }
        }
        RequestProtocol::Mqtt => {
            let topic = vars.resolve_string(&req.mqtt_topic).trim().to_string();
            if topic.is_empty() || topic.contains(['+', '#']) {
                return Err("Enter a topic without + or # to publish to".into());
            }
            let text = vars.resolve_string(&req.body);
            let payload = if encoded { binary(&l.format, &text)? } else { text.into_bytes() };
            LiveCmd::Publish { topic, payload, qos: l.mqtt_qos, retain: l.mqtt_retain }
        }
        RequestProtocol::Mcp => {
            let name = vars.resolve_string(&req.mcp_tool_name);
            if name.is_empty() {
                return Err("Choose what to call from the list".into());
            }
            let args = variables(&vars, &req.mcp_tool_args_json)?;
            let (method, params) = match l.mcp_part.as_str() {
                "resources" => {
                    // Fill the {places} of a template.
                    let uri = args.as_object().into_iter().flatten().fold(name, |u, (k, v)| u.replace(&format!("{{{k}}}"), v.as_str().unwrap_or(&v.to_string())));
                    ("resources/read", json!({ "uri": uri }))
                }
                "prompts" => ("prompts/get", json!({ "name": name, "arguments": args })),
                _ => ("tools/call", json!({ "name": name, "arguments": args })),
            };
            LiveCmd::Call { method: method.into(), params }
        }
        _ => return Err("Nothing to send".into()),
    })
}

pub fn send(st: WorkbenchState, req: &RequestDraft) {
    if let Err(e) = message(st, req).and_then(|m| live::send(req.id, m)) {
        st.notify(e, ToastLevel::Error);
    }
}

pub fn send_cmd(st: WorkbenchState, id: Uuid, cmd: LiveCmd) {
    if let Err(e) = live::send(id, cmd) {
        st.notify(e, ToastLevel::Error);
    }
}

/// ⌘↵: connects first, then sends.
pub fn main_action(st: WorkbenchState, req: &RequestDraft) {
    match live::state(req.id) {
        LiveState::Closed => connect(st, req),
        _ if req.protocol == RequestProtocol::GraphqlWs => live::close(req.id),
        _ => send(st, req),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_read() {
        assert_eq!(binary("hex", "01 ff").unwrap(), [1, 255]);
        assert_eq!(binary("base64", "AQI=\n").unwrap(), [1, 2]);
        assert!(binary("hex", "1").is_err() && binary("hex", "zz").is_err() && binary("base64", "?").is_err());
        assert_eq!(argument("{\"a\":1}"), json!({ "a": 1 }));
        assert_eq!(argument("hello"), json!("hello"));
    }
}
