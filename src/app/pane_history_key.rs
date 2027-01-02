//! `Shift-PgUp` in a pane opens its history a page above the end, as `^a v`
//! opens it (#66), unless the program takes the key itself; and the hint that
//! names the key the first time in a run that a pane has the keyboard.
//!
//! The hint fades as menu hints do (`menu_hints.rs`): `:hints off` and
//! `[ui] menu_hints = "off"` hide it, and once the key has opened the history
//! `[ui] menu_hints_fade_after` times it isn't given again, counted in
//! `learned.json` under [`LEARNED_AS`]. Nothing else of it is kept.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::route::{InputKind, InputSink, route_input};
use super::util::is_spyc_meta_when_pane_focused;
use super::{App, Deadline, Effect, RunCtx};

/// The name `Shift-PgUp`'s uses are counted under, toward the hint's fade.
pub(super) const LEARNED_AS: &str = "pane_history_page_up";

/// What the hint says.
pub(super) const HINT: &str = "Shift-PgUp: this pane's history, as ^a v";

/// How long the hint shows.
pub(super) const HINT_FOR: Duration = Duration::from_secs(2);

/// What `Shift-PgUp` keeps between a key and the frames after it.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::app) struct HistoryKey {
    /// Where the hint is in its one showing a run.
    hint: HistoryHint,
    /// The history being opened opens a page above its end, as `Shift-PgUp`
    /// asked. Set as an open starts, taken as its view is mounted.
    pub(in crate::app) pages_up: bool,
}

/// Where the hint is in its one showing a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum HistoryHint {
    /// Not given yet.
    #[default]
    Due,
    /// On the flash line till then.
    Shown(Instant),
    /// Given.
    Done,
}

/// Whether `key` is `Shift-PgUp` pressed or held.
fn is_shift_page_up(key: KeyEvent) -> bool {
    key.code == KeyCode::PageUp
        && key.modifiers == KeyModifiers::SHIFT
        && key.kind != KeyEventKind::Release
}

/// Whether `sink` is what has the keyboard in the pane: its program, or what says
/// that it ended.
const fn is_over_the_pane(sink: InputSink) -> bool {
    matches!(sink, InputSink::BottomPane | InputSink::PaneExitedFlash)
}

impl App {
    /// `Shift-PgUp` with the keyboard in the pane: open its history a page
    /// above the end, unless the program takes the key. `None` when the key is
    /// the program's; else the write a learned count needs, if any.
    pub(super) fn shift_page_up_into_history(&mut self, key: KeyEvent) -> Option<Vec<Effect>> {
        if !is_shift_page_up(key) {
            return None;
        }
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        if tabs.active().takes_its_own_keys() {
            return None;
        }
        // A key held down repeats: the history already on its way isn't
        // asked for again, which would put its snapshot off each time.
        if self.runtime.pane_scroll_settle.is_some() {
            return Some(Vec::new());
        }
        let opens = self.open_pane_history(true);
        let learned = opens.then(|| self.learn(LEARNED_AS)).flatten();
        Some(learned.into_iter().collect())
    }

    /// A key typed right behind `^a v`, while the terminal's last output is
    /// still waited for ([`super::pane_scroll::SCROLL_SETTLE`]): the history
    /// opens at once and takes it, from the list or an ended tab too. `None`
    /// when none is on its way for this tab, or there turns out to be none, and
    /// for a key that is spyc's or goes to `sink` over them.
    pub(super) fn key_behind_the_open(
        &mut self,
        sink: InputSink,
        key: KeyEvent,
    ) -> Option<Vec<Effect>> {
        self.runtime.pane_scroll_settle?;
        let chord = self.state.resolver.is_pending();
        // The router has kept spyc's own keys from the pane already.
        let goes_to_the_list =
            sink == InputSink::Resolver && !is_spyc_meta_when_pane_focused(key, chord, true);
        // `Shift-PgUp` held down repeats, which isn't another page.
        if !(goes_to_the_list || is_over_the_pane(sink))
            || is_shift_page_up(key)
            || !self.open_the_awaited_history()
        {
            return None;
        }
        Some(self.handle_pager_key(key))
    }

    /// Open the history that a paste comes right behind, as
    /// [`Self::key_behind_the_open`] does for a key. Whether it takes the paste.
    pub(super) fn opens_for_a_paste(&mut self, sink: InputSink) -> bool {
        is_over_the_pane(sink) && self.open_the_awaited_history()
    }

    /// Open the history on its way for the tab in view now, without the rest of
    /// the wait. `false` when there is none.
    fn open_the_awaited_history(&mut self) -> bool {
        let Some((_, tab)) = self.runtime.pane_scroll_settle else {
            return false;
        };
        let tabs = self.runtime.project().pane_tabs.as_ref();
        if tabs.map(crate::pane::tabs::PaneTabs::active_index) != Some(tab) {
            return false;
        }
        self.runtime.pane_scroll_settle = None;
        self.mount_terminal_scrollback();
        if self.view.project().scroll_pager.is_none() {
            return false;
        }
        self.settle_history_tail();
        true
    }

    /// Give the hint the first time in a run that a pane has the keyboard and
    /// would take `Shift-PgUp` to its history, and take it back after
    /// [`HINT_FOR`] if nothing has replaced it. Whether the frame changed.
    ///
    /// Modified keys aren't looked at here, as asking would wait for the
    /// pane's engine: the alternate screen and kitty flags are read without.
    pub(in crate::app) fn settle_pane_history_hint(
        &mut self,
        now: Instant,
        ctx: &mut RunCtx,
    ) -> bool {
        match self.view.history_key.hint {
            HistoryHint::Done => false,
            HistoryHint::Shown(until) if now < until => {
                ctx.scheduler.arm(Deadline::PaneHistoryHint, until);
                false
            }
            HistoryHint::Shown(_) => {
                self.view.history_key.hint = HistoryHint::Done;
                ctx.scheduler.disarm(Deadline::PaneHistoryHint);
                let ours = self.state.flash.as_ref().is_some_and(|f| f.text == HINT);
                if ours {
                    self.state.flash = None;
                }
                ours
            }
            HistoryHint::Due => {
                if !self.would_page_into_history() {
                    return false;
                }
                self.state.flash_hint(HINT);
                let until = now + HINT_FOR;
                self.view.history_key.hint = HistoryHint::Shown(until);
                ctx.scheduler.arm(Deadline::PaneHistoryHint, until);
                true
            }
        }
    }

    /// Whether the hint is to be given now: no other message shows, a key typed
    /// now would go to the pane, its program has printed something and leaves
    /// `Shift-PgUp` to spyc, and the hints still name the key.
    fn would_page_into_history(&self) -> bool {
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return false;
        };
        let info = tabs.active_info();
        let key = KeyEvent::new(KeyCode::PageUp, KeyModifiers::SHIFT);
        self.state.flash.is_none()
            && !info.suspended
            && info.last_output_at.is_some()
            && self.names_the_key(LEARNED_AS)
            && route_input(self.route_snapshot(), InputKind::Key(key)) == InputSink::BottomPane
            && !tabs.active().seems_to_take_its_own_keys()
    }
}
