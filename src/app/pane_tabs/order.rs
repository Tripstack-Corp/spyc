//! `:tab-order`, `pane_tab_move_left` and `pane_tab_move_right`: the tab in view
//! moves to another place in its project (#1679). Whatever moves a tab goes
//! through [`App::move_tab`].
//!
//! The order is the project's own: tab numbers and the saved session read the
//! list itself, and what outlives a pass goes by a tab's id. What keeps an
//! index instead is brought along by [`App::move_tab`].

use super::super::{App, Effect};
use super::NO_PANE;
use crate::lua::{Snapshot, TabRow};

impl App {
    /// Move the project's tab at `from` to `to`, and with it whatever is kept
    /// by a tab's index. Whether it moved.
    pub(in crate::app) fn move_tab(&mut self, from: usize, to: usize) -> bool {
        let tabs = self.runtime.project_mut().pane_tabs.as_mut();
        let Some(moved) = tabs.and_then(|tabs| tabs.move_tab(from, to)) else {
            return false;
        };
        if let Some((_, tab)) = self.runtime.pane_scroll_settle.as_mut() {
            *tab = moved.follow(*tab);
        }
        if let Some(streak) = self.view.pane_scroll_streak.as_mut() {
            streak.tab_index = moved.follow(streak.tab_index);
        }
        self.renumber_held_question();
        true
    }

    /// Say that the tab at `at` is there.
    pub(in crate::app) fn say_tab_place(&mut self, at: usize) {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        if let Some(tab) = tabs.and_then(|tabs| tabs.tabs().get(at)) {
            let said = format!("tab-order: {} is tab {}", tab.info.shown_label(), at + 1);
            self.state.flash_info(said);
        }
    }

    /// How many tabs there are to put in order and which is in view; said, when
    /// there are too few.
    fn tabs_to_order(&mut self) -> Option<(usize, usize)> {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        match tabs.map(|tabs| (tabs.len(), tabs.active_index())) {
            Some((open, at)) if open > 1 => return Some((open, at)),
            Some(_) => self
                .state
                .flash_error("tab-order: one tab is open, so there is nothing to order"),
            None => self.state.flash_error(format!("tab-order: {NO_PANE}")),
        }
        None
    }

    /// What a script that starts now reads: the context, and the project's tabs
    /// in their order.
    pub(in crate::app) fn lua_snapshot(&self) -> Snapshot {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let rows = tabs.into_iter().flat_map(|tabs| {
            let each = tabs.tabs().iter().enumerate();
            each.map(|(i, tab)| TabRow {
                name: tab.info.shown_label(),
                agent: Some(tab.info.agent().name()).filter(|name| !name.is_empty()),
                active: i == tabs.active_index(),
            })
        });
        Snapshot {
            context: self.snapshot_context(),
            tabs: rows.collect(),
        }
    }

    /// Move the tab in view one place left or right. At that end it stays, and
    /// the message says where it is all the same.
    pub(in crate::app) fn step_tab(&mut self, right: bool) -> Vec<Effect> {
        if let Some((open, at)) = self.tabs_to_order() {
            let right_one = (at + 1).min(open - 1);
            let to = if right {
                right_one
            } else {
                at.saturating_sub(1)
            };
            self.move_tab(at, to);
            self.say_tab_place(to);
        }
        Vec::new()
    }
}

/// `:tab-order N` moves the tab in view to place `N` of its project's tabs.
/// Bare, it says their order.
pub(in crate::app) fn cmd_tab_order(app: &mut App, args: &str) -> Vec<Effect> {
    let Some((open, at)) = app.tabs_to_order() else {
        return Vec::new();
    };
    if args.is_empty() {
        let tabs = app.runtime.project().pane_tabs.as_ref();
        let order: Vec<String> = tabs
            .into_iter()
            .flat_map(|tabs| tabs.tabs().iter().enumerate())
            .map(|(i, tab)| format!("{} {}", i + 1, tab.info.shown_with_end()))
            .collect();
        app.state
            .flash_info(format!("tab-order: {}", order.join("  ")));
        return Vec::new();
    }
    // `+1` parses as 1, and may be meant as one place on.
    match args.parse::<usize>() {
        Ok(n) if (1..=open).contains(&n) && !args.starts_with('+') => {
            app.move_tab(at, n - 1);
            app.say_tab_place(n - 1);
        }
        _ => app
            .state
            .flash_error(format!("usage: :tab-order N, a place from 1–{open}")),
    }
    Vec::new()
}
