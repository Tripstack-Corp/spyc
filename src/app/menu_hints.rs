//! A menu's hint fades as the key is learned. A row fired by a click or `Enter`
//! names the key that does the same (`mouse::name_the_key`) until the action
//! has been fired by its own key `[ui] menu_hints_fade_after` times: an
//! `Action` counted under its `canonical_name`, a pager's row under its
//! `PagerAction::name`. Only a key counts, so clicking a row can't silence the
//! lesson it is there to give. The counts and the first-menu flag are the
//! Model's `state.learned`; each change returns an `Effect::SaveLearned` for the
//! executor to write `learned.json`.
//!
//! Also `:hints`, which lists what has faded, with `reset` forgets it all, and
//! with `off` or `on` hides or shows every hint for this run: these, `. menu`
//! and the prompt row's keys of the view in use (`render/view_keys.rs`).

use strum::IntoEnumIterator;

use super::pager_handler::PagerAction;
use super::{App, Effect};
use crate::config::{MenuHints, UiConfig};
use crate::keymap::Action;
use crate::state::Learned;

impl App {
    /// `[ui]` as this run has it: `:hints off` turns every hint off.
    pub(super) fn key_hints(&self) -> UiConfig {
        let mut ui = self.state.active_project().config.ui;
        if self.state.hints_off {
            ui.menu_hints = MenuHints::Off;
        }
        ui
    }

    /// Count `action` as fired by its key, toward its menu hint's fade, and
    /// return the write the count needs if it moved.
    pub(super) fn learn_key(&mut self, action: &Action) -> Option<Effect> {
        self.learn(action.canonical_name())
    }

    /// Count a pager's `action` as fired by its key, under its row's name.
    pub(super) fn learn_pager_key(&mut self, action: PagerAction) -> Option<Effect> {
        self.learn(action.name())
    }

    /// Count one key-fired dispatch of what `name` names, and return the write
    /// the count needs if it moved.
    pub(super) fn learn(&mut self, name: &str) -> Option<Effect> {
        let cap = self.key_hints().count_cap()?;
        self.state
            .learned
            .record(name, cap)
            .then(|| Effect::SaveLearned(self.state.learned.clone()))
    }

    /// Note that an object's menu has opened, which retires the status bar's
    /// `. menu`, and return the write that needs the first time.
    pub(super) fn learn_menu(&mut self) -> Option<Effect> {
        if !self.key_hints().teaches() {
            return None;
        }
        self.state
            .learned
            .see_menu()
            .then(|| Effect::SaveLearned(self.state.learned.clone()))
    }

    /// Whether a menu row for the action named `name` still names its key.
    pub(super) fn names_the_key(&self, name: &str) -> bool {
        self.key_hints()
            .names_the_key(self.state.learned.count(name))
    }

    /// Whether the menu's key is still to be learned: no object's menu has ever
    /// opened, and the menus teach. The status bar then shows `. menu` where the
    /// prompt row's keys don't (`bar_names_the_menu_key`).
    pub(super) fn teaches_the_menu_key(&self) -> bool {
        !self.state.learned.menu_seen && self.key_hints().teaches()
    }
}

/// The executor's half of `Effect::SaveLearned`. A failed write is logged, not
/// flashed: the next change writes the whole file again.
pub(super) fn persist(learned: &Learned) {
    if let Err(e) = learned.save() {
        crate::spyc_debug!("learned.json: {e:#}");
    }
}

/// `:hints` lists the actions whose menu hint has faded; `:hints reset` forgets
/// every count and the first-menu flag, so the hints and `. menu` return;
/// `:hints off` and `:hints on` hide and show them all until spyc quits.
pub(super) fn cmd_hints(app: &mut App, args: &str) -> Vec<Effect> {
    match args {
        "" if app.state.hints_off => {
            let lines = vec!["Key hints are off for this run: `:hints on` shows them.".into()];
            app.set_pager(crate::ui::pager::PagerView::new_plain("hints", lines));
            Vec::new()
        }
        "off" => {
            app.state.hints_off = true;
            app.state
                .flash_info("hints: off for this run (`:hints on` shows them)");
            Vec::new()
        }
        "on" => {
            app.state.hints_off = false;
            app.state.flash_info(if app.key_hints().teaches() {
                "hints: on"
            } else {
                "hints: still off, by `[ui] menu_hints = \"off\"` in the config"
            });
            Vec::new()
        }
        "" => {
            let ui = app.state.active_project().config.ui;
            let lines = hints_lines(&app.state.learned, ui);
            app.set_pager(crate::ui::pager::PagerView::new_plain("hints", lines));
            Vec::new()
        }
        "reset" => {
            app.state.hints_off = false;
            app.state.learned.forget();
            app.state
                .flash_info("hints: every count forgotten; the menus name their keys again");
            vec![Effect::SaveLearned(app.state.learned.clone())]
        }
        _ => {
            app.state.flash_error("usage: :hints [on|off|reset]");
            Vec::new()
        }
    }
}

/// `:hints`'s pager: each faded action as its label and the name it is counted
/// under, sorted by label. A name this spyc doesn't know is left out: it has no
/// row in this spyc's menus.
fn hints_lines(learned: &Learned, ui: UiConfig) -> Vec<String> {
    let threshold = ui.menu_hints_fade_after;
    match ui.menu_hints {
        MenuHints::Off => return vec!["Menu hints are off: `[ui] menu_hints = \"off\"`.".into()],
        MenuHints::Always => {
            return vec!["Menu hints never fade: `[ui] menu_hints = \"always\"`.".into()];
        }
        MenuHints::Fade => {}
    }
    let mut rows: Vec<(&str, &str)> = learned
        .faded(threshold)
        .filter_map(|name| Some((label_of(name)?, name)))
        .collect();
    if rows.is_empty() {
        return vec![format!(
            "No menu hint has faded yet. A menu stops naming an action's key once \
             that key has fired it {threshold} times."
        )];
    }
    rows.sort_unstable();
    let width = rows
        .iter()
        .map(|(label, _)| label.chars().count())
        .max()
        .unwrap_or(0);
    let mut lines = vec![
        format!("Faded menu hints: each action below has been fired by its key {threshold} times."),
        "`:hints reset` brings them back.".into(),
        String::new(),
    ];
    lines.extend(
        rows.iter()
            .map(|(label, name)| format!("{label:<width$}  {name}")),
    );
    lines
}

/// The label of the row whose count is kept under `name`: an `Action`'s, or a
/// pager's. `None` for a name this spyc doesn't know.
fn label_of(name: &str) -> Option<&'static str> {
    crate::keymap::action::action_from_name(name)
        .map(|action| action.describe())
        .or_else(|| {
            PagerAction::iter()
                .find(|action| action.name() == name)
                .map(PagerAction::describe)
        })
        .or_else(|| {
            (name == super::pane_history_key::LEARNED_AS).then_some("pane history (Shift-PgUp)")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_lines_name_what_has_faded_by_label_and_name() {
        let mut learned = Learned::default();
        learned.counts.insert("goto_last".into(), 3);
        learned.counts.insert("goto_first".into(), 3);
        learned.counts.insert("toggle_pick".into(), 2);
        learned.counts.insert("a_future_action".into(), 3);
        let lines = hints_lines(&learned, UiConfig::default());
        let rows: Vec<&str> = lines.iter().skip(3).map(String::as_str).collect();
        assert_eq!(
            rows,
            [
                "bottom of column  goto_last",
                "top of column     goto_first"
            ]
        );
    }

    #[test]
    fn hints_lines_say_when_nothing_has_faded() {
        let lines = hints_lines(&Learned::default(), UiConfig::default());
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].starts_with("No menu hint has faded yet"),
            "{lines:?}"
        );
    }
}
