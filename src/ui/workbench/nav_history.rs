//! Back / forward history for the header arrows (which main-section page was visited, in order).

use uuid::Uuid;

use super::state::WorkbenchState;
use dioxus::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavEntry {
    Home,
    Request(Uuid),
    /// Page of one item: collection, example, environment, schedule or run.
    Collection(Uuid),
    Settings,
    Vars,
    Runner,
    Perf,
    Team,
    Lint,
    WhatsNew,
}

const NAV_MAX: usize = 100;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavHistory {
    entries: Vec<NavEntry>,
    pos: usize,
}

impl NavHistory {
    pub fn current(&self) -> Option<NavEntry> {
        self.entries.get(self.pos).copied()
    }

    /// Record a page. Visiting a new page after going back drops the forward entries.
    pub fn visit(&mut self, entry: NavEntry) {
        if self.current() == Some(entry) {
            return;
        }
        if !self.entries.is_empty() {
            self.entries.truncate(self.pos + 1);
        }
        self.entries.push(entry);
        if self.entries.len() > NAV_MAX {
            self.entries.remove(0);
        }
        self.pos = self.entries.len() - 1;
    }

    /// Nearest entry in `step` direction that can still be opened, without moving.
    pub fn peek(&self, step: isize, openable: impl Fn(NavEntry) -> bool) -> Option<usize> {
        let cur = self.current();
        let mut i = self.pos as isize + step;
        while i >= 0 && (i as usize) < self.entries.len() {
            let entry = self.entries[i as usize];
            if Some(entry) != cur && openable(entry) {
                return Some(i as usize);
            }
            i += step;
        }
        None
    }

    pub fn jump(&mut self, pos: usize) -> Option<NavEntry> {
        let entry = self.entries.get(pos).copied()?;
        self.pos = pos;
        Some(entry)
    }
}

/// The page shown in the main section right now (same precedence as the stage).
pub fn current_page(st: WorkbenchState) -> NavEntry {
    if (st.show_settings)() {
        NavEntry::Settings
    } else if (st.show_vars)() {
        NavEntry::Vars
    } else if (st.show_runner)() {
        NavEntry::Runner
    } else if (st.show_perf)() {
        NavEntry::Perf
    } else if (st.show_team)() {
        NavEntry::Team
    } else if (st.show_lint)() {
        NavEntry::Lint
    } else if (st.show_whats_new)() {
        NavEntry::WhatsNew
    } else if let Some(id) = (st.editing_collection_id)() {
        NavEntry::Collection(id)
    } else if (st.show_home)() || st.open_tabs.read().is_empty() {
        NavEntry::Home
    } else {
        NavEntry::Request(st.draft.read().id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn any(_: NavEntry) -> bool {
        true
    }

    #[test]
    fn back_and_forward_follow_visits() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut nav = NavHistory::default();
        assert_eq!(nav.peek(-1, any), None);
        nav.visit(NavEntry::Request(a));
        nav.visit(NavEntry::Request(a));
        nav.visit(NavEntry::Settings);
        nav.visit(NavEntry::Request(b));
        let i = nav.peek(-1, any).unwrap();
        assert_eq!(nav.jump(i), Some(NavEntry::Settings));
        let i = nav.peek(-1, any).unwrap();
        assert_eq!(nav.jump(i), Some(NavEntry::Request(a)));
        assert_eq!(nav.peek(-1, any), None);
        let i = nav.peek(1, any).unwrap();
        assert_eq!(nav.jump(i), Some(NavEntry::Settings));
    }

    #[test]
    fn new_visit_drops_forward_entries() {
        let mut nav = NavHistory::default();
        nav.visit(NavEntry::Home);
        nav.visit(NavEntry::Settings);
        let i = nav.peek(-1, any).unwrap();
        nav.jump(i);
        nav.visit(NavEntry::Runner);
        assert_eq!(nav.peek(1, any), None);
        assert_eq!(nav.current(), Some(NavEntry::Runner));
    }

    #[test]
    fn closed_pages_are_skipped() {
        let gone = Uuid::new_v4();
        let mut nav = NavHistory::default();
        nav.visit(NavEntry::Home);
        nav.visit(NavEntry::Request(gone));
        nav.visit(NavEntry::Settings);
        let i = nav.peek(-1, |e| e != NavEntry::Request(gone)).unwrap();
        assert_eq!(nav.jump(i), Some(NavEntry::Home));
    }

    #[test]
    fn length_is_capped() {
        let mut nav = NavHistory::default();
        for _ in 0..(NAV_MAX + 20) {
            nav.visit(NavEntry::Request(Uuid::new_v4()));
        }
        assert_eq!(nav.entries.len(), NAV_MAX);
        assert_eq!(nav.pos, NAV_MAX - 1);
    }
}
