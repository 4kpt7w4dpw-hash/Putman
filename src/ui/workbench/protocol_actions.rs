use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use dioxus::prelude::*;

use crate::runtime::connection_auth;
use crate::core::{
    build_url_with_params, sse_stream_with_progress, substitute_path_params, BodyMode, HttpMethod,
    KeyValue, ResponseView, SseStreamProgress, TimingBreakdown,
};
use crate::ui::workbench::state::WorkbenchState;

enum SseWorkerMsg {
    Progress(SseStreamProgress),
    Done(Result<crate::core::SseStreamResult, String>),
}

#[allow(clippy::too_many_arguments)]
fn build_sse_meta_line(
    state: &str,
    status: u16,
    status_text: &str,
    connect_ms: Option<u128>,
    elapsed_ms: u128,
    ttfb_ms: Option<u128>,
    count: usize,
    warning: Option<&str>,
    method: &str,
    url: &str,
) -> String {
    let v = serde_json::json!({
        "state": state,
        "status": status,
        "status_text": status_text,
        "connect_ms": connect_ms,
        "elapsed_ms": elapsed_ms,
        "ttfb_ms": ttfb_ms,
        "count": count,
        "warning": warning,
        "method": method,
        "url": url,
    });
    format!("SSE_META:{v}")
}

fn parse_sse_action_params(action: &str) -> Option<(usize, u64)> {
    if action == "sse_listen" {
        return Some((40, 20_000));
    }
    let rest = action.strip_prefix("sse_listen:")?;
    let mut parts = rest.split(':');
    let max_events = parts
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(40)
        .clamp(1, 500);
    let timeout_ms = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(20_000)
        .clamp(1_000, 300_000);
    Some((max_events, timeout_ms))
}

pub fn run_protocol_action(mut st: WorkbenchState, action: String) {
    let req = (st.draft)();
    let req_id = req.id;
    if action == "sse_stop"
        || (parse_sse_action_params(&action).is_some() && st.is_request_sending(req_id))
    {
        if st.cancel_request_send(req_id) {
            st.log_network("🌊 [SSE] Disconnected by user");
            st.status_msg.set("SSE stream disconnected".into());
            let mut log = st.get_request_protocol_log(req_id);
            if let Some(first) = log.first_mut() {
                if let Some(raw) = first.strip_prefix("SSE_META:") {
                    if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(raw) {
                        v["state"] = serde_json::json!("stopped");
                        v["warning"] = serde_json::json!("Disconnected by user");
                        *first = format!("SSE_META:{v}");
                    }
                }
            }
            st.set_request_protocol_log(req_id, log);
        }
        return;
    }

    if let Some((max_events, timeout_ms)) = parse_sse_action_params(&action) {
        let cancel_flag = st.start_request_send(req_id);
        let cancel_worker = cancel_flag.clone();
        let cancel_ui = cancel_flag;

        let vars = st.effective_vars_for_request(&req);
        let effective_req = st.effective_draft_for_codegen(&req);
        let resolved_url = vars.resolve_string(&effective_req.url);
        let resolved_path_params: Vec<KeyValue> = effective_req
            .path_params
            .iter()
            .map(|p| KeyValue {
                key: vars.resolve_string(&p.key),
                value: vars.resolve_string(&p.value),
                enabled: p.enabled,
                ..Default::default()
            })
            .collect();
        let resolved_params: Vec<KeyValue> = effective_req
            .params
            .iter()
            .map(|p| KeyValue {
                key: vars.resolve_string(&p.key),
                value: vars.resolve_string(&p.value),
                enabled: p.enabled,
                ..Default::default()
            })
            .collect();
        let resolved_url = substitute_path_params(&resolved_url, &resolved_path_params);
        let url = build_url_with_params(&resolved_url, &resolved_params);
        let method_str = effective_req.method.as_str().to_string();
        let body_opt = if effective_req.method != HttpMethod::Get
            && effective_req.method != HttpMethod::Head
            && matches!(effective_req.body_mode, BodyMode::Raw | BodyMode::None)
        {
            let resolved_body = vars.resolve_string(&effective_req.body);
            if resolved_body.trim().is_empty() {
                None
            } else {
                Some(resolved_body)
            }
        } else {
            None
        };
        st.log_network(format!(
            "🌊 [SSE] Connecting ({method_str}) to {url} (max {max_events} events, {}s timeout)",
            timeout_ms / 1_000
        ));
        let (url, headers) = match connection_auth(&effective_req, &vars, &url) {
            Ok(ready) => ready,
            Err(e) => {
                st.log_error(format!("🌊 [SSE] {e}"));
                st.set_request_protocol_log(req_id, vec![e]);
                return;
            }
        };

        st.set_request_protocol_log(
            req_id,
            vec![build_sse_meta_line(
                "connecting",
                0,
                "Connecting…",
                None,
                0,
                None,
                0,
                None,
                &method_str,
                &url,
            )],
        );
        st.status_msg.set(format!("SSE connecting to {url}…"));

        let url_bg = url.clone();
        let method_bg = method_str.clone();
        let body_bg = body_opt.clone();
        let headers_bg = headers.clone();
        let (tx, rx) = mpsc::channel::<SseWorkerMsg>();
        if let Err(e) = std::thread::Builder::new()
            .name("putman-sse".into())
            .spawn(move || {
                let res = sse_stream_with_progress(
                    &method_bg,
                    &url_bg,
                    &headers_bg,
                    body_bg.as_deref(),
                    max_events,
                    timeout_ms,
                    Some(cancel_worker),
                    |prog| {
                        let _ = tx.send(SseWorkerMsg::Progress(prog));
                    },
                );
                let _ = tx.send(SseWorkerMsg::Done(res));
            })
        {
            st.finish_request_send(req_id, &cancel_ui);
            st.log_error(format!("🌊 [SSE] Spawn failed: {e}"));
            st.set_request_protocol_log(
                req_id,
                vec![format!("SSE_ERR:{}", serde_json::json!({ "error": format!("spawn: {e}") }))],
            );
            return;
        }

        spawn(async move {
            let mut cur_status = 0u16;
            let mut cur_status_text = String::new();
            let mut cur_connect_ms: Option<u128> = None;
            let mut cur_ttfb_ms: Option<u128> = None;
            let mut cur_elapsed_ms: u128 = 0;
            let mut live_event_lines: Vec<String> = Vec::new();
            let started_at = std::time::Instant::now();

            loop {
                let mut changed_live = false;
                let mut done_res: Option<Result<crate::core::SseStreamResult, String>> = None;
                let mut channel_closed = false;

                loop {
                    match rx.try_recv() {
                        Ok(SseWorkerMsg::Progress(SseStreamProgress::Connected {
                            status,
                            status_text,
                            connect_ms,
                            ..
                        })) => {
                            cur_status = status;
                            cur_status_text = status_text.clone();
                            cur_connect_ms = Some(connect_ms);
                            cur_elapsed_ms = connect_ms;
                            changed_live = true;
                            st.log_network(format!(
                                "🌊 [SSE] Connected ({method_str}) {url} -> HTTP {status} {status_text} ({connect_ms} ms)"
                            ));
                            st.status_msg.set(format!(
                                "SSE connected: HTTP {status} {status_text} ({connect_ms} ms)"
                            ));
                        }
                        Ok(SseWorkerMsg::Progress(SseStreamProgress::Event(ev))) => {
                            if cur_ttfb_ms.is_none() {
                                cur_ttfb_ms = Some(ev.elapsed_ms);
                            }
                            cur_elapsed_ms = ev.elapsed_ms;
                            let ev_json = serde_json::json!({
                                "index": ev.index,
                                "event": ev.event,
                                "id": ev.id,
                                "elapsed_ms": ev.elapsed_ms,
                                "data": ev.data,
                            });
                            live_event_lines.push(format!("SSE_EVENT:{ev_json}"));
                            if live_event_lines.len() > 1000 {
                                let drain = live_event_lines.len() - 1000;
                                live_event_lines.drain(0..drain);
                            }
                            changed_live = true;
                        }
                        Ok(SseWorkerMsg::Done(res)) => {
                            done_res = Some(res);
                            break;
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            channel_closed = true;
                            break;
                        }
                    }
                }

                if changed_live && done_res.is_none() {
                    let state = if live_event_lines.is_empty() {
                        "connected"
                    } else {
                        "streaming"
                    };
                    let mut log = Vec::with_capacity(live_event_lines.len() + 1);
                    log.push(build_sse_meta_line(
                        state,
                        cur_status,
                        &cur_status_text,
                        cur_connect_ms,
                        cur_elapsed_ms,
                        cur_ttfb_ms,
                        live_event_lines.len(),
                        None,
                        &method_str,
                        &url,
                    ));
                    log.extend(live_event_lines.iter().cloned());
                    st.set_request_protocol_log(req_id, log);
                }

                if let Some(res) = done_res {
                    match res {
                        Ok(stream_res) => {
                            st.log_network(format!(
                                "🌊 [SSE] {} {} -> HTTP {} ({} events in {} ms)",
                                method_str,
                                url,
                                stream_res.status,
                                stream_res.events.len(),
                                stream_res.elapsed_ms
                            ));
                            if let Some(ref w) = stream_res.warning {
                                st.log_warn(format!("🌊 [SSE] {w}"));
                            }
                            if st.app_settings.peek().ui.console_log_error_payloads {
                                let mut sent =
                                    format!("─── SSE Connection Sent ───\n{method_str} {url}");
                                if !headers.is_empty() {
                                    sent.push_str("\nHeaders:");
                                    for (k, v) in &headers {
                                        sent.push_str(&format!("\n  {k}: {v}"));
                                    }
                                }
                                if let Some(ref b) = body_opt {
                                    sent.push_str(&format!("\nBody:\n{b}"));
                                }
                                st.log_network(sent);
                            }
                            let final_state = if cancel_ui.load(Ordering::SeqCst) {
                                "stopped"
                            } else {
                                "completed"
                            };
                            let mut structured_log =
                                Vec::with_capacity(stream_res.events.len() + 1);
                            structured_log.push(build_sse_meta_line(
                                final_state,
                                stream_res.status,
                                &stream_res.status_text,
                                Some(stream_res.connect_ms),
                                stream_res.elapsed_ms,
                                stream_res.ttfb_ms,
                                stream_res.events.len(),
                                stream_res.warning.as_deref(),
                                &method_str,
                                &url,
                            ));
                            let mut reconstructed = String::new();
                            for ev in &stream_res.events {
                                let ev_json = serde_json::json!({
                                    "index": ev.index,
                                    "event": ev.event,
                                    "id": ev.id,
                                    "elapsed_ms": ev.elapsed_ms,
                                    "data": ev.data,
                                });
                                structured_log.push(format!("SSE_EVENT:{ev_json}"));
                                if !reconstructed.is_empty() {
                                    reconstructed.push('\n');
                                }
                                if !ev.id.is_empty() {
                                    reconstructed.push_str(&format!("id: {}\n", ev.id));
                                }
                                reconstructed.push_str(&format!("event: {}\n", ev.event));
                                for line in ev.data.lines() {
                                    reconstructed.push_str(&format!("data: {line}\n"));
                                }
                            }
                            let resp_view = Arc::new(ResponseView {
                                status: stream_res.status,
                                status_text: stream_res.status_text,
                                headers: stream_res.response_headers,
                                body: reconstructed,
                                elapsed_ms: stream_res.elapsed_ms,
                                error: None,
                                pipeline_log: stream_res.log,
                                console_messages: Vec::new(),
                                test_results: Vec::new(),
                                resolved_url: url.clone(),
                                timing: TimingBreakdown {
                                    ttfb_ms: stream_res.ttfb_ms.unwrap_or(stream_res.connect_ms),
                                    download_ms: stream_res
                                        .elapsed_ms
                                        .saturating_sub(stream_res.ttfb_ms.unwrap_or(stream_res.connect_ms)),
                                    ..Default::default()
                                },
                                visualizer_html: String::new(),
                                sent_headers: headers,
                                sent_body: body_opt,
                                script_error: None,
                            });
                            let mut map = st.responses.peek().clone();
                            map.insert(req_id, resp_view.clone());
                            st.responses.set(map);
                            if st.draft.peek().id == req_id {
                                st.response.set(Some(resp_view));
                            }
                            st.set_request_protocol_log(req_id, structured_log);
                            st.status_msg.set(format!(
                                "SSE HTTP {} ({} events in {} ms)",
                                stream_res.status,
                                stream_res.events.len(),
                                stream_res.elapsed_ms
                            ));
                        }
                        Err(e) => {
                            st.log_error(format!("🌊 [SSE] Error: {e}"));
                            if st.app_settings.peek().ui.console_log_error_payloads {
                                let mut sent =
                                    format!("─── SSE Connection Sent ───\n{method_str} {url}");
                                if !headers.is_empty() {
                                    sent.push_str("\nHeaders:");
                                    for (k, v) in &headers {
                                        sent.push_str(&format!("\n  {k}: {v}"));
                                    }
                                }
                                if let Some(ref b) = body_opt {
                                    sent.push_str(&format!("\nBody:\n{b}"));
                                }
                                st.log_network(sent);
                                st.log_error(format!("─── Received on Error ───\nError: {e}"));
                            }
                            let err_json = serde_json::json!({
                                "error": e,
                                "method": method_str,
                                "url": url
                            });
                            st.set_request_protocol_log(req_id, vec![format!("SSE_ERR:{err_json}")]);
                            st.status_msg.set(format!("SSE error: {e}"));
                        }
                    }
                    st.finish_request_send(req_id, &cancel_ui);
                    break;
                }

                if cancel_ui.load(Ordering::SeqCst) || channel_closed {
                    let elapsed_now = started_at.elapsed().as_millis();
                    let warn_text = if cur_status > 0 {
                        "Disconnected by user"
                    } else {
                        "Connection cancelled before handshake completed"
                    };
                    let mut log = Vec::with_capacity(live_event_lines.len() + 1);
                    log.push(build_sse_meta_line(
                        "stopped",
                        cur_status,
                        &cur_status_text,
                        cur_connect_ms,
                        elapsed_now,
                        cur_ttfb_ms,
                        live_event_lines.len(),
                        Some(warn_text),
                        &method_str,
                        &url,
                    ));
                    log.extend(live_event_lines.iter().cloned());
                    st.set_request_protocol_log(req_id, log);
                    st.finish_request_send(req_id, &cancel_ui);
                    break;
                }

                tokio::time::sleep(Duration::from_millis(90)).await;
            }
        });
        return;
    }
}
