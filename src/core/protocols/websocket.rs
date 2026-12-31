//! WebSocket client session (tokio-tungstenite).

use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use futures_util::{SinkExt, StreamExt};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, Message},
};

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum WsSessionEvent {
    Opened,
    Message(String),
    Outbound(String),
    Closed(String),
    Error(String),
}

pub struct WsSession {
    tx: mpsc::UnboundedSender<WsCmd>,
    events: Arc<Mutex<Vec<WsSessionEvent>>>,
    join: Option<JoinHandle<()>>,
}

enum WsCmd {
    Send(String),
    Close,
}

impl WsSession {
    pub fn events_snapshot(&self) -> Vec<WsSessionEvent> {
        self.events.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn send_text(&self, text: impl Into<String>) -> Result<(), String> {
        let msg = text.into();
        self.tx
            .send(WsCmd::Send(msg))
            .map_err(|e| format!("ws send: {e}"))
    }

    pub fn close(mut self) {
        let _ = self.tx.send(WsCmd::Close);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Connect in a background thread with its own Tokio runtime.
#[allow(dead_code)]
pub fn ws_connect_session(url: &str) -> Result<WsSession, String> {
    ws_connect_session_with_headers(url, &[])
}

/// Connect in a background thread with custom handshake headers.
pub fn ws_connect_session_with_headers(
    url: &str,
    headers: &[(String, String)],
) -> Result<WsSession, String> {
    let url = url.to_string();
    let headers_bg = headers.to_vec();
    let events = Arc::new(Mutex::new(Vec::<WsSessionEvent>::new()));
    let events_bg = Arc::clone(&events);
    let (tx, mut rx) = mpsc::unbounded_channel::<WsCmd>();

    let join = thread::Builder::new()
        .name("np-ws".into())
        .spawn(move || {
            let rt = match Runtime::new() {
                Ok(r) => r,
                Err(e) => {
                    push(&events_bg, WsSessionEvent::Error(format!("runtime: {e}")));
                    return;
                }
            };
            rt.block_on(async move {
                let connect_res = if headers_bg.is_empty() {
                    connect_async(&url).await
                } else {
                    match url.clone().into_client_request() {
                        Ok(mut req) => {
                            for (k, v) in &headers_bg {
                                let v_trimmed = v.trim();
                                if v_trimmed.is_empty()
                                    || v_trimmed.eq_ignore_ascii_case("<calculated at runtime>")
                                {
                                    continue;
                                }
                                if let (Ok(hk), Ok(hv)) = (
                                    tokio_tungstenite::tungstenite::http::header::HeaderName::from_bytes(k.as_bytes()),
                                    tokio_tungstenite::tungstenite::http::header::HeaderValue::from_str(v_trimmed),
                                ) {
                                    req.headers_mut().insert(hk, hv);
                                }
                            }
                            connect_async(req).await
                        }
                        Err(e) => {
                            push(&events_bg, WsSessionEvent::Error(format!("request build: {e}")));
                            return;
                        }
                    }
                };

                let (ws, _) = match connect_res {
                    Ok(p) => p,
                    Err(e) => {
                        push(&events_bg, WsSessionEvent::Error(format!("connect: {e}")));
                        return;
                    }
                };
                push(&events_bg, WsSessionEvent::Opened);
                let (mut write, mut read) = ws.split();

                loop {
                    tokio::select! {
                        cmd = rx.recv() => {
                            match cmd {
                                Some(WsCmd::Send(t)) => {
                                    push(&events_bg, WsSessionEvent::Outbound(t.clone()));
                                    if let Err(e) = write.send(Message::Text(t.into())).await {
                                        push(&events_bg, WsSessionEvent::Error(format!("send: {e}")));
                                        break;
                                    }
                                }
                                Some(WsCmd::Close) | None => {
                                    let _ = write.close().await;
                                    push(&events_bg, WsSessionEvent::Closed("local close".into()));
                                    break;
                                }
                            }
                        }
                        msg = read.next() => {
                            match msg {
                                Some(Ok(Message::Text(t))) => {
                                    push(&events_bg, WsSessionEvent::Message(t.to_string()));
                                }
                                Some(Ok(Message::Binary(b))) => {
                                    let label = format!("[binary {} bytes]", b.len());
                                    push(&events_bg, WsSessionEvent::Message(label.clone()));
                                }
                                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                                Some(Ok(Message::Close(c))) => {
                                    let msg = format!("{c:?}");
                                    push(&events_bg, WsSessionEvent::Closed(msg.clone()));
                                    break;
                                }
                                Some(Err(e)) => {
                                    let msg = format!("read: {e}");
                                    push(&events_bg, WsSessionEvent::Error(msg.clone()));
                                    break;
                                }
                                None => {
                                    push(&events_bg, WsSessionEvent::Closed("eof".into()));
                                    break;
                                }
                            }
                        }
                    }
                }
            });
        })
        .map_err(|e| format!("spawn: {e}"))?;

    Ok(WsSession {
        tx,
        events,
        join: Some(join),
    })
}

fn push(events: &Mutex<Vec<WsSessionEvent>>, ev: WsSessionEvent) {
    if let Ok(mut g) = events.lock() {
        g.push(ev);
        if g.len() > 500 {
            let drain = g.len() - 500;
            g.drain(0..drain);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_url_reports_error() {
        // Use an invalid scheme/domain so connection fails fast and deterministically across all OSes
        let sess = ws_connect_session("ws://invalid.domain.test:1/nope");
        assert!(sess.is_ok());
        let sess = sess.unwrap();
        let mut got_error = false;
        for _ in 0..60 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let ev = sess.events_snapshot();
            if ev.iter().any(|e| matches!(e, WsSessionEvent::Error(_))) {
                got_error = true;
                break;
            }
        }
        let ev = sess.events_snapshot();
        assert!(got_error, "{ev:?}");
        sess.close();
    }
}
