//! Keyboard shortcuts of the window. A combination is written as `mod+shift+k`, where `mod` is
//! Command on a Mac and Control elsewhere.

use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Send,
    Save,
    NewTab,
    CloseTab,
    Search,
    Import,
    PasteCurl,
    Environment,
    Settings,
    Console,
    Focus,
    Layout,
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

impl Action {
    pub const ALL: [Self; 15] = [
        Self::Send,
        Self::Save,
        Self::NewTab,
        Self::CloseTab,
        Self::Search,
        Self::Import,
        Self::PasteCurl,
        Self::Environment,
        Self::Settings,
        Self::Console,
        Self::Focus,
        Self::Layout,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ZoomReset,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Send => "send",
            Self::Save => "save",
            Self::NewTab => "new_tab",
            Self::CloseTab => "close_tab",
            Self::Search => "search",
            Self::Import => "import",
            Self::PasteCurl => "paste_curl",
            Self::Environment => "environment",
            Self::Settings => "settings",
            Self::Console => "console",
            Self::Focus => "focus",
            Self::Layout => "layout",
            Self::ZoomIn => "zoom_in",
            Self::ZoomOut => "zoom_out",
            Self::ZoomReset => "zoom_reset",
        }
    }

    /// Group and name shown in Settings.
    pub fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::Send => ("Request", "Send request"),
            Self::Save => ("Request", "Save request"),
            Self::NewTab => ("Tabs", "New request tab"),
            Self::CloseTab => ("Tabs", "Close tab"),
            Self::Search => ("Window", "Search everything"),
            Self::Import => ("Window", "Import"),
            Self::PasteCurl => ("Request", "Add the cURL command from the clipboard"),
            Self::Environment => ("Window", "Show variables"),
            Self::Settings => ("Window", "Open settings"),
            Self::Console => ("Window", "Show or hide the console"),
            Self::Focus => ("Window", "Hide everything but the request"),
            Self::Layout => ("Window", "Response beside or below the request"),
            Self::ZoomIn => ("Window", "Zoom in"),
            Self::ZoomOut => ("Window", "Zoom out"),
            Self::ZoomReset => ("Window", "Reset zoom"),
        }
    }

    pub fn defaults(self) -> &'static [&'static str] {
        match self {
            Self::Send => &["mod+enter"],
            Self::Save => &["mod+s"],
            Self::NewTab => &["mod+t"],
            Self::CloseTab => &["mod+w"],
            Self::Search => &["mod+k", "mod+shift+p"],
            Self::Import => &["mod+o"],
            Self::PasteCurl => &["mod+shift+v"],
            Self::Environment => &["mod+e"],
            Self::Settings => &["mod+,"],
            Self::Console => &["mod+alt+c"],
            Self::Focus => &["mod+shift+\\"],
            Self::Layout => &["mod+shift+l"],
            Self::ZoomIn => &["mod+=", "mod+shift+="],
            Self::ZoomOut => &["mod+-", "mod+shift+-"],
            Self::ZoomReset => &["mod+0"],
        }
    }
}

/// Shortcuts that can not be changed, for the list in Settings.
pub const FIXED: [(&str, &str); 9] = [
    ("mod+1", "Go to tab 1 to 9"),
    ("esc", "Close what is open"),
    ("mod+d", "Duplicate in the sidebar"),
    ("f2", "Rename in the sidebar"),
    ("delete", "Delete in the sidebar"),
    ("mod+c", "Copy"),
    ("mod+x", "Cut"),
    ("mod+v", "Paste"),
    ("mod+z", "Undo"),
];

/// Combinations of the user. An empty text turns the shortcut off.
pub type Changed = BTreeMap<String, String>;

pub fn combos(changed: &Changed, a: Action) -> Vec<String> {
    match changed.get(a.key()) {
        Some(c) if c.is_empty() => Vec::new(),
        Some(c) => vec![c.clone()],
        None => a.defaults().iter().map(|c| c.to_string()).collect(),
    }
}

pub fn find(changed: &Changed, combo: &str) -> Option<Action> {
    Action::ALL.into_iter().find(|a| combos(changed, *a).iter().any(|c| c == combo))
}

/// Why a combination can not be used for `a`, or `None`.
pub fn problem(changed: &Changed, a: Action, combo: &str) -> Option<String> {
    let last = combo.rsplit('+').next().unwrap_or_default();
    let is_f = last.len() > 1 && last.starts_with('f') && last[1..].chars().all(|c| c.is_ascii_digit());
    if !combo.starts_with("mod+") && !is_f {
        return Some(format!("Use {} together with another key, or one of F1 to F12.", if cfg!(target_os = "macos") { "Command or Control" } else { "Control" }));
    }
    let tab = combo.strip_prefix("mod+").is_some_and(|k| k.len() == 1 && ('1'..='9').contains(&k.chars().next().unwrap_or('0')));
    if tab || combo == "mod+a" {
        return Some(format!("{} is already used for something that can not be changed.", label(combo)));
    }
    if let Some((_, what)) = FIXED.iter().find(|(c, _)| *c == combo) {
        return Some(format!("{} is already used: {what}.", label(combo)));
    }
    let other = find(changed, combo).filter(|o| *o != a)?;
    Some(format!("{} is already used: {}.", label(combo), other.label().1))
}

/// `mod+shift+k` as people read it.
pub fn label(combo: &str) -> String {
    let mac = cfg!(target_os = "macos");
    // "mod++" can not happen: the plus key is called "=".
    let parts: Vec<String> = combo
        .split('+')
        .map(|p| match p {
            "mod" => if mac { "⌘" } else { "Ctrl" }.to_string(),
            "shift" => if mac { "⇧" } else { "Shift" }.to_string(),
            "alt" => if mac { "⌥" } else { "Alt" }.to_string(),
            "enter" => if mac { "↩" } else { "Enter" }.to_string(),
            "=" => "+".to_string(),
            "up" => "↑".to_string(),
            "down" => "↓".to_string(),
            "left" => "←".to_string(),
            "right" => "→".to_string(),
            k if k.chars().count() == 1 => k.to_uppercase(),
            k => k.chars().next().map(|c| c.to_uppercase().collect::<String>() + &k[c.len_utf8()..]).unwrap_or_default(),
        })
        .collect();
    parts.join(if mac { "" } else { "+" })
}

/// The first combination of an action, or nothing when it is turned off.
pub fn shown(changed: &Changed, a: Action) -> String {
    combos(changed, a).first().map(|c| label(c)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_shortcut_replaces_the_usual_one() {
        let mut c = Changed::new();
        assert_eq!(find(&c, "mod+shift+p"), Some(Action::Search));
        c.insert("search".into(), "mod+shift+f".into());
        c.insert("import".into(), String::new());
        assert_eq!(find(&c, "mod+k"), None);
        assert_eq!(find(&c, "mod+shift+f"), Some(Action::Search));
        assert_eq!(find(&c, "mod+o"), None);
        assert!(problem(&c, Action::Save, "mod+shift+f").unwrap().contains("Search everything"));
        assert_eq!(problem(&c, Action::Save, "mod+k"), None);
        assert!(problem(&c, Action::Save, "k").is_some());
        assert!(problem(&c, Action::Save, "mod+3").is_some());
        assert_eq!(problem(&c, Action::Save, "f5"), None);
    }

    #[test]
    fn no_two_actions_share_a_default() {
        let all: Vec<&str> = Action::ALL.iter().flat_map(|a| a.defaults()).copied().collect();
        let mut once = all.clone();
        once.sort();
        once.dedup();
        assert_eq!(once.len(), all.len());
    }
}
