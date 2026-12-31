//! Capture page: a browser inside the app, the capture proxy, the Interceptor, and what they recorded.

use std::cell::RefCell;
use std::time::Duration;

use dioxus::prelude::*;
use uuid::Uuid;

use super::item_pages::when;
use super::items::{Field, PageSwitch, Tool, ToolPage};
use super::state::{WorkbenchState, PROXY_HANDLE};
use crate::core::capture_proxy::{self as capture, CapturedRequest};
use crate::core::cloud_sync::open_in_file_manager;
use crate::core::interceptor::{self, InterceptorSettings};
use crate::core::CollectionItem;
use crate::ui::icons::ActionIcon;
use crate::ui::{copy_to_clipboard, SelectMenu, SelectOption, ToastLevel};

#[component]
pub fn BrowsePage() -> Element {
    let st = use_context::<WorkbenchState>();
    let mut part = st.capture_part;
    let mut traffic = use_signal(capture::captured);
    use_future(move || async move {
        let mut seen = capture::capture_version();
        loop {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let now = capture::capture_version();
            if now != seen {
                seen = now;
                traffic.set(capture::captured());
            }
        }
    });
    rsx! {
        ToolPage { tool: Tool::Browser, fill: true,
            actions: rsx! {
                PageSwitch {
                    value: part(),
                    options: [("browser", "Browser"), ("proxy", "Proxy"), ("interceptor", "Interceptor")].map(|(a, b)| (a.to_string(), b.to_string())).to_vec(),
                    on_change: move |v| part.set(v),
                }
            },
            div { class: "ws-split capture-split",
                div { class: "ws-pane capture-main",
                    match part().as_str() {
                        "proxy" => rsx! { ProxyPart {} },
                        "interceptor" => rsx! { InterceptorPart {} },
                        _ => rsx! { BrowserPart {} },
                    }
                }
                div { class: "ws-pane capture-traffic", Traffic { all: traffic } }
            }
        }
    }
}

// ------------------------------------------------------------------ Recorded requests

#[component]
fn Traffic(all: Signal<Vec<CapturedRequest>>) -> Element {
    let mut st = use_context::<WorkbenchState>();
    let mut find = use_signal(String::new);
    let mut method = use_signal(String::new);
    let mut assets = use_signal(|| false);
    let mut paused = use_signal(|| false);
    let mut picked = use_signal(Vec::<Uuid>::new);
    let mut open = use_signal(|| None::<Uuid>);
    let mut target = use_signal(String::new);
    let needle = find().trim().to_lowercase();
    let list = all.read();
    let shown: Vec<&CapturedRequest> = list
        .iter()
        .rev()
        .filter(|c| assets() || !c.is_asset())
        .filter(|c| method().is_empty() || c.method == method())
        .filter(|c| needle.is_empty() || c.url.to_lowercase().contains(&needle) || c.status.is_some_and(|s| s.to_string() == needle))
        .take(400)
        .collect();
    let ids: Vec<Uuid> = shown.iter().map(|c| c.id).collect();
    let every = !ids.is_empty() && ids.iter().all(|i| picked.read().contains(i));
    let detail = open().and_then(|id| list.iter().find(|c| c.id == id)).cloned();
    let count = picked.read().len();
    let save = move |_| {
        let chosen: Vec<CollectionItem> =
            all.peek().iter().filter(|c| picked.peek().contains(&c.id)).map(|c| CollectionItem::Request(c.to_draft())).collect();
        let n = chosen.len();
        let into = Uuid::parse_str(&target.peek()).ok();
        let name = st.collections.with_mut(|cols| match cols.iter_mut().find(|c| Some(c.id) == into) {
            Some(c) => {
                c.items.extend(chosen);
                c.name.clone()
            }
            None => {
                let mut c = crate::core::Collection::new("Captured requests");
                c.items = chosen;
                let name = c.name.clone();
                cols.push(c);
                name
            }
        });
        picked.set(Vec::new());
        st.after_tree_change();
        st.persist();
        st.notify(format!("Saved {n} request(s) to {name}"), ToastLevel::Success);
    };
    rsx! {
        div { class: "ws-row wrap",
            input { class: "ws-grow", r#type: "text", placeholder: "Filter by address or status", aria_label: "Filter requests", value: "{find}", oninput: move |e| find.set(e.value()) }
            SelectMenu {
                aria_label: "Method".to_string(),
                value: method(),
                on_change: move |v: String| method.set(v),
                options: std::iter::once(SelectOption::new("", "All methods")).chain(["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "CONNECT"].map(|m| SelectOption::new(m, m))).collect::<Vec<_>>(),
            }
            label { class: "ws-check", input { r#type: "checkbox", checked: assets(), onchange: move |e| assets.set(e.checked()) } "Images, styles and scripts" }
            button {
                class: "btn btn-ghost",
                aria_pressed: if paused() { "true" } else { "false" },
                onclick: move |_| { paused.toggle(); capture::set_capture_paused(paused()); },
                if paused() { "Resume" } else { "Pause" }
            }
            button { class: "btn btn-ghost", disabled: list.is_empty(), onclick: move |_| { capture::capture_clear(); picked.set(Vec::new()); open.set(None) }, "Clear" }
        }
        if count > 0 {
            div { class: "ws-row capture-save",
                span { "{count} selected" }
                SelectMenu {
                    aria_label: "Save to".to_string(),
                    value: target(),
                    on_change: move |v: String| target.set(v),
                    options: std::iter::once(SelectOption::new("", "New collection")).chain(st.collections.read().iter().map(|c| SelectOption::new(c.id.to_string(), c.name.clone()))).collect::<Vec<_>>(),
                }
                button { class: "btn btn-primary", onclick: save, "Save to collection" }
            }
        }
        if shown.is_empty() {
            div { class: "side-empty", p { if list.is_empty() { "Requests show up here as soon as they are captured." } else { "No request matches the filter." } } }
        } else {
            label { class: "ws-check", input { r#type: "checkbox", checked: every, onchange: move |e| picked.set(if e.checked() { ids.clone() } else { Vec::new() }) } "Select all" }
        }
        div { class: "ws-list",
            for c in shown {
                {
                    let id = c.id;
                    let failed = c.status.is_none_or(|s| s >= 400);
                    rsx! {
                        div { key: "{id}", class: if open() == Some(id) { "ws-list-row selected" } else { "ws-list-row" },
                            input {
                                r#type: "checkbox",
                                aria_label: "Select {c.url}",
                                checked: picked.read().contains(&id),
                                onchange: move |e| picked.with_mut(|p| { p.retain(|x| *x != id); if e.checked() { p.push(id) } }),
                            }
                            button { class: "capture-open", title: "{c.url}", onclick: move |_| open.set(if open() == Some(id) { None } else { Some(id) }),
                                span { class: "ws-mono", "{c.method}" }
                                span { class: "ws-clip", "{c.url}" }
                                span { class: if failed { "ws-tag err" } else { "ws-tag ok" }, {c.status.map_or("—".to_string(), |s| s.to_string())} }
                                span { class: "hint", {c.elapsed_ms.map(|m| format!("{m} ms")).unwrap_or_default()} }
                            }
                        }
                    }
                }
            }
        }
        if let Some(c) = detail {
            div { class: "ws-card capture-detail",
                div { class: "ws-row",
                    strong { class: "ws-clip", "{c.method} {c.url}" }
                    button {
                        class: "btn btn-secondary ws-push",
                        onclick: {
                            let draft = c.to_draft();
                            move |_| st.open_draft(draft.clone())
                        },
                        "Open as request"
                    }
                }
                p { class: "hint", "{c.source.label()} · {when(c.at)}" }
                if let Some(e) = &c.error { p { class: "hint", "{e}" } }
                for (title, headers, body) in [("Request", &c.request_headers, &c.request_body), ("Response", &c.response_headers, &c.response_body)] {
                    h3 { key: "{title}", "{title}" }
                    if headers.is_empty() && body.is_empty() { p { class: "hint", "Nothing recorded." } }
                    if !headers.is_empty() { pre { class: "ws-output", {headers.iter().map(|(k, v)| format!("{k}: {v}\n")).collect::<String>()} } }
                    if !body.is_empty() { pre { class: "ws-output", "{body}" } }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ Proxy

#[component]
fn ProxyPart() -> Element {
    let mut st = use_context::<WorkbenchState>();
    let mut port = use_signal(|| st.proxy_port.peek().map_or("8899".to_string(), |p| p.to_string()));
    let running = (st.proxy_port)();
    let address = running.map(|p| format!("http://127.0.0.1:{p}"));
    let toggle = move |_| {
        let mut handle = PROXY_HANDLE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = handle.take() {
            old.stop();
            st.proxy_port.set(None);
            return;
        }
        let wanted = port.peek().trim().parse().unwrap_or(0);
        match capture::start_capture_proxy(wanted) {
            Ok(h) => {
                st.proxy_port.set(Some(h.port));
                port.set(h.port.to_string());
                *handle = Some(h);
            }
            Err(e) => st.notify(format!("The proxy could not start: {e}"), ToastLevel::Error),
        }
    };
    rsx! {
        h3 { "Capture proxy" }
        p { class: "hint", {capture::interceptor_limits_blurb()} }
        Field { label: "Port", input { r#type: "number", min: "0", max: "65535", disabled: running.is_some(), value: "{port}", oninput: move |e| port.set(e.value()) } }
        div { class: "ws-row",
            button { class: if running.is_some() { "btn btn-secondary" } else { "btn btn-primary" }, onclick: toggle, if running.is_some() { "Stop proxy" } else { "Start proxy" } }
            if let Some(a) = address {
                span { class: "ws-dot ok" }
                code { "{a}" }
                button { class: "btn-icon", title: "Copy address", aria_label: "Copy address", onclick: move |_| copy_to_clipboard(&a), ActionIcon { name: "copy", size: 13 } }
            }
        }
    }
}

// ------------------------------------------------------------------ Interceptor

/// Starts the bridge if it was on, and moves cookies from the browser into the cookie jar.
pub fn use_interceptor(mut st: WorkbenchState) {
    use_future(move || async move {
        // The data folder is known once the workspace has loaded.
        while st.data_root.peek().is_empty() {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        let root = super::items::root_of(st);
        let settings = interceptor::load_settings(&root);
        if settings.enabled {
            if let Err(e) = interceptor::apply(&root, &settings) {
                st.notify(format!("Interceptor: {e}"), ToastLevel::Error);
            }
        }
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let new = interceptor::take_cookies();
            if new.is_empty() {
                continue;
            }
            st.cookies.with_mut(|jar| {
                for c in new {
                    let mut cookie = c.cookie;
                    cookie.domain = cookie.domain.trim_start_matches('.').to_lowercase();
                    if c.gone {
                        jar.delete_cookie(&cookie.domain, &cookie.name, &cookie.path);
                    } else {
                        jar.upsert(cookie);
                    }
                }
            });
            st.persist();
        }
    });
}

#[component]
pub fn InterceptorPart() -> Element {
    let st = use_context::<WorkbenchState>();
    let mut settings = use_signal(|| interceptor::load_settings(&super::items::root_of(st)));
    let mut alive = use_signal(interceptor::connected);
    let mut domain = use_signal(String::new);
    use_future(move || async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let now = interceptor::connected();
            if now != *alive.peek() {
                alive.set(now);
            }
        }
    });
    let mut change = move |f: &dyn Fn(&mut InterceptorSettings)| {
        let mut new = settings.peek().clone();
        f(&mut new);
        if let Err(e) = interceptor::apply(&super::items::root_of(st), &new) {
            st.notify(format!("Interceptor: {e}"), ToastLevel::Error);
            new.enabled = false;
        }
        settings.set(new);
    };
    let mut add = move || {
        let text = domain.peek().trim().to_lowercase();
        let host = text.split_once("://").map_or(text.as_str(), |(_, r)| r);
        let host = host.split(['/', ':']).next().unwrap_or_default().trim_start_matches('.').to_string();
        if host.contains('.') || host == "localhost" {
            change(&|s| if !s.domains.contains(&host) { s.domains.push(host.clone()) });
            domain.set(String::new());
        }
    };
    let s = settings();
    let folder = interceptor::extension_dir(&super::items::root_of(st));
    let shown = folder.display().to_string();
    rsx! {
        div { class: "ws-row",
            h3 { "Interceptor" }
            if !s.enabled { span { class: "ws-tag", "Off" } }
            else if alive() { span { class: "ws-tag ok", "Connected" } }
            else { span { class: "ws-tag warn", "Waiting for the browser" } }
        }
        p { class: "hint", "A small extension for Chrome, Edge and Brave sends cookies and requests of the domains below to PutMan. It talks to this computer only." }
        label { class: "ws-check", input { r#type: "checkbox", checked: s.enabled, onchange: move |e| change(&|s| s.enabled = e.checked()) } "Accept data from the extension" }
        if s.enabled && !alive() {
            ol { class: "capture-steps",
                li { "Open chrome://extensions and switch on Developer mode." }
                li { "Choose “Load unpacked” and pick this folder:"
                    div { class: "ws-row",
                        code { class: "ws-clip", title: "{shown}", "{shown}" }
                        button { class: "btn btn-ghost", onclick: move |_| { let _ = open_in_file_manager(&folder); }, "Show folder" }
                    }
                }
                li { "The state above changes to Connected within 30 seconds." }
            }
        }
        h3 { "Domains" }
        div { class: "ws-row",
            input { class: "ws-grow", r#type: "text", placeholder: "example.com", aria_label: "Domain", value: "{domain}", oninput: move |e| domain.set(e.value()), onkeydown: move |e| if e.key() == Key::Enter { add() } }
            button { class: "btn btn-secondary", onclick: move |_| add(), "Add domain" }
        }
        if s.domains.is_empty() { p { class: "hint", "Nothing is shared until you add a domain. Its subdomains are included." } }
        div { class: "ws-row wrap",
            for d in s.domains.clone() {
                span { key: "{d}", class: "ws-tag", "{d}"
                    button { class: "btn-icon", title: "Remove {d}", aria_label: "Remove {d}", onclick: move |_| change(&|s| s.domains.retain(|x| *x != d)), ActionIcon { name: "close", size: 11 } }
                }
            }
        }
        h3 { "Share" }
        label { class: "ws-check", input { r#type: "checkbox", checked: s.cookies, onchange: move |e| change(&|s| s.cookies = e.checked()) } "Sync cookies into the PutMan cookie jar" }
        label { class: "ws-check", input { r#type: "checkbox", checked: s.requests, onchange: move |e| change(&|s| s.requests = e.checked()) } "Capture requests (without response bodies)" }
        Field { label: "Port", hint: "Reload the extension after a change.",
            input { r#type: "number", min: "1024", max: "65535", value: "{s.port}", onchange: move |e| if let Ok(p) = e.value().parse::<u16>() { change(&|s| s.port = p) } }
        }
    }
}

// ------------------------------------------------------------------ Browser

/// Reports page loads, fetch and XMLHttpRequest calls of the website.
const WATCH_JS: &str = r#"(() => {
  if (window.__putmanWatch) return;
  window.__putmanWatch = true;
  const send = r => { try { window.ipc.postMessage(JSON.stringify(r)); } catch {} };
  const cut = t => (typeof t === 'string' ? t.slice(0, 200000) : '');
  const full = u => { try { return new URL(u, location.href).href; } catch { return String(u); } };
  const pairs = h => { try { return [...new Headers(h || {})]; } catch { return []; } };
  const body = b => typeof b === 'string' ? cut(b) : b instanceof URLSearchParams ? cut(b.toString()) : b ? '(binary or form data)' : '';
  const isText = t => !t || /json|text|xml|javascript|urlencoded/.test(t);
  const nativeFetch = window.fetch;
  window.fetch = async function (input, init) {
    const started = performance.now();
    const asked = input instanceof Request ? input : null;
    const r = {
      method: (init?.method || asked?.method || 'GET').toUpperCase(),
      url: full(asked ? asked.url : input),
      request_headers: [...pairs(asked?.headers), ...pairs(init?.headers)],
      request_body: body(init?.body),
    };
    const ms = () => Math.round(performance.now() - started);
    try {
      const answer = await nativeFetch.apply(this, arguments);
      const text = isText(answer.headers.get('content-type')) ? answer.clone().text().catch(() => '') : Promise.resolve('(binary data)');
      text.then(t => send({ ...r, status: answer.status, elapsed_ms: ms(), response_headers: [...answer.headers], response_body: cut(t) }));
      return answer;
    } catch (e) {
      send({ ...r, elapsed_ms: ms(), error: String(e) });
      throw e;
    }
  };
  const X = XMLHttpRequest.prototype;
  const { open, send: xsend, setRequestHeader } = X;
  X.open = function (method, url) {
    this.__putman = { method: String(method).toUpperCase(), url: full(url), request_headers: [] };
    return open.apply(this, arguments);
  };
  X.setRequestHeader = function (k, v) {
    this.__putman?.request_headers.push([String(k), String(v)]);
    return setRequestHeader.apply(this, arguments);
  };
  X.send = function (data) {
    const r = this.__putman, started = performance.now();
    if (r) this.addEventListener('loadend', () => {
      const lines = (this.getAllResponseHeaders() || '').trim().split(/\r?\n/).filter(Boolean);
      send({
        ...r, request_body: body(data), status: this.status || null, elapsed_ms: Math.round(performance.now() - started),
        response_headers: lines.map(l => { const i = l.indexOf(':'); return [l.slice(0, i), l.slice(i + 1).trim()]; }),
        response_body: ['', 'text'].includes(this.responseType) ? cut(this.responseText) : this.responseType === 'json' ? cut(JSON.stringify(this.response)) : '(binary data)',
        error: this.status ? null : 'The request failed',
      });
    });
    return xsend.apply(this, arguments);
  };
  addEventListener('load', () => setTimeout(() => {
    const nav = performance.getEntriesByType('navigation')[0];
    send({ method: 'GET', url: location.href, status: nav?.responseStatus || 200, elapsed_ms: Math.round(nav?.responseEnd || 0), response_headers: [], response_body: cut(document.documentElement.outerHTML) });
  }));
})();"#;

/// Follows the empty box the website is drawn over. Reports its place, or null while a menu or dialog is open.
const FOLLOW_JS: &str = r#"
let last = '';
while (true) {
  const box = document.getElementById('browser-view');
  if (!box) break;
  const r = box.getBoundingClientRect();
  const covered = document.querySelector('.modal-backdrop, .dismiss-backdrop, .menu-dropdown');
  const now = JSON.stringify(covered || r.width < 20 || r.height < 20 ? null : [r.left, r.top, r.width, r.height]);
  if (now !== last) { last = now; dioxus.send(JSON.parse(now)); }
  await new Promise(done => setTimeout(done, 60));
}
"#;

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod view {
    use dioxus::desktop::tao::dpi::{LogicalPosition, LogicalSize};
    use dioxus::desktop::wry::{self, dpi, Rect, WebView, WebViewBuilder};
    use dioxus::desktop::DesktopContext;

    use super::{capture, CapturedRequest, WATCH_JS};
    use crate::core::capture_proxy::TrafficSource;

    pub type View = WebView;

    pub fn rect([x, y, w, h]: [f64; 4]) -> Rect {
        let (p, s) = (LogicalPosition::new(x, y), LogicalSize::new(w, h));
        Rect { position: dpi::LogicalPosition::new(p.x, p.y).into(), size: dpi::LogicalSize::new(s.width, s.height).into() }
    }

    pub fn open(win: &DesktopContext, url: &str, at: [f64; 4], tell: tokio::sync::mpsc::UnboundedSender<String>) -> Result<View, String> {
        let on_load = tell.clone();
        WebViewBuilder::new()
            .with_bounds(rect(at))
            .with_url(url)
            .with_initialization_script(WATCH_JS)
            // Websites may record a request here, nothing else.
            .with_ipc_handler(|msg| {
                if let Ok(r) = serde_json::from_str::<CapturedRequest>(msg.body()) {
                    if r.url.starts_with("http") {
                        capture::capture_push(CapturedRequest { source: TrafficSource::Browser, at: chrono::Utc::now(), id: uuid::Uuid::new_v4(), ..r });
                    }
                }
            })
            .with_navigation_handler(|url| url.starts_with("http://") || url.starts_with("https://") || url.starts_with("about:"))
            .with_on_page_load_handler(move |event, url| {
                if matches!(event, wry::PageLoadEvent::Started) {
                    let _ = on_load.send(url);
                }
            })
            .build_as_child(&*win.window)
            .map_err(|e| e.to_string())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod view {
    use dioxus::desktop::DesktopContext;

    pub struct View;
    pub fn rect(at: [f64; 4]) -> [f64; 4] {
        at
    }
    impl View {
        pub fn load_url(&self, _: &str) -> Result<(), String> { Ok(()) }
        pub fn set_visible(&self, _: bool) -> Result<(), String> { Ok(()) }
        pub fn set_bounds(&self, _: [f64; 4]) -> Result<(), String> { Ok(()) }
        pub fn evaluate_script(&self, _: &str) -> Result<(), String> { Ok(()) }
    }
    pub fn open(_: &DesktopContext, _: &str, _: [f64; 4], _: tokio::sync::mpsc::UnboundedSender<String>) -> Result<View, String> {
        Err("The built-in browser needs macOS or Windows. Use the proxy or the Interceptor here.".into())
    }
}

thread_local! {
    /// The website is a native view above the page, so it lives outside of the components.
    static VIEW: RefCell<Option<view::View>> = const { RefCell::new(None) };
}

fn full_url(text: &str) -> String {
    let text = text.trim();
    if text.contains("://") {
        text.to_string()
    } else if text.starts_with("localhost") || text.starts_with("127.") {
        format!("http://{text}")
    } else {
        format!("https://{text}")
    }
}

#[component]
fn BrowserPart() -> Element {
    let st = use_context::<WorkbenchState>();
    let win = dioxus::desktop::use_window();
    let mut address = use_signal(|| st.browser_url.peek().clone());
    let mut place = use_signal(|| None::<[f64; 4]>);
    let mut problem = use_signal(|| None::<String>);
    let (tell, _) = use_hook(|| {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let mut current = st.browser_url;
        let task = spawn(async move {
            while let Some(url) = rx.recv().await {
                address.set(url.clone());
                current.set(url);
            }
        });
        (tx, task)
    });
    use_future(move || async move {
        let mut follow = document::eval(FOLLOW_JS);
        while let Ok(at) = follow.recv::<Option<[f64; 4]>>().await {
            let zoom = f64::from(st.app_settings.peek().ui.zoom_percent) / 100.0;
            let at = at.map(|r| r.map(|v| v * zoom));
            place.set(at);
            VIEW.with_borrow(|v| {
                if let Some(v) = v {
                    if let Some(at) = at {
                        let _ = v.set_bounds(view::rect(at));
                    }
                    let _ = v.set_visible(at.is_some());
                }
            });
        }
    });
    use_drop(|| VIEW.with_borrow_mut(|v| *v = None));
    let mut go = move || {
        let url = full_url(&address.peek());
        if url.len() < 9 {
            return;
        }
        problem.set(None);
        address.set(url.clone());
        let done = VIEW.with_borrow_mut(|v| match v {
            Some(v) => v.load_url(&url).map_err(|e| e.to_string()),
            None => {
                let at = place.peek().unwrap_or([0.0, 0.0, 1.0, 1.0]);
                view::open(&win, &url, at, tell.clone()).map(|new| *v = Some(new))
            }
        });
        if let Err(e) = done {
            problem.set(Some(e));
        }
    };
    let run = |js: &'static str| VIEW.with_borrow(|v| if let Some(v) = v { let _ = v.evaluate_script(js); });
    rsx! {
        div { class: "ws-row browser-bar",
            button { class: "btn-icon", title: "Back", aria_label: "Back", onclick: move |_| run("history.back()"), ActionIcon { name: "arrow-left", size: 14 } }
            button { class: "btn-icon", title: "Forward", aria_label: "Forward", onclick: move |_| run("history.forward()"), ActionIcon { name: "arrow-right", size: 14 } }
            button { class: "btn-icon", title: "Reload", aria_label: "Reload", onclick: move |_| run("location.reload()"), ActionIcon { name: "refresh", size: 14 } }
            input {
                class: "ws-grow",
                r#type: "text",
                aria_label: "Address",
                placeholder: "Enter an address",
                autocapitalize: "off",
                spellcheck: "false",
                value: "{address}",
                oninput: move |e| address.set(e.value()),
                onkeydown: {
                    let mut go = go.clone();
                    move |e| if e.key() == Key::Enter { go() }
                },
            }
            button { class: "btn btn-primary", onclick: move |_| go(), "Go" }
        }
        if let Some(e) = problem() { p { class: "ws-error", role: "alert", "{e}" } }
        div { id: "browser-view", class: "browser-view", p { class: "hint", "Open a website. Its requests are listed on the right." } }
    }
}
