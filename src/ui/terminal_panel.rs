//! Terminal in the place of the console.

use std::time::Duration;

use dioxus::prelude::*;

use super::icons::ActionIcon;
use crate::core::terminal;

#[component]
pub fn TerminalPanel(folder: String, resizing: bool, on_close: EventHandler<()>, on_resize_start: EventHandler<f64>) -> Element {
    let mut view = use_signal(|| {
        terminal::start_in(&folder);
        terminal::view()
    });
    let mut line = use_signal(String::new);
    let mut back = use_signal(|| 0usize);
    use_future(move || async move {
        let mut last = 0;
        loop {
            let now = terminal::version();
            if now != last {
                last = now;
                view.set(terminal::view());
                // Stays at the end, unless the person scrolled up.
                let _ = document::eval("requestAnimationFrame(() => { const e = document.getElementById('putman-terminal'); if (e && (e.scrollHeight - e.scrollTop - e.clientHeight < 200)) e.scrollTop = e.scrollHeight; });");
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    });
    let v = view.read();
    let running = v.running;
    let text = terminal::plain(&v.output);
    let at = v.folder.clone();
    let keys = move |e: Event<KeyboardData>| {
        let ctrl = e.modifiers().ctrl();
        match e.key() {
            Key::Enter => {
                terminal::enter(&line());
                line.set(String::new());
                back.set(0);
            }
            Key::ArrowUp | Key::ArrowDown => {
                e.prevent_default();
                let past = view.peek().past.clone();
                let next = if e.key() == Key::ArrowUp { (back() + 1).min(past.len()) } else { back().saturating_sub(1) };
                back.set(next);
                line.set(if next == 0 { String::new() } else { past[past.len() - next].clone() });
            }
            Key::Character(c) if ctrl && c == "c" => terminal::stop(),
            Key::Character(c) if ctrl && c == "d" => terminal::end_input(),
            Key::Character(c) if ctrl && c == "l" => terminal::clear(),
            _ => {}
        }
        // Letters typed here are not shortcuts of the app.
        if !e.modifiers().meta() {
            e.stop_propagation();
        }
    };
    rsx! {
        div { class: "console-wrap",
            div {
                class: if resizing { "console-resize active" } else { "console-resize" },
                title: "Drag to resize the terminal",
                onmousedown: move |e| {
                    e.prevent_default();
                    e.stop_propagation();
                    on_resize_start.call(e.client_coordinates().y);
                },
            }
            div { class: "console-bar",
                div { class: "console-bar-left",
                    span { class: "console-title", ActionIcon { name: "terminal", size: 13 } "Terminal" }
                    span { class: "hint ws-clip", title: "{at}", "{at}" }
                }
                div { class: "console-bar-right",
                    if running { button { class: "console-btn-text console-btn-danger", r#type: "button", title: "Ctrl+C", onclick: move |_| terminal::stop(), "Stop" } }
                    button { class: "console-btn-text", r#type: "button", onclick: move |_| super::copy_to_clipboard(&terminal::plain(&view.peek().output)), "Copy" }
                    button { class: "console-btn-text", r#type: "button", onclick: move |_| terminal::clear(), "Clear" }
                    button { class: "btn-icon", r#type: "button", title: "Close terminal", aria_label: "Close terminal", onclick: move |_| on_close.call(()), ActionIcon { name: "close", size: 13 } }
                }
            }
            div { class: "console-body terminal-body", id: "putman-terminal",
                pre { "{text}" }
                div { class: "terminal-line",
                    span { class: "hint", if running { ">" } else { "$" } }
                    input {
                        r#type: "text",
                        spellcheck: "false",
                        autocomplete: "off",
                        aria_label: if running { "Input for the running program" } else { "Command" },
                        value: "{line}",
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        oninput: move |e| line.set(e.value()),
                        onkeydown: keys,
                    }
                }
            }
        }
    }
}
