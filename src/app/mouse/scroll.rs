//! Wheel scrolling for a pane whose child ignores mouse reports: translate a
//! wheel tick into the agent's own verified scroll keybinding, escalate a
//! sustained streak to page-wise keys, and drive codex's `^T` transcript
//! overlay. Extracted verbatim from `mouse/mod.rs`.
//!
//! The escalation exists because the agent, not spyc, is the rate limiter: a
//! long scroll sending one cursor-key per tick is slower than the user can
//! flick, so a streak past `ESCALATE_AFTER` switches to page keys.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind};

use super::super::Effect;
use super::route::{
    AgentViewAction, AgentViewInputs, OPEN_AFTER_UP_TICKS, PendingViewIntent, TOGGLE_SETTLE,
    decide_agent_view_action, pending_view_confirmed, scroll_streak_step,
};

/// Two arrows of one direction closer than this are one wheel gesture's.
const WHEEL_ARROW_GAP: Duration = Duration::from_millis(40);

impl super::super::App {
    /// Whether `key`, taken in at `now`, is dropped as one arrow too many of
    /// a wheel's, which leaves about 25 a second. Notes the ones that aren't.
    ///
    /// Only an arrow a wheel can send is: the terminal turns the wheel into
    /// arrows (DEC 1007 alternate scroll) while mouse capture is off, and only
    /// a keyboard repeats a key. A press with capture off may still be a typed
    /// one, which nothing tells from the wheel's.
    pub(in crate::app) fn arrow_is_throttled(&mut self, key: &KeyEvent, now: Instant) -> bool {
        let may_be_the_wheels = matches!(key.code, KeyCode::Up | KeyCode::Down)
            && key.modifiers.is_empty()
            && key.kind == KeyEventKind::Press
            && !crate::mouse_capture_is_on();
        if !may_be_the_wheels {
            self.view.scroll_last = None;
            return false;
        }
        if let Some((prev, direction)) = self.view.scroll_last
            && direction == key.code
            && now.duration_since(prev) < WHEEL_ARROW_GAP
        {
            return true;
        }
        self.view.scroll_last = Some((now, key.code));
        false
    }

    /// The active pane agent's verified scroll keybinding, if it has one.
    pub(super) fn active_pane_wheel_scroll(&self) -> Option<crate::agent::WheelScroll> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        tabs.active_info().agent().wheel_scroll()
    }

    /// A wheel tick over a pane whose child neither speaks mouse nor has a
    /// verified scroll key: show the history **spyc** captured for it, through
    /// `^a v`'s own pager.
    ///
    /// This is claude in its default (inline) TUI mode and any plain child. There
    /// is no third party to delegate to — inside a pane spyc IS the terminal, so
    /// its capture is the only history that exists, and swallowing the tick (the
    /// old answer) reads as "scrolling doesn't work".
    ///
    /// Gated exactly as an agent's own view is: only a sustained scroll UP opens
    /// history, since one stray tick shouldn't swap the pane out from under the
    /// user, and `[mouse] pane_scroll_view = "off"` keeps the old silence. A DOWN
    /// tick has nowhere to go — the live screen already is the bottom.
    ///
    /// Empty scrollback is deliberately NOT checked here:
    /// [`Self::open_pane_scroll_pager`] routes to an agent's transcript when
    /// there is one, and otherwise flashes why the capture is empty — the same
    /// outcome with the reason attached, which is what silence was missing.
    pub(super) fn wheel_into_pane_history(&mut self, delta: i32) -> Vec<Effect> {
        if matches!(
            self.state.active_project().config.mouse.pane_scroll_view,
            crate::config::PaneScrollView::Off
        ) {
            return Vec::new();
        }
        // Already showing (or about to show) this pane's history: the mounted
        // pager claims the wheel itself via `covering_pager`, and re-entering
        // during the snapshot's settle window would respawn a transcript worker
        // per tick.
        if self.view.project().scroll_pager.is_some() || self.runtime.pane_scroll_settle.is_some() {
            return Vec::new();
        }
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return Vec::new();
        };
        let dir: i8 = if delta < 0 { -1 } else { 1 };
        let (streak, _) = scroll_streak_step(
            self.view.pane_scroll_streak,
            tabs.active_index(),
            dir,
            std::time::Instant::now(),
        );
        self.view.pane_scroll_streak = Some(streak);
        if dir >= 0 || streak.ticks < OPEN_AFTER_UP_TICKS {
            return Vec::new();
        }
        self.open_pane_scroll_pager();
        Vec::new()
    }

    /// Translate a wheel tick into the child's own scroll keys.
    ///
    /// Agents with no dedicated, toggleable view (today: agy — its
    /// `transcript_open_marker` is `None`) keep the exact behaviour verified
    /// working: `wheel_scroll()`'s key, repeated `pane_scroll_lines` times, no
    /// screen-scraping at all. An agent that opts into
    /// `transcript_open_marker` (codex) gets the fuller machinery in
    /// `send_agent_view_scroll_keys` — gated auto-open, and escalation to a page
    /// key under a sustained gesture.
    pub(super) fn send_scroll_keys(&mut self, delta: i32) -> Vec<Effect> {
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return Vec::new();
        };
        // Nobody pressed these keys, so none is held for a program to come.
        if tabs.active().would_hold_a_key() {
            return Vec::new();
        }
        let profile = tabs.active_info().agent();
        if let Some(marker) = profile.transcript_open_marker() {
            let dir: i8 = if delta < 0 { -1 } else { 1 };
            return self.send_agent_view_scroll_keys(profile, marker, dir);
        }
        let Some(scroll) = profile.wheel_scroll() else {
            return Vec::new();
        };
        let (code, mods) = if delta < 0 { scroll.up } else { scroll.down };
        let app_cursor = tabs.active().application_cursor();
        // The PANE's own step, not `scroll_lines`. Those are different jobs: the list
        // and pagers want 1 line per wheel event, because a trackpad already emits
        // one event per notional line (owner-confirmed: "the file list speed is
        // great"). But here spyc is driving somebody ELSE's pager by synthesizing
        // arrows, and that pager moves one line per key with no safe way to ask it
        // for a page — so at 1 the wheel couldn't traverse a long history.
        Self::repeat_key_effect(
            code,
            mods,
            self.state
                .active_project()
                .config
                .mouse
                .pane_scroll_lines
                .max(1),
            app_cursor,
        )
    }

    /// The fuller wheel-to-keys machinery for an agent with its OWN toggleable
    /// scrollback view (today: codex's `^T`), gated on `marker` — see
    /// `AgentProfile::transcript_open_marker`.
    ///
    /// First decides whether the view is open by scraping the pane's CURRENT
    /// visible screen (`Pane::visible_lines` — the viewport, not scrollback:
    /// the view is drawn on the visible screen, #230). Cheap enough to run
    /// every tick — a plain substring search over one screen's worth of text —
    /// so no debounce is needed for the scrape itself; only the toggle-send
    /// needs one (see `pane_view_sent`'s doc).
    ///
    /// Opening it takes a sustained scroll UP (`OPEN_AFTER_UP_TICKS`); a
    /// downward gesture never opens it, only scrolls or closes one already open.
    pub(super) fn send_agent_view_scroll_keys(
        &mut self,
        profile: &'static dyn crate::agent::AgentProfile,
        marker: &str,
        dir: i8,
    ) -> Vec<Effect> {
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return Vec::new();
        };
        let tab_index = tabs.active_index();
        // One scrape, reused for both checks below — the view is drawn on the
        // visible screen (#230), so this reads the viewport, not scrollback,
        // and there is no cheaper way to ask "is X still true" than
        // reading the same lines twice.
        let visible = tabs.active().visible_lines();
        let app_cursor = tabs.active().application_cursor();
        let is_open = visible.iter().any(|l| l.contains(marker));
        let at_bottom = is_open && profile.transcript_at_bottom(&visible);
        let pending = self.view.pane_view_sent;
        let toggle_pending = pending.is_some_and(|(sent, _)| sent.elapsed() < TOGGLE_SETTLE);

        let now = std::time::Instant::now();
        // Stepped on every tick, open or closed: while open its elapsed time
        // drives the page-key escalation, and while closed its tick count is what
        // separates a deliberate scroll-up-into-history from one stray tick.
        let (streak, escalate) =
            scroll_streak_step(self.view.pane_scroll_streak, tab_index, dir, now);

        let action = decide_agent_view_action(
            AgentViewInputs {
                is_open,
                toggle_pending,
                escalate,
                at_bottom,
                streak_ticks: streak.ticks,
            },
            self.state.active_project().config.mouse.pane_scroll_view,
            dir,
        );

        // State mutation lives here, once, keyed to the decision — not scattered
        // across the branches that produce it.
        self.view.pane_scroll_streak = Some(streak);
        // Retire the guard only when the screen shows what was actually asked for.
        // Testing `is_open` alone retires a pending CLOSE on the stale marker the
        // guard exists to ride out, which turns one close into one close key per
        // wheel tick — `q` each time, into codex's composer.
        if let Some((_, intent)) = pending
            && pending_view_confirmed(intent, is_open)
        {
            self.view.pane_view_sent = None;
        }

        match action {
            AgentViewAction::Nothing => Vec::new(),
            AgentViewAction::UseSpycHistory => {
                self.open_pane_scroll_pager();
                Vec::new()
            }
            AgentViewAction::Toggle => {
                let Some((code, mods)) = profile.transcript_toggle_key() else {
                    return Vec::new();
                };
                self.view.pane_view_sent = Some((now, PendingViewIntent::Open));
                Self::repeat_key_effect(code, mods, 1, app_cursor)
            }
            // Shares the debounce field with `Toggle`, but records the opposite
            // intent: for the next tick or two the scrape still reads
            // `is_open == true` (codex hasn't redrawn the composer yet), so the
            // guard must survive that stale read or a fast flick past the bottom
            // sends `q` again into what is by then the composer's text input.
            AgentViewAction::Close => {
                let Some((code, mods)) = profile.transcript_close_key() else {
                    return Vec::new();
                };
                self.view.pane_view_sent = Some((now, PendingViewIntent::Close));
                Self::repeat_key_effect(code, mods, 1, app_cursor)
            }
            AgentViewAction::Scroll { fast } => {
                if fast && let Some(f) = profile.fast_wheel_scroll() {
                    let (code, mods) = if dir < 0 { f.up } else { f.down };
                    return Self::repeat_key_effect(code, mods, 1, app_cursor);
                }
                let Some(scroll) = profile.wheel_scroll() else {
                    return Vec::new();
                };
                let (code, mods) = if dir < 0 { scroll.up } else { scroll.down };
                Self::repeat_key_effect(
                    code,
                    mods,
                    self.state
                        .active_project()
                        .config
                        .mouse
                        .pane_scroll_lines
                        .max(1),
                    app_cursor,
                )
            }
        }
    }

    /// Encode `key` and repeat it `n` times as ONE `SendToPane` batch — the
    /// executor writes to the pty once, so a multi-line tick can't interleave
    /// with the child's own output mid-burst.
    ///
    /// `app_cursor` is the target pane's DECCKM state: these are synthesized
    /// presses of the child's OWN scroll binding, so they need the same arrow
    /// form its typed keys get (`Pane::send_key`'s path) or the pager they drive
    /// ignores them.
    fn repeat_key_effect(
        code: crossterm::event::KeyCode,
        mods: crossterm::event::KeyModifiers,
        n: usize,
        app_cursor: bool,
    ) -> Vec<Effect> {
        let per_press =
            crate::pane::input::encode_key(crossterm::event::KeyEvent::new(code, mods), app_cursor);
        if per_press.is_empty() {
            return Vec::new();
        }
        let mut bytes = Vec::with_capacity(per_press.len() * n.max(1));
        for _ in 0..n.max(1) {
            bytes.extend_from_slice(&per_press);
        }
        vec![Effect::SendToPane {
            target: super::super::effect::PaneTarget::Active,
            input: super::super::effect::PaneInput::Bytes(bytes),
            on_ok: None,
            // No per-tick flash, and no early return on a dead pty: either would
            // bury the real exit message under one repeat per wheel line.
            err_prefix: None,
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{App, Effect, PaneInput};
    use crate::pane::jar::test_dir::TestDir;
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use std::time::{Duration, Instant};

    /// The rows the cursor moves in a file list when `count` Downs of `kind`
    /// come `gap` apart, the first as a press, with mouse capture `capture`.
    fn rows_moved(capture: bool, kind: KeyEventKind, count: usize, gap: Duration) -> usize {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.seed_rows(&["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l"]);
            crate::set_mouse_capture_for_test(capture);
            let mut now = app.view.started_at;
            for i in 0..count {
                let kind = if i == 0 { KeyEventKind::Press } else { kind };
                let key = KeyEvent::new_with_kind(KeyCode::Down, KeyModifiers::NONE, kind);
                if !app.arrow_is_throttled(&key, now) {
                    let _ = app.handle_input(Event::Key(key)).unwrap();
                }
                now += gap;
            }
            crate::set_mouse_capture_for_test(false);
            app.state.cur().cursor.index
        })
    }

    /// With capture on the wheel comes as mouse reports, so every arrow is a
    /// typed one: a double tap and a held key each move a row a key (#2253).
    #[test]
    fn typed_arrows_are_never_dropped_with_mouse_capture_on() {
        let (press, repeat) = (KeyEventKind::Press, KeyEventKind::Repeat);
        assert_eq!(rows_moved(true, press, 2, Duration::from_millis(5)), 2);
        assert_eq!(rows_moved(true, press, 10, Duration::from_millis(20)), 10);
        assert_eq!(rows_moved(true, repeat, 10, Duration::from_millis(20)), 10);
    }

    /// Only a keyboard repeats a key, so a repeat is typed whatever the mouse
    /// mode is.
    #[test]
    fn a_repeated_arrow_is_never_dropped_with_mouse_capture_off() {
        let gap = Duration::from_millis(20);
        assert_eq!(rows_moved(false, KeyEventKind::Repeat, 10, gap), 10);
    }

    /// With capture off a wheel comes as arrows (DEC 1007 alternate scroll):
    /// a burst of them 10 ms apart moves a row every 40 ms.
    #[test]
    fn a_wheel_burst_in_alternate_scroll_is_still_throttled() {
        let gap = Duration::from_millis(10);
        assert_eq!(rows_moved(false, KeyEventKind::Press, 9, gap), 3);
    }

    /// Every byte the effects would write to the pty.
    fn bytes(fx: &[Effect]) -> Vec<u8> {
        fx.iter()
            .filter_map(|e| match e {
                Effect::SendToPane {
                    input: PaneInput::Bytes(b),
                    ..
                } => Some(b.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// A pane that looks to spyc like codex with its `^T` transcript open, at
    /// `percent` of it.
    ///
    /// The screen content is what `send_agent_view_scroll_keys` scrapes, so it is
    /// written through the pty and echoed back rather than injected — the marker
    /// and the `100%` footer arrive as codex's own would. `cat` is the child; only
    /// the command string decides which profile answers.
    fn codex_pane_showing_the_transcript(dir: &TestDir, percent: u8) -> App {
        let mut app = App::test_app_in_jars(dir.to_path_buf(), dir);
        app.view.term_size = (120, 24);
        app.state.active_project_mut().config.mouse.pane_scroll_view =
            crate::config::PaneScrollView::Native;
        app.open_landed_tab("cat");
        let tabs = app
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .expect("a pane tab");
        tabs.active_entry_mut().info.command = "codex".to_string();
        tabs.active_mut()
            .send_bytes(
                format!("T R A N S C R I P T\n\u{2500}\u{2500} {percent}% \u{2500}\u{2500}\n")
                    .as_bytes(),
            )
            .expect("write to the pty");
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            tabs.active_mut().drain_output();
            let visible = tabs.active().visible_lines();
            if visible.iter().any(|l| l.contains("T R A N S C R I P T"))
                && visible
                    .iter()
                    .rev()
                    .find(|l| l.contains('\u{2500}'))
                    .is_some_and(|l| l.contains(&format!(" {percent}% ")))
            {
                return app;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the pane never showed the transcript marker and footer");
    }

    /// **One flick past the bottom closes the view once.** The scrape still reads
    /// "open" for a tick or two after the close key lands — codex hasn't redrawn
    /// the composer yet — so without the pending guard riding out that stale read
    /// every remaining tick of the flick sends another `q`, straight into the
    /// composer's text input as literal typing.
    ///
    /// Drives `send_agent_view_scroll_keys` itself. The route-level test of the
    /// same name re-implements this loop, so it stays green when the caller is
    /// wrong; this one doesn't.
    #[test]
    fn one_flick_past_the_bottom_sends_the_close_key_once_through_the_caller() {
        let _lock = crate::mouse_test_lock();
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = codex_pane_showing_the_transcript(&tmp, 100);
            let profile = crate::agent::detect("codex");
            let marker = profile
                .transcript_open_marker()
                .expect("codex marks its transcript");

            // Five downward ticks, the shape of one trackpad flick.
            let closes = (0..5)
                .filter(|_| {
                    let fx = app.send_agent_view_scroll_keys(profile, marker, 1);
                    bytes(&fx).contains(&b'q')
                })
                .count();
            assert_eq!(
                closes, 1,
                "the close key went out {closes}× on one flick — each extra one is a `q` typed into codex's composer"
            );
        });
    }

    /// A downward tick with the view open but NOT at the bottom scrolls it, using
    /// codex's own binding — it must not close on the way down.
    #[test]
    fn a_tick_inside_the_transcript_scrolls_instead_of_closing() {
        let _lock = crate::mouse_test_lock();
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
            app.view.term_size = (120, 24);
            app.state.active_project_mut().config.mouse.pane_scroll_view =
                crate::config::PaneScrollView::Native;
            app.open_landed_tab("cat");
            let tabs = app
                .runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .expect("a pane tab");
            tabs.active_entry_mut().info.command = "codex".to_string();
            // Marker present, no `100%` footer: open, mid-history.
            tabs.active_mut()
                .send_bytes(
                    "T R A N S C R I P T\n\u{2500}\u{2500} 40% \u{2500}\u{2500}\n".as_bytes(),
                )
                .expect("write to the pty");
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                tabs.active_mut().drain_output();
                if tabs
                    .active()
                    .visible_lines()
                    .iter()
                    .any(|l| l.contains("T R A N S C R I P T"))
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }

            let profile = crate::agent::detect("codex");
            let marker = profile.transcript_open_marker().expect("marked");
            let out = bytes(&app.send_agent_view_scroll_keys(profile, marker, 1));
            assert!(!out.is_empty(), "a tick mid-transcript has to do something");
            assert!(
                !out.contains(&b'q'),
                "and it must not be the close key: {out:?}"
            );
        });
    }

    /// The wheel over codex's open transcript moves it the way the wheel goes:
    /// each tick up is codex's own up key, and each tick down its down key.
    #[test]
    fn the_wheel_scrolls_codexs_transcript_the_way_it_turns() {
        use crate::app::mouse::tests::at;
        use crossterm::event::MouseEventKind::{ScrollDown, ScrollUp};
        let _lock = crate::mouse_test_lock();
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = codex_pane_showing_the_transcript(&tmp, 40);
            let step = (app.state.active_project().config.mouse)
                .pane_scroll_lines
                .max(1);
            let layout = app.frame_layout(ratatui::layout::Rect::new(0, 0, 120, 24));
            let pane = layout.pane.expect("premise: a pane is open");
            crate::set_mouse_capture_for_test(true);
            let [up, down] = [ScrollUp, ScrollDown]
                .map(|kind| bytes(&app.handle_mouse(at(kind, pane.x + 2, pane.y + 1))));
            crate::set_mouse_capture_for_test(false);
            assert_eq!(up, b"\x1b[A".repeat(step), "a tick up");
            assert_eq!(down, b"\x1b[B".repeat(step), "a tick down");
        });
    }

    /// With no pane there is nothing to scroll — and nothing to panic on.
    #[test]
    fn a_tick_with_no_pane_does_nothing() {
        let _lock = crate::mouse_test_lock();
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            assert!(app.send_scroll_keys(1).is_empty());
        });
    }
}
