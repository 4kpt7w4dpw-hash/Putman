//! A Markdown description that can be read and, after a click, written.

use dioxus::prelude::*;

use crate::ui::icons::ActionIcon;
use crate::ui::markdown::Markdown;

/// Puts Markdown marks around the selected text of the field `id`, or at the start of its lines.
fn mark(id: &str, before: &str, after: &str, lines: bool) {
    let q = |s: &str| serde_json::to_string(s).unwrap_or_default();
    document::eval(&format!(
        r#"
        const t = document.getElementById({}); if (!t) return;
        const before = {}, after = {}, lines = {lines};
        let a = t.selectionStart, b = t.selectionEnd;
        if (lines) a = t.value.lastIndexOf('\n', a - 1) + 1;
        const picked = t.value.slice(a, b);
        const text = lines ? picked.split('\n').map((l, i) => (before === '1. ' ? (i + 1) + '. ' : before) + l).join('\n') : before + (picked || 'text') + after;
        t.setRangeText(text, a, b, 'end');
        if (!lines && !picked) t.setSelectionRange(a + before.length, a + before.length + 4);
        t.dispatchEvent(new Event('input', {{ bubbles: true }}));
        t.focus();
        "#,
        q(id),
        q(before),
        q(after)
    ));
}

#[component]
pub fn DescriptionEditor(
    /// Tells this field from others on the page.
    id: String,
    value: String,
    #[props(default = "Add a description. Markdown works here.".to_string())] placeholder: String,
    /// Starts in the text field instead of the finished text.
    #[props(default)]
    open: bool,
    on_change: EventHandler<String>,
) -> Element {
    let mut writing = use_signal(|| open);
    let mut preview = use_signal(|| false);
    // Kept here so a slow save does not take letters away while typing.
    let mut text = use_signal(|| value.clone());
    use_effect(use_reactive!(|value| {
        if *text.peek() != value {
            text.set(value);
        }
    }));
    let field = format!("desc-{id}");
    if !writing() {
        let empty = text.read().trim().is_empty();
        return rsx! {
            div {
                class: if empty { "col-description empty" } else { "col-description" },
                role: "button", tabindex: "0", title: "Click to edit",
                onclick: move |_| writing.set(true),
                onkeydown: move |e| if e.key() == Key::Enter { e.prevent_default(); writing.set(true) },
                if empty { "{placeholder}" } else { Markdown { text: text() } }
            }
        };
    }
    rsx! {
        div {
            class: "col-description-edit",
            onkeydown: move |e| if e.key() == Key::Escape && !open { e.stop_propagation(); writing.set(false) },
            div { class: "ws-row desc-tools", role: "toolbar", aria_label: "Text format",
                for (icon, name, before, after, lines) in [
                    ("text", "Heading", "## ", "", true),
                    ("star", "Bold", "**", "**", false),
                    ("pen-tool", "Italic", "_", "_", false),
                    ("code", "Code", "`", "`", false),
                    ("link", "Link", "[", "](https://)", false),
                    ("list", "List", "- ", "", true),
                    ("list-checks", "Numbered list", "1. ", "", true),
                    ("message-square", "Quote", "> ", "", true),
                ] {
                    button {
                        key: "{name}", class: "btn-icon", r#type: "button", title: name, aria_label: name, disabled: preview(),
                        // The field keeps its selection.
                        onmousedown: |e| e.prevent_default(),
                        onclick: { let field = field.clone(); move |_| mark(&field, before, after, lines) },
                        if name == "Bold" { strong { "B" } } else if name == "Italic" { em { "I" } } else if name == "Heading" { "H" } else { ActionIcon { name: icon, size: 13 } }
                    }
                }
                span { class: "ws-push" }
                button { class: "btn btn-ghost btn-sm", r#type: "button", aria_pressed: "{preview()}", onclick: move |_| preview.toggle(), if preview() { "Write" } else { "Preview" } }
                if !open { button { class: "btn btn-ghost btn-sm", r#type: "button", onclick: move |_| { preview.set(false); writing.set(false) }, "Done" } }
            }
            if preview() {
                div { class: "col-description", Markdown { text: text() } }
            } else {
                textarea {
                    id: "{field}", class: "ws-area", rows: 10, placeholder: "{placeholder}", aria_label: "Description", value: "{text}",
                    onmounted: move |e| async move { if !open { let _ = e.set_focus(true).await; } },
                    oninput: move |e| { text.set(e.value()); on_change.call(e.value()); },
                }
            }
        }
    }
}
