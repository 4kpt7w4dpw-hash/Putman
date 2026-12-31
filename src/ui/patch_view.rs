//! Shows a unified diff, one collapsible part per file.

use dioxus::prelude::*;

use crate::ui::icons::ActionIcon;

/// Lines drawn per file before "Show all".
const FIRST_LINES: usize = 400;

#[derive(Clone, Debug, PartialEq)]
pub struct FilePatch {
    pub path: String,
    /// "Added", "Deleted" or "Changed".
    pub state: &'static str,
    /// Lines from the first `@@` on.
    pub lines: Vec<String>,
}

pub fn split_patch(patch: &str) -> Vec<FilePatch> {
    let mut files: Vec<FilePatch> = Vec::new();
    let mut in_body = false;
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            // "a/<path> b/<path>": without renames both halves are the same.
            let path = rest.get(..rest.len() / 2).unwrap_or(rest).trim_matches('"');
            let path = path.strip_prefix("a/").unwrap_or(path).to_string();
            files.push(FilePatch { path, state: "Changed", lines: Vec::new() });
            in_body = false;
            continue;
        }
        let Some(file) = files.last_mut() else { continue };
        if line.starts_with("@@") || line.starts_with("Binary files") {
            in_body = true;
        }
        if in_body {
            file.lines.push(line.to_string());
        } else if line.starts_with("new file") {
            file.state = "Added";
        } else if line.starts_with("deleted file") {
            file.state = "Deleted";
        }
    }
    files
}

#[component]
pub fn PatchView(patch: String, #[props(default)] on_comment: Option<EventHandler<String>>) -> Element {
    let files = use_memo(use_reactive!(|(patch,)| split_patch(&patch)));
    let files = files.read();
    let few = files.len() <= 5;
    rsx! {
        div { class: "patch",
            if files.is_empty() { p { class: "hint", "No differences." } }
            for f in files.iter() {
                PatchFile { key: "{f.path}", file: f.clone(), start_open: few, on_comment }
            }
        }
    }
}

#[component]
fn PatchFile(file: FilePatch, start_open: bool, on_comment: Option<EventHandler<String>>) -> Element {
    let mut open = use_signal(|| start_open);
    let mut all = use_signal(|| false);
    let arrow = if open() { "chevron-down" } else { "chevron-right" };
    let count = |c: char| file.lines.iter().filter(|l| l.starts_with(c)).count();
    let (added, removed) = (count('+'), count('-'));
    let shown = if all() { file.lines.len() } else { FIRST_LINES };
    let path = file.path.clone();
    rsx! {
        div { class: "patch-file",
            div { class: "patch-head",
                button { r#type: "button", aria_expanded: if open() { "true" } else { "false" }, onclick: move |_| open.toggle(),
                    ActionIcon { name: arrow, size: 12 }
                    code { "{file.path}" }
                }
                span { class: "hint", "{file.state}" }
                span { class: "patch-count", "+{added} −{removed}" }
                if let Some(on_comment) = on_comment {
                    button { class: "link-btn", r#type: "button", onclick: move |_| on_comment.call(path.clone()), "Comment" }
                }
            }
            if open() {
                div { class: "patch-lines",
                    for (i, l) in file.lines.iter().take(shown).enumerate() {
                        div { key: "{i}",
                            class: match l.chars().next() { Some('+') => "diff-line diff-line-add", Some('-') => "diff-line diff-line-del", Some('@') => "diff-line diff-line-hunk", _ => "diff-line diff-line-ctx" },
                            span { class: "diff-text", "{l}" }
                        }
                    }
                }
                if file.lines.len() > shown {
                    button { class: "link-btn", r#type: "button", onclick: move |_| all.set(true), "Show all {file.lines.len()} lines" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_is_split_into_files() {
        let patch = "diff --git a/x y.json b/x y.json\nindex 1..2 100644\n--- a/x y.json\n+++ b/x y.json\n@@ -1 +1 @@\n-one\n+two\n\
                     diff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+--- not a header\n";
        let files = split_patch(patch);
        assert_eq!(files.iter().map(|f| (f.path.as_str(), f.state)).collect::<Vec<_>>(), [("x y.json", "Changed"), ("new.txt", "Added")]);
        assert_eq!(files[0].lines, ["@@ -1 +1 @@", "-one", "+two"]);
        assert_eq!(files[1].lines.last().unwrap(), "+--- not a header");
    }
}
