//! Bottom bar: console on the left, workspace tools and layout toggles on the right.

use dioxus::prelude::*;

use crate::core::{ConsoleLevel, WorkbenchLayout};
use crate::ui::icons::ActionIcon;
use crate::ui::workbench::right_sidebar::RightPanel;
use crate::ui::workbench::modals::VAULT_TAB;
use crate::ui::workbench::state::WorkbenchState;

#[component]
pub fn FooterBar(st: WorkbenchState) -> Element {
    let mut terminal_open = st.terminal_open;
    let console_shown = (st.console_open)() && !terminal_open();
    let mut show_cookies = st.show_cookies;
    let mut app_settings = st.app_settings;
    let mut status_msg = st.status_msg;
    let mut right_panel = st.right_panel;
    let ui = app_settings().ui;
    let err_count = st
        .console_lines
        .read()
        .iter()
        .filter(|l| matches!(l.level, ConsoleLevel::Error | ConsoleLevel::Warn))
        .count();
    let is_row = ui.layout == WorkbenchLayout::Row;
    let layout_icon = if is_row { "split-col" } else { "split-row" };
    let sidebar_hidden = ui.sidebar_hidden;
    let vars_open = |tab: usize| (st.show_vars)() && (st.vars_active_tab)() == tab;

    let open_vars = move |tab: usize| {
        let mut st = st;
        st.hide_stage_pages();
        st.vars_active_tab.set(tab);
        st.vars_tab_open.set(true);
        st.show_vars.set(true);
    };

    rsx! {
        footer { class: "app-footer",
            div { class: "footer-side",
                super::source_menu::SourceMenu {}
                button {
                    class: if console_shown { "foot-btn active" } else { "foot-btn" },
                    title: "Show or hide the console (⌘⌥C)",
                    onclick: move |_| st.toggle_console(),
                    ActionIcon { name: "terminal", size: 13 }
                    span { "Console" }
                    if !console_shown && err_count > 0 {
                        span { class: "foot-badge", "{err_count}" }
                    }
                }
                button {
                    class: if terminal_open() { "foot-btn active" } else { "foot-btn" },
                    title: "Show or hide the terminal",
                    onclick: move |_| terminal_open.toggle(),
                    ActionIcon { name: "code", size: 13 }
                    span { "Terminal" }
                }
                if ui.show_status_bar {
                    if let Some(p) = (st.mock_port)() {
                        span { class: "mock-status-pill", "mock :{p}" }
                    }
                    if !status_msg().is_empty() {
                        span { class: "foot-status", title: "{status_msg}", role: "status", "{status_msg}" }
                    }
                }
            }
            div { class: "footer-side",
                button {
                    class: "foot-btn",
                    title: "Manage cookies",
                    onclick: move |_| show_cookies.set(true),
                    "Cookies"
                }
                button {
                    class: if vars_open(1) { "foot-btn active" } else { "foot-btn" },
                    title: "Global variables",
                    onclick: move |_| open_vars(1),
                    "Globals"
                }
                button {
                    class: if vars_open(VAULT_TAB) { "foot-btn active" } else { "foot-btn" },
                    title: "Vault secrets, stored on this machine",
                    onclick: move |_| open_vars(VAULT_TAB),
                    "Vault"
                }
                button {
                    class: "foot-btn",
                    title: "Deleted collections",
                    onclick: move |_| {
                        let mut open = st.show_trash;
                        open.set(true);
                    },
                    "Trash"
                }
                button {
                    class: if (st.show_runner)() { "foot-btn active" } else { "foot-btn" },
                    title: "Open the Collection Runner",
                    onclick: move |_| {
                        let mut st = st;
                        st.hide_stage_pages();
                        st.runner_tab_open.set(true);
                        st.show_runner.set(true);
                    },
                    "Runner"
                }
                span { class: "foot-sep", aria_hidden: "true" }
                button {
                    class: "foot-btn foot-icon",
                    title: if is_row { "Move response below the request (⌘⇧L)" } else { "Move response beside the request (⌘⇧L)" },
                    aria_label: "Switch request and response layout",
                    onclick: move |_| {
                        let mut s = app_settings();
                        s.ui.layout = s.ui.layout.toggle();
                        let msg = match s.ui.layout {
                            WorkbenchLayout::Row => "Layout: Side-by-Side",
                            WorkbenchLayout::Column => "Layout: Top / Bottom",
                        };
                        app_settings.set(s);
                        st.persist_local();
                        status_msg.set(msg.into());
                    },
                    ActionIcon { name: layout_icon, size: 14 }
                }
                button {
                    class: if sidebar_hidden { "foot-btn foot-icon" } else { "foot-btn foot-icon active" },
                    title: if sidebar_hidden { "Show sidebar" } else { "Hide sidebar" },
                    aria_label: "Show or hide the left sidebar",
                    aria_pressed: if sidebar_hidden { "false" } else { "true" },
                    onclick: move |_| {
                        let mut s = app_settings();
                        s.ui.sidebar_hidden = !s.ui.sidebar_hidden;
                        app_settings.set(s);
                        st.persist_local();
                    },
                    ActionIcon { name: "panel-left", size: 14 }
                }
                button {
                    class: if right_panel().is_some() { "foot-btn foot-icon active" } else { "foot-btn foot-icon" },
                    title: if right_panel().is_some() { "Hide right sidebar" } else { "Show right sidebar" },
                    aria_label: "Show or hide the right sidebar",
                    aria_pressed: if right_panel().is_some() { "true" } else { "false" },
                    onclick: move |_| {
                        let next = if right_panel().is_some() { None } else { Some(RightPanel::Code) };
                        right_panel.set(next);
                    },
                    ActionIcon { name: "panel-right", size: 14 }
                }
            }
        }
    }
}
