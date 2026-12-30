//! `:tab-order`, `pane_tab_move_left` and `pane_tab_move_right`: the tab in view
//! moves to another place in its project (#1679). Whatever moves a tab goes
//! through [`App::move_tab`].
//!
//! The order is the project's own: tab numbers and the saved session read the
//! list itself, and what outlives a pass goes by a tab's id. What keeps an
//! index instead is brought along by [`App::move_tab`].

use super::super::{App, Effect};
use super::NO_PANE;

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

    /// Say where the tab in view is.
    pub(in crate::app) fn say_tab_place(&mut self) {
        if let Some(tabs) = self.runtime.project().pane_tabs.as_ref() {
            let (name, n) = (tabs.active_info().shown_label(), tabs.active_index() + 1);
            self.state
                .flash_info(format!("tab-order: {name} is tab {n}"));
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

    /// Move the tab in view one place left or right. At that end it stays, and
    /// the message says where it is all the same.
    pub(in crate::app) fn step_tab(&mut self, right: bool) -> Vec<Effect> {
        if let Some((_, at)) = self.tabs_to_order() {
            let to = if right { at + 1 } else { at.saturating_sub(1) };
            self.move_tab(at, to);
            self.say_tab_place();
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
            .map(|(i, tab)| format!("{} {}", i + 1, tab.info.shown_label()))
            .collect();
        app.state
            .flash_info(format!("tab-order: {}", order.join("  ")));
        return Vec::new();
    }
    match args.parse::<usize>() {
        Ok(n) if (1..=open).contains(&n) => {
            app.move_tab(at, n - 1);
            app.say_tab_place();
        }
        _ => app
            .state
            .flash_error(format!("usage: :tab-order N, a place from 1–{open}")),
    }
    Vec::new()
}
