//! Pane scrollback / transcript pager (`^a-v`): snapshot the active pane's
//! terminal scrollback (or an agent's on-disk transcript) into a lower-pane
//! pager, an agy tab's thinking history there too (`^a t`), the vi-style
//! scroll-mode key handler, and the tab-switch stash/restore pair that keeps
//! a scrollback pager attached to its tab. The open / stash / restore /
//! key-handler entry points are `pub` (called from `actions` /
//! `key_dispatch`); `mount_scroll_pager` is internal.

use std::sync::Arc;

use super::pager_stream::{DrainOutcome, PagerStream, PagerStreamMount, RenderCtx};
use super::{App, Effect, PaneTextKind, PaneTextSink, state};
use crate::state::transcript_parts::{MAX_LINES, TranscriptLook, TranscriptPart, newest_first};
use crate::ui::pager::PagerView;

/// What ends the title of `^a t`'s view, which `r`, `T` and `t` tell apart by.
const THINKING_TITLE: &str = " (thinking)";

/// Said at the top of a terminal history that has lost its oldest lines.
const HISTORY_FULL: &str = "[… the terminal keeps at most 10,000 lines: any older ones are gone …]";

/// How long the terminal scrollback snapshot waits for in-flight pty bytes to
/// land before taking it.
///
/// Spent on the event loop (a `Deadline`), never in a sleep: this is reachable
/// from a wheel tick, and `docs/archive/native_scroll_plan.md` rules out
/// blocking the loop from one ("at ~30 ticks/s that's a hang"). The loop drains
/// pane output every iteration anyway, so waiting *on* it is also the more
/// thorough settle — the old sleep only yielded the thread.
pub(super) const SCROLL_SETTLE: std::time::Duration = std::time::Duration::from_millis(30);

/// Inputs to the pure `^a v` scrollback-source decision.
#[derive(Clone, Copy)]
struct ScrollSnapshot {
    /// The agent running in the pane has a `TranscriptSpec`.
    has_transcript: bool,
    /// The transcript is enabled by config (`config_key` / `default_enabled`).
    transcript_enabled: bool,
    /// The pane is on the alternate screen (a full-screen TUI / agent).
    is_alt_screen: bool,
    /// The pane's terminal emulator holds at least one row above the visible
    /// screen. False for an alt-screen app, for a scroll-region app (codex), and
    /// for a pane too young to have scrolled anything off yet.
    has_terminal_capture: bool,
    /// The source the user flipped to with `T` for THIS tab, if any. Already
    /// validated by [`flip_scroll_source`] — the one place that knows what this
    /// pane actually has — so it is honoured as given rather than re-decided.
    pick: Option<ScrollSourcePick>,
}

/// Where `^a v` sources pane scrollback from.
#[derive(Debug, PartialEq, Eq)]
enum ScrollSource {
    /// Read the agent's structured on-disk transcript.
    Transcript,
    /// Snapshot the pane's terminal scrollback buffer.
    Terminal,
    /// A non-agent alt-screen app — nothing to show; flash a hint.
    AltScreenDeadEnd,
}

/// A source the user can flip to with `T`. A strict subset of [`ScrollSource`]:
/// the dead end is a fact about the pane, never a choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollSourcePick {
    Transcript,
    Terminal,
}

/// Pure routing for `^a v` (the `route.rs` / `focus.rs` template).
///
/// A `T` flip wins outright. Otherwise an agent with a transcript uses it when
/// the config says so, and ALSO whenever there is no usable terminal capture to
/// fall back to — the alt screen (claude's full-screen mode, whose history never
/// touches the main buffer) and the young or scroll-region pane are the same
/// situation seen twice, so they take one branch. Inline WITH a capture keeps
/// the config gate: that capture is real, and it holds what a transcript never
/// will, like whatever the shell printed before the agent started. A non-agent
/// alt-screen app dead-ends; everything else snapshots the terminal.
const fn decide_scroll_source(s: ScrollSnapshot) -> ScrollSource {
    match s.pick {
        Some(ScrollSourcePick::Transcript) => return ScrollSource::Transcript,
        Some(ScrollSourcePick::Terminal) => return ScrollSource::Terminal,
        None => {}
    }
    if s.has_transcript && (s.transcript_enabled || s.is_alt_screen || !s.has_terminal_capture) {
        ScrollSource::Transcript
    } else if s.is_alt_screen {
        ScrollSource::AltScreenDeadEnd
    } else {
        ScrollSource::Terminal
    }
}

/// What `T` flips the current scrollback to, or why it can't.
///
/// The single place that decides whether a source is available for this pane, so
/// [`decide_scroll_source`] can honour a pick without re-deriving the same fact —
/// two derivations of one fact is how a flip and its refusal come to disagree.
/// Flips against whatever is on screen NOW, including a previous flip.
const fn flip_scroll_source(s: ScrollSnapshot) -> Result<ScrollSourcePick, &'static str> {
    match decide_scroll_source(s) {
        ScrollSource::Transcript if s.has_terminal_capture => Ok(ScrollSourcePick::Terminal),
        ScrollSource::Transcript => Err("no terminal scrollback captured for this pane"),
        ScrollSource::Terminal | ScrollSource::AltScreenDeadEnd if s.has_transcript => {
            Ok(ScrollSourcePick::Transcript)
        }
        ScrollSource::Terminal | ScrollSource::AltScreenDeadEnd => {
            Err("no agent transcript for this pane")
        }
    }
}

/// What to do with a pending deferred scrollback snapshot this loop pass.
#[derive(Debug, PartialEq, Eq)]
enum ScrollSettle {
    /// Nothing pending — stay disarmed.
    Idle,
    /// The settle window hasn't elapsed; keep the deadline armed at this instant.
    Wait(std::time::Instant),
    /// Take the snapshot now.
    Take,
    /// The tab that asked is no longer active — drop it. The window is real time
    /// the user can act in, and mounting a different pane's history would answer
    /// a question they didn't ask.
    Abandon,
}

/// Pure decision for [`App::settle_pane_scroll`] (the `route.rs` / `focus.rs`
/// template). `active_tab` is `None` when the pane closed under the pending
/// snapshot, which is an abandon for the same reason a tab switch is.
fn decide_scroll_settle(
    pending: Option<(std::time::Instant, usize)>,
    now: std::time::Instant,
    active_tab: Option<usize>,
) -> ScrollSettle {
    let Some((due, tab)) = pending else {
        return ScrollSettle::Idle;
    };
    if now < due {
        return ScrollSettle::Wait(due);
    }
    if active_tab == Some(tab) {
        ScrollSettle::Take
    } else {
        ScrollSettle::Abandon
    }
}

impl App {
    /// Stash the active scrollback pager (if any) onto the
    /// currently-active tab's slot. Tab-switch handlers call this
    /// **before** flipping the active-tab pointer; the companion
    /// `restore_active_tab_scrollback_pager` runs **after** the flip
    /// to surface the destination tab's stashed pager if it has one.
    /// Together: scroll back on tab 1, `^a-n`, the pager visually
    /// disappears (replaced by tab 2's live pty); `^a-p` back to
    /// tab 1, the pager comes back at the same scroll / search /
    /// selection state.
    ///
    /// Only acts on scrollback pagers (`pane_scroll == true`).
    /// Content-bound pagers (Overlay file viewer, TopPane Markdown,
    /// etc.) are App-level and persist across tab switches.
    pub fn stash_scrollback_pager_to_active_tab(&mut self) {
        // The bottom scrollback lives in its own region slot now; the
        // top-region `view.pager` (a `D` doc, etc.) is App-level and persists
        // across tab switches untouched.
        let Some(mut view) = self.view.project_mut().scroll_pager.take() else {
            return;
        };
        if view.drop_held_keys() {
            self.say_left_too_early();
        }
        // If the stashed pager is backed by an in-flight stream, park the
        // stream by id so `drain_pager_stream` doesn't drop it while its pager
        // is off-screen (it id-gates against the *live* pager). Re-installed on
        // restore. Scroll pagers always use `scroll_stream` (never
        // `pager_stream`, which is for overlay grep / git-view). (The stream
        // lives here, not on the `pane::TabEntry`, per the one-way `app → pane`
        // rule.)
        if let Some(id) = view.stream_under()
            && self
                .runtime
                .project()
                .scroll_stream
                .as_ref()
                .is_some_and(|s| s.id() == id)
            && let Some(stream) = self.runtime.project_mut().scroll_stream.take()
        {
            self.runtime
                .project_mut()
                .stashed_pager_streams
                .insert(id, stream);
        }
        if let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() {
            tabs.active_entry_mut().stashed_scrollback_pager = Some(view);
        }
    }

    /// Restore the active tab's stashed scrollback pager into
    /// `self.view.scroll_pager` if one is stashed AND none is currently
    /// displayed. See `stash_scrollback_pager_to_active_tab` for the outgoing
    /// half of the pair. (The top-region `view.pager` is independent — a `D`
    /// doc stays visible across tab switches.)
    pub fn restore_active_tab_scrollback_pager(&mut self) {
        if self.view.project().scroll_pager.is_some() {
            return;
        }
        let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() else {
            return;
        };
        let Some(view) = tabs.active_entry_mut().stashed_scrollback_pager.take() else {
            return;
        };
        // Pull the parked stream (if any) back into the live slot by id so it
        // resumes draining (`tabs` borrow ends at the `take` above). Scroll
        // pagers always use `scroll_stream`.
        if let Some(id) = view.stream_under()
            && let Some(stream) = self.runtime.project_mut().stashed_pager_streams.remove(&id)
        {
            self.runtime.project_mut().scroll_stream = Some(stream);
        }
        self.view.project_mut().scroll_pager = Some(view);
    }

    /// Stream ids still owned by a living tab's stashed scrollback pager — the
    /// ids `prune_orphaned_pager_streams` must keep.
    fn live_stashed_stream_ids(&self) -> std::collections::HashSet<u32> {
        self.runtime
            .project()
            .pane_tabs
            .as_ref()
            .map_or_default(|tabs| {
                tabs.tabs()
                    .iter()
                    .filter_map(|e| {
                        e.stashed_scrollback_pager
                            .as_ref()
                            .and_then(PagerView::stream_under)
                    })
                    .collect()
            })
    }

    /// Drop parked pager streams whose owning tab no longer exists. A scrollback
    /// pager's backing stream is parked in its project's `stashed_pager_streams`
    /// (keyed by id) while its tab is off-screen — see
    /// [`stash_scrollback_pager_to_active_tab`](Self::stash_scrollback_pager_to_active_tab) —
    /// and [`restore_active_tab_scrollback_pager`](Self::restore_active_tab_scrollback_pager)
    /// is the *only* other drain. So a tab dropped while stashed — closed
    /// (`^W x`), restarted (`^a R`), demoted (`:pane-to-task`), or replaced
    /// (`:hooks on!`) — would leak its stream forever. The `pane` layer
    /// can't reach `runtime` (the one-way `app → pane` rule), so the owning side
    /// reclaims here, *after* the tab is gone. Idempotent and path-independent: a
    /// call from any removal site sweeps every now-orphaned stream, so a future
    /// removal path is covered as long as it (or a later call) reaches here.
    pub fn prune_orphaned_pager_streams(&mut self) {
        if self.runtime.project().stashed_pager_streams.is_empty() {
            return; // common case: nothing parked — skip the tab walk
        }
        let live = self.live_stashed_stream_ids();
        retain_live_streams(&mut self.runtime.project_mut().stashed_pager_streams, &live);
    }

    /// Inputs to the `^a v` source decision for the active tab.
    ///
    /// `&mut` because measuring the capture asks the emulator for its scrollback
    /// length, which walks its own offset to find it — and drains pending output
    /// first, so a pane whose bytes are still in flight isn't misread as having
    /// no history.
    fn scroll_snapshot(&mut self) -> Option<ScrollSnapshot> {
        let has_terminal_capture = {
            let pane = self.runtime.project_mut().pane_tabs.as_mut()?.active_mut();
            pane.catch_up();
            pane.with_screen_mut(crate::ui::scrollback::scrollback_len) > 0
        };
        self.scroll_snapshot_with(has_terminal_capture)
    }

    /// Whether `^a v` has a history to open for the active tab, or only says
    /// that there is none. What the terminal captured doesn't change that.
    pub(super) fn pane_has_a_history(&self) -> bool {
        self.scroll_snapshot_with(false)
            .is_some_and(|snap| decide_scroll_source(snap) != ScrollSource::AltScreenDeadEnd)
    }

    fn scroll_snapshot_with(&self, has_terminal_capture: bool) -> Option<ScrollSnapshot> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        let is_alt_screen = tabs.active().is_alternate_screen();
        let spec = tabs.active_info().agent().transcript();
        let transcript_enabled = spec.as_ref().is_some_and(|s| match s.config_key {
            None => s.default_enabled,
            Some(key) => self
                .state
                .active_project()
                .config
                .pane
                .transcript_enabled(key, s.default_enabled),
        });
        // A `T` flip belongs to the tab it was made on — tab ids are stable and
        // never reused, so tab 2's scrollback can't inherit tab 1's choice.
        let pick = self
            .view
            .scroll_source_override
            .as_ref()
            .and_then(|(id, pick)| (*id == tabs.active_info().id).then_some(*pick));
        Some(ScrollSnapshot {
            has_transcript: spec.is_some(),
            transcript_enabled,
            is_alt_screen,
            has_terminal_capture,
            pick,
        })
    }

    /// `T` in a scrollback view: show the same pane's history from the OTHER
    /// source — terminal capture ⇄ agent transcript — and remember the choice
    /// for this tab so `r` (reload) keeps it.
    ///
    /// Inline claude is why this exists. Both sources are legitimate there: the
    /// capture carries what the transcript never sees, including whatever the
    /// shell printed before the agent started, while the transcript carries real
    /// text where the grid has repaint artifacts. So the user picks — and
    /// reaching the transcript no longer means editing
    /// `[pane] claude_transcript_scrollback` and relaunching.
    pub(crate) fn flip_scrollback_source(&mut self) {
        if self.is_thinking_scroll_pager() {
            self.state.flash_info("source flip: ^a v's scrollback only");
            return;
        }
        let Some(snap) = self.scroll_snapshot() else {
            return;
        };
        match flip_scroll_source(snap) {
            Ok(pick) => {
                let Some(id) = self
                    .runtime
                    .project()
                    .pane_tabs
                    .as_ref()
                    .map(|t| t.active_info().id.clone())
                else {
                    return;
                };
                self.view.scroll_source_override = Some((id, pick));
                // Re-opens from the flipped source; its own "scroll: on" flash is
                // then replaced by the more specific one below.
                self.open_pane_scroll_pager();
                self.state.flash_info(match pick {
                    ScrollSourcePick::Transcript => "scrollback: agent transcript",
                    ScrollSourcePick::Terminal => "scrollback: terminal capture",
                });
            }
            Err(why) => self.state.flash_info(why),
        }
    }

    pub fn open_pane_scroll_pager(&mut self) {
        self.open_pane_history(false);
    }

    /// `^a v`'s open, its view a page above the end if `page_up`. Whether there
    /// is a history to show, as far as can be told before it is read.
    pub(super) fn open_pane_history(&mut self, page_up: bool) -> bool {
        self.view.history_key.pages_up = page_up;
        let Some(snap) = self.scroll_snapshot() else {
            return false;
        };
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return false;
        };
        let active_info = tabs.active_info();
        let label = active_info.shown_label();
        let command = active_info.command.clone();
        let cwd = active_info.cwd.clone();
        let codex_home = active_info.codex_home.clone();
        let claude_home = self.active_claude_home_lookup();
        let spawn = active_info.agent_epoch_secs();
        // The session uuid pinned to this pane — the codex rollout claim, or the
        // claude session id lifted from its status hook. The resolver's strongest
        // signal, and the only reliable one when two agent tabs share a cwd (the
        // spawn-time proximity fallback collapses them onto one transcript).
        let session_id = active_info.pinned_session_id().map(str::to_string);

        // Agent-aware scrollback. An agent's `AgentProfile` may carry a
        // `TranscriptSpec` — its structured on-disk transcript, the source of
        // truth whenever the terminal has nothing: codex/agy confine history to a
        // scroll region the emulator can't capture, and claude's full-screen
        // mode renders on the *alternate screen*, so it captures nothing either.
        // `decide_scroll_source` is the pure routing over `scroll_snapshot`; the
        // engaged read + render runs off-thread (the worker below).
        let profile = active_info.agent();
        let spec = profile.transcript();

        match decide_scroll_source(snap) {
            ScrollSource::Transcript => {
                let spec = spec.expect("has_transcript implies a spec");
                // Off-thread: resolve + read + parse + render the transcript on
                // a worker, far too heavy for the keypress path (and `resolve`
                // itself scans + parses every session-index file). An empty / not-found result
                // flashes the miss and closes back to the pane. (The old
                // synchronous terminal-on-miss fallthrough is retired: vestigial
                // for inline agents, absent for a full-screen alt-screen agent.)
                let resolve = spec.resolve;
                let render = spec.render;
                let theme = self.view.theme.clone();
                let miss = spec.none_found(profile.name());
                let title = format!(" {label} (transcript)");
                // Markdown-render width hint, computed on the main thread (the
                // worker has no terminal handle) and captured into the
                // producer; `r` re-runs this after a resize.
                let width = Some(transcript_width(self.view.term_size.0));
                // `t` toggles whether the agent's tool-use / tool-result lines
                // are rendered; the worker re-runs `render` with the current
                // value, so the toggle takes effect on the next mount / reload.
                let show_tool_calls = self.view.transcript_show_tool_calls;
                // The stream goes when its view does, which ends the worker.
                let open = Arc::new(());
                let view = Arc::downgrade(&open);
                self.spawn_pager_stream(
                    PagerStreamMount::LowerPane { title },
                    move |tx| {
                        let claude_home = claude_home.resolve();
                        let query = crate::agent::TranscriptQuery {
                            cwd: &cwd,
                            spawn_epoch_secs: spawn,
                            command: &command,
                            session_id: session_id.as_deref(),
                            codex_home: codex_home.as_deref(),
                            claude_home: claude_home.as_deref(),
                        };
                        // The local zone is read here, on the worker, as the
                        // transcript is.
                        let tz = jiff::tz::TimeZone::system();
                        let Some(path) = resolve(query) else { return };
                        let mut send = |part| {
                            let _ = tx.send(part);
                        };
                        let look = TranscriptLook {
                            theme: &theme,
                            width,
                            show_tool_calls,
                            tz: &tz,
                        };
                        let open = || view.strong_count() > 0;
                        render(&path, &look, &open, &mut send);
                    },
                    |id, rx| {
                        Box::new(TranscriptStream {
                            id,
                            rx,
                            miss,
                            _open: open,
                        })
                    },
                );
                return true;
            }
            ScrollSource::AltScreenDeadEnd => {
                // A non-agent alt-screen app (vim, less, htop, …) does virtual
                // scrolling inside a fixed grid — old content lives in app
                // memory, not the terminal — so spyc has nothing to show.
                self.state
                    .flash_info("scroll: alt-screen app — use its own scrollback / history keys");
                return false;
            }
            ScrollSource::Terminal => {}
        }

        // terminal-scrollback path: not an alt-screen app and no engaged
        // transcript, so snapshot the pane's own scrollback buffer — but not
        // yet. Bytes that reached the OS pipe just before this event may still
        // be in flight on the reader/parser threads, and the snapshot should
        // include the most-recent paint. That settle used to be three inline
        // 10 ms sleeps: 30 ms of dead event loop per invocation, and this is
        // reachable from a WHEEL TICK (`[mouse] pane_scroll_view =
        // "spyc_history"`) — re-paid on the next tick whenever scrollback turns
        // out empty and nothing mounts. So arm a deadline instead and let the
        // loop keep running; its own per-iteration drain does the flushing,
        // and `settle_pane_scroll` snapshots when the window elapses.
        let tabs = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .expect("pane_tabs presence checked above");
        self.runtime.pane_scroll_settle = Some((
            std::time::Instant::now() + SCROLL_SETTLE,
            tabs.active_index(),
        ));
        snap.has_terminal_capture
    }

    /// PRE-recv settle for a deferred terminal scrollback snapshot.
    ///
    /// Takes the shot once `SCROLL_SETTLE` has elapsed, then disarms — and
    /// abandons it if the user switched tabs in the meantime, since the window
    /// is real time they can act in and mounting another pane's history would
    /// answer a question they didn't ask. Returns whether the frame changed.
    pub(crate) fn settle_pane_scroll(
        &mut self,
        now: std::time::Instant,
        ctx: &mut super::RunCtx,
    ) -> bool {
        use super::scheduler::Deadline;
        let active_tab = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .map(crate::pane::tabs::PaneTabs::active_index);
        match decide_scroll_settle(self.runtime.pane_scroll_settle, now, active_tab) {
            ScrollSettle::Idle => {
                ctx.scheduler.disarm(Deadline::PaneScrollSettle);
                false
            }
            ScrollSettle::Wait(due) => {
                ctx.scheduler.arm(Deadline::PaneScrollSettle, due);
                false
            }
            ScrollSettle::Abandon => {
                self.runtime.pane_scroll_settle = None;
                ctx.scheduler.disarm(Deadline::PaneScrollSettle);
                false
            }
            ScrollSettle::Take => {
                self.runtime.pane_scroll_settle = None;
                ctx.scheduler.disarm(Deadline::PaneScrollSettle);
                self.mount_terminal_scrollback();
                true
            }
        }
    }

    /// Snapshot the active pane's terminal scrollback and mount it, or say why it
    /// can't be. The tail of [`Self::open_pane_scroll_pager`]'s terminal branch,
    /// split off so the settle window can elapse on the loop rather than in a
    /// sleep. Callable on its own — that is what the harness drives.
    pub(crate) fn mount_terminal_scrollback(&mut self) {
        let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() else {
            return;
        };
        let label = tabs.active_info().shown_label();
        let profile = tabs.active_info().agent();
        let spec = profile.transcript();
        let active = tabs.active_mut();
        active.catch_up();
        // Empty scrollback ⇒ a fresh/short process. There's nothing above the
        // visible screen to scroll to, so DON'T enter scroll mode — mounting a
        // one-screen pager just traps the user in a view they have to Esc out of
        // (reported on a fresh zsh). Flash the reason and stay live: the visible
        // screen is already on screen, and `yp` yanks it without scroll mode.
        //
        // An agent normally can't arrive here at all — `decide_scroll_source`
        // routes a transcript-bearing pane with no capture to the transcript.
        // What's left is the pane that emptied its own scrollback (`\e[3J`, RIS)
        // inside the settle window, so the hint names `T` rather than claiming
        // the history is gone.
        let scrollback_rows = active.with_screen_mut(crate::ui::scrollback::scrollback_len);
        if scrollback_rows == 0 {
            let hint = if spec.is_some() {
                format!(
                    "no terminal scrollback — `T` shows {}'s transcript instead",
                    profile.name()
                )
            } else {
                "no terminal scrollback captured".to_string()
            };
            self.state.flash_info(hint);
            return;
        }
        let mut lines = active.with_screen_mut(crate::ui::scrollback::lines_from_scrollback);
        let lost = active.with_screen(crate::pane::PaneScreen::has_lost_rows);
        if lost {
            let style = ratatui::style::Style::default().fg(self.view.theme.status_suffix);
            lines.insert(0, ratatui::text::Line::styled(HISTORY_FULL, style));
        }
        self.mount_scroll_pager(format!(" {label} (history)"), lines);
        if lost && let Some(view) = self.view.project_mut().scroll_pager.as_mut() {
            // A copy leaves the word out.
            view.display_only.add_line(0);
        }
    }

    /// Put the history in view at its end now, as the next frame would: for a
    /// key that comes before that frame.
    pub(super) fn settle_history_tail(&mut self) {
        let Some(rect) = self.frame_layout(self.window()).pane else {
            return;
        };
        if let Some(view) = self.view.project_mut().scroll_pager.as_mut()
            && view.pending_scroll_to_bottom.get()
        {
            view.settle_before_a_frame(rect);
        }
    }

    /// Mount a lower-pane scroll/transcript pager from pre-built
    /// lines. Shared by the terminal-scrollback path and the codex
    /// on-disk transcript path. Enters the active pane's scroll mode
    /// (divider cues + key routing flip to the pager) and parks the
    /// view at the bottom on first render.
    fn mount_scroll_pager(&mut self, title: String, lines: Vec<ratatui::text::Line<'static>>) {
        self.install_lower_pane_scroll_view(title, lines, None);
    }

    /// Re-install an already-built `PagerView` into the bottom scrollback slot
    /// (`view.scroll_pager`), preserving its scroll/content, and focus the pane.
    /// Used by the in-pager `v` editor round-trip: a scrollback pager edited in
    /// $EDITOR must return to its OWN slot, not the top `view.pager` that
    /// `set_pager` writes — otherwise the original orphans in `scroll_pager`
    /// while the edited copy lands in the top slot and `q`/Esc can't reach it.
    /// The pane stays in scroll mode across the round-trip (the launch clears
    /// only the slot, not the mode), so this just reseats the view.
    pub(crate) fn restore_scroll_pager_view(&mut self, view: crate::ui::pager::PagerView) {
        self.view.project_mut().scroll_pager = Some(view);
        self.state.active_project_mut().focus = state::Focus::Pane;
        self.view.needs_full_repaint = true;
    }

    /// Whether the scrollback in view is `^a t`'s thinking history.
    pub(crate) fn is_thinking_scroll_pager(&self) -> bool {
        self.view
            .project()
            .scroll_pager
            .as_ref()
            .is_some_and(|v| v.title.ends_with(THINKING_TITLE))
    }

    /// `r` in a scrollback: read its source again (an agent keeps appending).
    pub(crate) fn reload_pane_scroll_pager(&mut self) {
        if self.is_thinking_scroll_pager() {
            self.open_thinking_history();
        } else {
            self.open_pane_scroll_pager();
        }
    }

    /// `^a t`: the active agy tab's thinking history in the lower-pane
    /// scrollback, read and rendered off-thread from its session's transcript.
    pub fn open_thinking_history(&mut self) {
        self.view.history_key.pages_up = false;
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            self.state
                .flash_info("no pane tab — open an agy tab with ^a c first");
            return;
        };
        let active_info = tabs.active_info();
        if active_info.agent().kind() != crate::state::sessions::AgentKind::Agy {
            self.state.flash_info("thinking history: agy tabs only");
            return;
        }
        let label = active_info.shown_label();
        let command = active_info.command.clone();
        let cwd = active_info.cwd.clone();
        let spawn = active_info.agent_epoch_secs();
        let session_id = active_info.pinned_session_id().map(str::to_string);
        let theme = self.view.theme.clone();
        let width = Some(transcript_width(self.view.term_size.0));
        let title = format!(" {label}{THINKING_TITLE}");
        let miss = "agy: no thinking history found for this session".to_string();
        self.spawn_pager_stream(
            PagerStreamMount::LowerPane { title },
            move |tx| {
                let query = crate::agent::TranscriptQuery {
                    cwd: &cwd,
                    spawn_epoch_secs: spawn,
                    command: &command,
                    session_id: session_id.as_deref(),
                    codex_home: None,
                    claude_home: None,
                };
                // The local zone is read here, on the worker, as the rest is.
                let tz = jiff::tz::TimeZone::system();
                let doc = crate::state::agy_transcript::resolve_active_jsonl(query).map_or_default(
                    |path| {
                        crate::state::agy_transcript::render_thinking_history(
                            &path, &theme, width, &tz,
                        )
                    },
                );
                for part in newest_first(doc) {
                    let _ = tx.send(part);
                }
            },
            |id, rx| {
                Box::new(TranscriptStream {
                    id,
                    rx,
                    miss,
                    _open: Arc::default(),
                })
            },
        );
    }

    /// `t` in an agent-transcript scrollback: flip whether the agent's
    /// tool-use / tool-result lines render, then re-spawn so the change
    /// shows (the worker re-runs `render` with the new flag). A no-op with
    /// a hint on a plain terminal scrollback — there are no tool calls there.
    pub(crate) fn toggle_scrollback_tool_calls(&mut self) {
        if self.is_thinking_scroll_pager() {
            self.state.flash_info("tool calls: ^a v's transcript only");
            return;
        }
        let has_transcript = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .is_some_and(|tabs| tabs.active_info().agent().transcript().is_some());
        if !has_transcript {
            self.state
                .flash_info("tool calls: only in an agent transcript view");
            return;
        }
        self.view.transcript_show_tool_calls = !self.view.transcript_show_tool_calls;
        self.open_pane_scroll_pager();
        let shown = if self.view.transcript_show_tool_calls {
            "shown"
        } else {
            "hidden"
        };
        self.state.flash_info(format!("tool calls: {shown}"));
    }

    /// Build + install a bottom-pane scrollback `PagerView` with the shared
    /// LowerPane flags (gutter off so content doesn't jump horizontally, wrap
    /// on so long lines aren't clipped, excluded from buffer history, parked at
    /// the bottom on first render), enter the pty's scroll mode, focus the pane,
    /// and flash. Shared by the static `mount_scroll_pager` and the streaming
    /// `pager_stream::mount_stream_pager` LowerPane arm (`stream_id` set → the
    /// view is a live stream). The two used to set this flag block independently.
    pub(crate) fn install_lower_pane_scroll_view(
        &mut self,
        title: String,
        lines: Vec<ratatui::text::Line<'static>>,
        stream_id: Option<u32>,
    ) {
        if let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() {
            tabs.active_mut().enter_scroll_mode();
        }
        let mut view = crate::ui::pager::PagerView::new_styled(title, lines);
        view.mount = crate::ui::pager::Mount::LowerPane;
        view.pane_scroll = true;
        let pager_config = &self.state.active_project().config.pager;
        view.tab_width = pager_config.tab_width;
        // `[pager] scrollback_line_numbers` (default off); `l` toggles.
        view.show_line_numbers = pager_config.scrollback_line_numbers;
        // `c`'s last choice, so a reload doesn't bring hidden times back.
        view.show_times = self.view.transcript_show_times;
        view.no_history = true;
        view.wrap = true;
        // `s` writes the history to a file, as scroll mode's `s` does.
        view.saveable = true;
        view.pending_scroll_to_bottom.set(true);
        view.page_up_once_settled = std::mem::take(&mut self.view.history_key.pages_up);
        if let Some(id) = stream_id {
            view.stream_id = Some(id);
            view.streaming = true;
        }
        // The key hint goes in the scrollback's own footer, where its keys'
        // answers show; the first key there replaces it.
        view.flash = Some("scroll: on (/, n/N, :N, V, y, Esc exit)".to_string());
        // The bottom-region scrollback slot — coexists with a top-region
        // `view.pager` (`D`) rather than evicting it.
        self.view.project_mut().scroll_pager = Some(view);
        self.state.active_project_mut().focus = state::Focus::Pane;
        self.view.needs_full_repaint = true;
    }

    pub fn handle_pane_scroll_key(&mut self, key: crossterm::event::KeyEvent) -> Vec<Effect> {
        use crossterm::event::{KeyCode, KeyModifiers};
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        // Handle pending `g` prefix: gg = scroll top, gf/gF = goto file.
        if self.view.scroll_pending_g {
            self.view.scroll_pending_g = false;
            return match key.code {
                KeyCode::Char('g') => {
                    self.runtime
                        .project_mut()
                        .pane_tabs
                        .as_mut()
                        .expect("pane_tabs presence checked by key routing")
                        .active_mut()
                        .scroll_to_top();
                    Vec::new()
                }
                // gf/gF while scrolling a pane — same path as the file-list
                // action: emit a `ReadPaneText`/`GotoFile` effect so the
                // pickable read + navigation run in `run_effects` (PR 5b).
                KeyCode::Char('f') => vec![Effect::ReadPaneText {
                    kind: PaneTextKind::Pickable(200),
                    then: PaneTextSink::GotoFile {
                        open_at_line: false,
                    },
                }],
                KeyCode::Char('F') => vec![Effect::ReadPaneText {
                    kind: PaneTextKind::Pickable(200),
                    then: PaneTextSink::GotoFile { open_at_line: true },
                }],
                _ => Vec::new(), // Unknown g-sequence, ignore
            };
        }

        // NB: `r` (reload a transcript scrollback) is handled in
        // `handle_pager_motion` (motion.rs), which owns the stream-backed
        // `scroll_pager`. This handler only runs for the raw terminal scroll mode
        // (`InputSink::PaneScroll`), where a stream pager never lives in
        // `view.pager` (those are Modal / Scrollback → routed to PagerKey), so
        // the `view.pager.stream_id` check here was always false (dead). `r`
        // falls through to the no-op below.

        let pane = self
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .expect("pane_tabs presence checked by key routing")
            .active_mut();
        match key.code {
            KeyCode::Char('k') | KeyCode::Up => pane.scroll_up(1),
            KeyCode::Char('j') | KeyCode::Down => pane.scroll_down_or_exit(1),
            KeyCode::PageUp | KeyCode::Char('b') if ctrl => pane.scroll_up(20),
            KeyCode::Char('u') if ctrl => pane.scroll_up(10),
            KeyCode::PageDown | KeyCode::Char('f') if ctrl => pane.scroll_down_or_exit(20),
            KeyCode::Char('d') if ctrl => pane.scroll_down_or_exit(10),
            KeyCode::Char('g') => {
                self.view.scroll_pending_g = true;
            }
            KeyCode::Char('G') => pane.scroll_to_bottom(),
            KeyCode::Char('s') => {
                let result = pane.save_to_file();
                self.state.flash_saved_file(result);
            }
            KeyCode::Esc | KeyCode::Char('q') => {
                pane.exit_scroll_mode();
                self.state.flash_info("scroll: off");
            }
            _ => {}
        }
        Vec::new()
    }
}

/// The width a transcript view on a `term_w`-column terminal wraps its prose
/// at: the full-width lower pane, less the block's two border columns and the
/// time gutter. Line numbers, off by default here, narrow it further. The
/// gutter is left whether or not `c` shows the times, so showing them again
/// never pushes a line onto a second row.
fn transcript_width(term_w: u16) -> usize {
    usize::from(term_w)
        .saturating_sub(2)
        .saturating_sub(crate::ui::pager::TIME_GUTTER_COLS)
}

/// Evict parked streams whose id isn't in `live` (their owning tab is gone).
/// Split from the `pane_tabs` walk in
/// [`App::prune_orphaned_pager_streams`] so the keep/drop policy is unit-testable
/// without spawning a pane.
fn retain_live_streams(
    parked: &mut std::collections::HashMap<u32, Box<dyn PagerStream>>,
    live: &std::collections::HashSet<u32>,
) {
    parked.retain(|id, _| live.contains(id));
}

/// A [`PagerStream`] backing an agent-transcript scrollback view. The worker
/// resolves + reads + renders the on-disk transcript off-thread and sends the
/// rendered lines in parts, the newest first; this drain installs that one and
/// puts the others above it (or, on an empty / not-found result, flashes `miss`
/// and closes back to the pane). Not retained past the last part.
struct TranscriptStream {
    id: u32,
    rx: std::sync::mpsc::Receiver<TranscriptPart>,
    /// Flashed when the transcript resolves to nothing (no session on disk yet,
    /// or a parse that yielded no renderable turns).
    miss: String,
    /// Held for the worker to see: it stops reading once this is dropped.
    _open: Arc<()>,
}

#[cfg(test)]
impl App {
    /// Mount `^a v`'s view with a worker's end in the test's hands, so that a
    /// part lands just when the test sends it.
    pub(super) fn hand_fed_transcript(&mut self) -> std::sync::mpsc::Sender<TranscriptPart> {
        let id = self.runtime.next_stream_id;
        self.runtime.next_stream_id += 1;
        let title = " claude (transcript)".to_owned();
        self.mount_stream_pager(PagerStreamMount::LowerPane { title }, id);
        let (tx, rx) = std::sync::mpsc::channel();
        self.runtime.project_mut().scroll_stream = Some(Box::new(TranscriptStream {
            id,
            rx,
            miss: "no transcript".to_owned(),
            _open: Arc::default(),
        }));
        tx
    }
}

impl PagerStream for TranscriptStream {
    fn id(&self) -> u32 {
        self.id
    }

    fn drain(&mut self, view: &mut PagerView, _ctx: &RenderCtx) -> DrainOutcome {
        use std::sync::mpsc::TryRecvError;
        let mut outcome = DrainOutcome::Idle;
        loop {
            match self.rx.try_recv() {
                Ok(part) if part.doc.is_empty() && part.above != Some(0) => {
                    view.say_nothing_yet();
                }
                Ok(part) if !view.lines.is_empty() => {
                    let doc = part.doc;
                    view.prepend(doc.lines, doc.display_only, doc.mermaid_blocks);
                    view.set_more_above(part.above != Some(0));
                }
                Ok(part) if !part.doc.is_empty() => {
                    // The line numbers' gutter is as wide as all of it needs,
                    // or as the most it can hold.
                    let above = part.above.unwrap_or(MAX_LINES);
                    view.line_count_hint = Some(above + part.doc.lines.len());
                    view.holds_hidden = crate::ui::hidden::any_marked(&part.doc.lines);
                    view.lines = part.doc.lines.into();
                    // The lines are the rendered view (there's no source to toggle
                    // to), so `i` and `o` read the diagram ranges against them.
                    view.mermaid_blocks = part.doc.mermaid_blocks;
                    // A copy leaves the times and date lines out.
                    view.display_only = part.doc.display_only;
                    view.markdown_rendered = true;
                    view.streaming = false;
                    view.unsay_nothing_yet();
                    // Re-arm park-at-bottom: the mount-time flag already fired on
                    // the empty pager (content arrives async), so without this the
                    // view stays at the top instead of the newest turn.
                    view.show_the_newest();
                    view.set_more_above(part.above != Some(0));
                }
                Err(TryRecvError::Empty) => return outcome,
                // The worker died between two parts: what came is all there is.
                Err(TryRecvError::Disconnected) if !view.lines.is_empty() => {
                    view.set_more_above(false);
                }
                // Resolved to nothing, or the worker died before sending: flash the
                // miss and close. (The pager was already mounted in scroll mode;
                // `close_stream_pager` exits it.)
                Ok(_) | Err(TryRecvError::Disconnected) => {
                    return DrainOutcome::CloseInfo(self.miss.clone());
                }
            }
            if !view.more_above {
                return DrainOutcome::Finished;
            }
            outcome = DrainOutcome::Changed;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::{
        App, DrainOutcome, PagerStream, PagerView, RenderCtx, ScrollSnapshot, ScrollSource,
        ScrollSourcePick, decide_scroll_source, flip_scroll_source, retain_live_streams,
    };

    /// Inert [`PagerStream`] for the leak tests — only its id matters; it's
    /// never actually drained here.
    struct FakeStream(u32);
    impl PagerStream for FakeStream {
        fn id(&self) -> u32 {
            self.0
        }
        fn drain(&mut self, _view: &mut PagerView, _ctx: &RenderCtx) -> DrainOutcome {
            DrainOutcome::Idle
        }
    }

    fn parked(ids: &[u32]) -> HashMap<u32, Box<dyn PagerStream>> {
        ids.iter()
            .map(|&id| (id, Box::new(FakeStream(id)) as Box<dyn PagerStream>))
            .collect()
    }

    /// The keep/drop policy: only streams whose id a living tab still references
    /// survive; an id with no living tab (closed / demoted / replaced) is evicted.
    #[test]
    fn retain_live_streams_drops_only_unreferenced() {
        let mut map = parked(&[7, 8]);
        let live: HashSet<u32> = std::iter::once(8).collect();
        retain_live_streams(&mut map, &live);
        assert!(!map.contains_key(&7), "orphaned stream 7 should be dropped");
        assert!(map.contains_key(&8), "referenced stream 8 must survive");
        assert_eq!(map.len(), 1);
    }

    /// With no tabs left (last tab closed / only tab demoted), every parked
    /// stream is orphaned — the integration that closes the leak.
    #[test]
    fn prune_empties_parked_streams_when_no_tabs() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.runtime.project_mut().stashed_pager_streams = parked(&[1, 2]);
            assert!(app.runtime.project().pane_tabs.is_none());
            app.prune_orphaned_pager_streams();
            assert!(
                app.runtime.project().stashed_pager_streams.is_empty(),
                "no tabs ⇒ all parked streams orphaned"
            );
        });
    }

    /// Everything off: a plain inline child, nothing captured, no flip. Tests
    /// name only the fields they're about (`..BARE`), so a new field can't
    /// silently change what an old case was asserting.
    const BARE: ScrollSnapshot = ScrollSnapshot {
        has_transcript: false,
        transcript_enabled: false,
        is_alt_screen: false,
        has_terminal_capture: false,
        pick: None,
    };

    /// A full-screen (alt-screen) agent with a transcript engages it REGARDLESS
    /// of the config gate — there's no terminal capture to fall back to.
    #[test]
    fn alt_screen_agent_engages_transcript_even_when_config_disabled() {
        for enabled in [false, true] {
            assert_eq!(
                decide_scroll_source(ScrollSnapshot {
                    has_transcript: true,
                    transcript_enabled: enabled,
                    is_alt_screen: true,
                    ..BARE
                }),
                ScrollSource::Transcript,
                "transcript_enabled={enabled}"
            );
        }
    }

    /// **The headline.** An inline agent with an empty capture is in the same
    /// situation as an alt-screen one — nothing else to show — so it takes the
    /// same branch, config gate or not. Before this, `^a v` on inline claude
    /// flashed a hint naming a config key and showed nothing at all.
    #[test]
    fn an_inline_agent_with_nothing_captured_uses_its_transcript() {
        assert_eq!(
            decide_scroll_source(ScrollSnapshot {
                has_transcript: true,
                transcript_enabled: false,
                has_terminal_capture: false,
                ..BARE
            }),
            ScrollSource::Transcript
        );
    }

    /// Inline WITH a capture: the gate still decides. That capture is real, and
    /// it holds what the transcript never will — the shell output from before the
    /// agent started — so it isn't silently replaced.
    #[test]
    fn inline_transcript_stays_config_gated_while_a_capture_exists() {
        assert_eq!(
            decide_scroll_source(ScrollSnapshot {
                has_transcript: true,
                transcript_enabled: true,
                has_terminal_capture: true,
                ..BARE
            }),
            ScrollSource::Transcript
        );
        assert_eq!(
            decide_scroll_source(ScrollSnapshot {
                has_transcript: true,
                transcript_enabled: false,
                has_terminal_capture: true,
                ..BARE
            }),
            ScrollSource::Terminal
        );
    }

    /// A non-agent app (no transcript spec) on the alt screen dead-ends;
    /// otherwise the terminal capture.
    #[test]
    fn non_agent_routes_by_alt_screen() {
        assert_eq!(
            decide_scroll_source(ScrollSnapshot {
                is_alt_screen: true,
                ..BARE
            }),
            ScrollSource::AltScreenDeadEnd
        );
        assert_eq!(decide_scroll_source(BARE), ScrollSource::Terminal);
    }

    /// A `T` flip beats the automatic choice in both directions — including
    /// asking for the capture on an alt-screen agent, which is the one case the
    /// automatic ladder will never pick on its own.
    #[test]
    fn a_flip_wins_over_the_automatic_choice() {
        assert_eq!(
            decide_scroll_source(ScrollSnapshot {
                has_transcript: true,
                is_alt_screen: true,
                has_terminal_capture: true,
                pick: Some(ScrollSourcePick::Terminal),
                ..BARE
            }),
            ScrollSource::Terminal
        );
        assert_eq!(
            decide_scroll_source(ScrollSnapshot {
                has_transcript: true,
                has_terminal_capture: true,
                pick: Some(ScrollSourcePick::Transcript),
                ..BARE
            }),
            ScrollSource::Transcript
        );
    }

    /// What `T` offers, and what it refuses. A refusal has to name the missing
    /// source: silently doing nothing is what sent a user hunting for a config
    /// key in the first place.
    #[test]
    fn flip_offers_the_other_source_or_says_why() {
        // Inline agent, gate off, capture present → showing the terminal, so flip up.
        let inline_agent = ScrollSnapshot {
            has_transcript: true,
            has_terminal_capture: true,
            ..BARE
        };
        assert_eq!(
            flip_scroll_source(inline_agent),
            Ok(ScrollSourcePick::Transcript)
        );
        // And back again: flipping twice returns to where it started.
        assert_eq!(
            flip_scroll_source(ScrollSnapshot {
                pick: Some(ScrollSourcePick::Transcript),
                ..inline_agent
            }),
            Ok(ScrollSourcePick::Terminal)
        );
        // Alt-screen agent: showing its transcript, and there is no capture to
        // offer instead.
        assert_eq!(
            flip_scroll_source(ScrollSnapshot {
                has_transcript: true,
                is_alt_screen: true,
                ..BARE
            }),
            Err("no terminal scrollback captured for this pane")
        );
        // A plain child has no transcript to offer, on either screen.
        for alt in [false, true] {
            assert_eq!(
                flip_scroll_source(ScrollSnapshot {
                    is_alt_screen: alt,
                    has_terminal_capture: !alt,
                    ..BARE
                }),
                Err("no agent transcript for this pane"),
                "is_alt_screen={alt}"
            );
        }
    }

    #[test]
    fn open_thinking_history_without_pane_tabs_flashes_hint() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.open_thinking_history();
            assert!(app.view.project().scroll_pager.is_none());
            assert!(
                app.state
                    .flash
                    .as_ref()
                    .is_some_and(|f| f.text.contains("no pane tab")),
                "expected no-pane hint, got {:?}",
                app.state.flash
            );
        });
    }
}

#[cfg(test)]
mod settle_tests {
    use super::{ScrollSettle, decide_scroll_settle};
    use std::time::{Duration, Instant};

    /// The window is real time the user can act in, so the decision has to hold
    /// the tab that asked — not just an instant.
    #[test]
    fn a_snapshot_waits_then_fires_for_the_tab_that_asked() {
        let now = Instant::now();
        let due = now + Duration::from_millis(30);

        assert_eq!(decide_scroll_settle(None, now, Some(0)), ScrollSettle::Idle);
        assert_eq!(
            decide_scroll_settle(Some((due, 0)), now, Some(0)),
            ScrollSettle::Wait(due),
            "before the window elapses, keep waiting on the loop"
        );
        assert_eq!(
            decide_scroll_settle(Some((due, 0)), due, Some(0)),
            ScrollSettle::Take
        );
    }

    /// Switching tabs — or closing the pane — inside the settle window drops the
    /// snapshot. Mounting tab 0's history into tab 1 would answer a question the
    /// user didn't ask, and they had 30 ms of real time in which to move.
    #[test]
    fn moving_away_inside_the_window_abandons_the_snapshot() {
        let now = Instant::now();
        let due = now + Duration::from_millis(30);
        for active in [Some(1), None] {
            assert_eq!(
                decide_scroll_settle(Some((due, 0)), due, active),
                ScrollSettle::Abandon,
                "active tab {active:?}"
            );
        }
    }
}

#[cfg(test)]
mod transcript_yank_tests {
    use super::{DrainOutcome, PagerStream, PagerView, RenderCtx, TranscriptStream, newest_first};

    /// A transcript's scrollback, as `^a v` shows it: a prompt late on one
    /// day and a reply early on the next, each with its time, and a date line
    /// above each.
    fn transcript_view() -> PagerView {
        let at = |at: &str, record: serde_json::Value| {
            let mut record = record;
            record["timestamp"] = at.into();
            format!("{record}\n")
        };
        let jsonl = [
            at(
                "2026-12-18T23:59:00Z",
                serde_json::json!({"type": "user", "message": {"role": "user", "content": "first prompt"}}),
            ),
            at(
                "2026-12-19T00:01:00Z",
                serde_json::json!({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "a reply"}]}}),
            ),
        ]
        .concat();
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), jsonl).unwrap();
        let theme = crate::ui::theme::Theme::default();
        let doc = crate::state::claude_transcript::render_transcript_doc(
            file.path(),
            &theme,
            Some(80),
            true,
            &jiff::tz::TimeZone::UTC,
        );
        let (tx, rx) = std::sync::mpsc::channel();
        for part in newest_first(doc) {
            tx.send(part).unwrap();
        }
        let mut stream = TranscriptStream {
            id: 1,
            rx,
            miss: String::new(),
            _open: std::sync::Arc::default(),
        };
        let mut view = PagerView::new_plain("transcript", Vec::<String>::new());
        let ctx = RenderCtx {
            theme,
            full_width: true,
            cols: 80,
            outline: crate::ui::pager::panel::Look::default(),
            tab_width: 8,
            intraline: crate::config::Intraline::default(),
            dragging: false,
        };
        assert!(matches!(
            stream.drain(&mut view, &ctx),
            DrainOutcome::Finished
        ));
        let shown: Vec<String> = view
            .lines
            .iter()
            .enumerate()
            .map(|(i, line)| format!("{:5} {line}", view.display_only.time(i).unwrap_or("")))
            .collect();
        assert_eq!(
            shown,
            [
                "      ── Fri 2026-12-18 ──",
                "      ",
                "23:59 ❯ first prompt",
                "      ",
                "      ── Sat 2026-12-19 ──",
                "      ",
                "00:01 a reply",
            ],
            "the view shows the times and date lines"
        );
        view
    }

    /// The times and date lines are display only, like line numbers: a line
    /// yank across a date line copies what the user and agent wrote.
    #[test]
    fn a_line_yank_leaves_out_the_times_and_date_lines() {
        let mut view = transcript_view();
        view.enter_visual();
        view.visual_move(10, 50);
        let (text, ..) = view.visual_yank_text(false).expect("a selection");
        assert_eq!(text, "❯ first prompt\n\na reply");
    }

    /// A block yank wide enough to take in the times leaves them out too.
    #[test]
    fn a_block_yank_leaves_out_the_times_and_date_lines() {
        let mut view = transcript_view();
        view.enter_visual_block();
        view.visual_move(10, 50);
        view.visual_col_move(30);
        let (text, ..) = view.visual_yank_text(false).expect("a selection");
        assert_eq!(text, "❯ first prompt\n\na reply");
    }

    /// The whole-view yanks, `y` and `Y`, leave them out as well.
    #[test]
    fn a_whole_view_yank_leaves_out_the_times_and_date_lines() {
        let view = transcript_view();
        assert_eq!(view.source_yank_text(false), "❯ first prompt\n\na reply");
        assert_eq!(view.visible_yank_text(false), "❯ first prompt\n\na reply");
    }
}

/// A transcript as the scrollback draws it, and as a copy and a search see
/// it, with each message's time against the same transcript with none.
#[cfg(test)]
mod transcript_layout_tests {
    use super::{DrainOutcome, PagerStream, PagerView, RenderCtx, TranscriptStream, newest_first};

    fn prompt(text: &str) -> serde_json::Value {
        serde_json::json!({"type": "user", "message": {"role": "user", "content": text}})
    }

    fn reply(text: &str) -> serde_json::Value {
        serde_json::json!({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}})
    }

    fn tool(description: &str) -> serde_json::Value {
        serde_json::json!({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "tool_use", "name": "Bash", "input": {"description": description}}]}})
    }

    /// `^a v`'s view of a Claude transcript of `records` at `width` columns,
    /// tabs 4 wide. When `timed`, record `i` was written at 09:0`i`, so each
    /// shows its time; otherwise none carries one.
    fn view_of(records: &[serde_json::Value], timed: bool, width: u16) -> PagerView {
        view_hinted(records, timed, Some(usize::from(width)))
    }

    /// [`view_of`], its prose wrapped at `hint` columns.
    fn view_hinted(records: &[serde_json::Value], timed: bool, hint: Option<usize>) -> PagerView {
        let mut jsonl = String::new();
        for (i, record) in records.iter().enumerate() {
            let mut record = record.clone();
            if timed {
                record["timestamp"] = format!("2026-12-18T09:{i:02}:00Z").into();
            }
            jsonl.push_str(&record.to_string());
            jsonl.push('\n');
        }
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), jsonl).unwrap();
        let theme = crate::ui::theme::Theme::default();
        let doc = crate::state::claude_transcript::render_transcript_doc(
            file.path(),
            &theme,
            hint,
            true,
            &jiff::tz::TimeZone::UTC,
        );
        let (tx, rx) = std::sync::mpsc::channel();
        for part in newest_first(doc) {
            tx.send(part).unwrap();
        }
        let mut stream = TranscriptStream {
            id: 1,
            rx,
            miss: String::new(),
            _open: std::sync::Arc::default(),
        };
        let mut view = PagerView::new_plain("transcript", Vec::<String>::new());
        view.mount = crate::ui::pager::Mount::LowerPane;
        view.wrap = true;
        view.tab_width = 4;
        view.show_line_numbers = false;
        let ctx = RenderCtx {
            theme,
            full_width: true,
            cols: 80,
            outline: crate::ui::pager::panel::Look::default(),
            tab_width: 4,
            intraline: crate::config::Intraline::default(),
            dragging: false,
        };
        assert!(matches!(
            stream.drain(&mut view, &ctx),
            DrainOutcome::Finished
        ));
        view
    }

    /// The rows `view` draws in a `width` by 30 lower pane, trailing blanks
    /// trimmed.
    fn screen(view: &PagerView, width: u16) -> Vec<String> {
        let buf = draw(view, width);
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf.cell((x, y)).map_or(" ", |c| c.symbol()))
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    /// The cells `view` draws in a `width` by 30 lower pane.
    fn draw(view: &PagerView, width: u16) -> ratatui::buffer::Buffer {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 30)).unwrap();
        let theme = crate::ui::theme::Theme::default();
        terminal
            .draw(|f| {
                crate::ui::pager::render(
                    f,
                    ratatui::layout::Rect::new(0, 0, width, 30),
                    view,
                    &theme,
                );
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    /// The screen row showing `time`, which must show it whole.
    fn row_with_time<'a>(rows: &'a [String], time: &str) -> &'a str {
        rows.iter()
            .find(|row| row.contains(time))
            .unwrap_or_else(|| panic!("no row shows {time} whole: {rows:#?}"))
    }

    /// A prompt, a tool call's label and a code line, each about the width:
    /// a copy of the whole view, and a `V` over it, take what the same
    /// transcript with no times gives, each line whole.
    #[test]
    fn a_copy_of_a_timed_transcript_is_the_copy_of_it_untimed() {
        let records = [
            prompt("please check src/ui/pager/selection.rs ok and then the wrap"),
            tool("Find where the pager wraps the long rows"),
            reply("```\nlet value = compute(alpha, beta, gamma);\n```"),
        ];
        let copies = |timed: bool| {
            let mut view = view_of(&records, timed, 40);
            let whole = view.visible_yank_text(false);
            view.enter_visual();
            view.visual_move(1000, 30);
            let (visual, ..) = view.visual_yank_text(false).expect("a selection");
            (whole, visual)
        };
        let (timed, untimed) = (copies(true), copies(false));
        assert!(
            timed
                .0
                .contains("❯ please check src/ui/pager/selection.rs ok and then the wrap"),
            "{timed:#?}"
        );
        assert_eq!(timed, untimed);
    }

    /// `/` finds a phrase on a timed prompt about the width, as it does on the
    /// same prompt with no time.
    #[test]
    fn a_search_finds_a_phrase_on_a_timed_line() {
        let records = [prompt("please check src/ui/pager/selection.rs ok")];
        for timed in [false, true] {
            let mut view = view_of(&records, timed, 40);
            view.begin_search();
            for c in "check src/ui".chars() {
                view.search_push_char(c);
            }
            assert!(view.commit_search(20), "timed: {timed}");
        }
    }

    /// A CJK prompt wider than the view shows its time on the row its text
    /// starts on, not on a row of its own above it.
    #[test]
    fn a_cjk_prompt_shows_its_time_beside_its_text() {
        let view = view_of(&[prompt(&"漢".repeat(30))], true, 40);
        let rows = screen(&view, 40);
        let row = row_with_time(&rows, "09:00");
        assert!(row.contains("❯") && row.contains('漢'), "{rows:#?}");
    }

    /// A code line indented by a tab, which draws 4 columns wide, keeps its
    /// time whole and beside its text.
    #[test]
    fn a_tab_indented_code_line_keeps_its_time_beside_it() {
        let view = view_of(
            &[reply("```\n\tlet value = compute(alpha, bb);\n```")],
            true,
            40,
        );
        let rows = screen(&view, 40);
        let row = row_with_time(&rows, "09:00");
        assert!(row.contains("let value"), "{rows:#?}");
    }

    /// With line numbers on, a prompt that fits the width shows its time
    /// whole on its first row, with its line number.
    #[test]
    fn with_line_numbers_on_the_time_stays_whole_beside_its_number() {
        let mut view = view_of(&[prompt(&"x".repeat(30))], true, 40);
        view.show_line_numbers = true;
        let rows = screen(&view, 40);
        let row = row_with_time(&rows, "09:00");
        assert!(row.contains("❯ xxx") && row.contains('3'), "{rows:#?}");
    }

    /// The time shows in a muted gutter left of the text, on a message's
    /// first row only: its other rows, and the date line, show blanks there.
    #[test]
    fn the_time_shows_in_a_gutter_beside_a_messages_first_row() {
        let view = view_of(&[prompt(&"x".repeat(50))], true, 40);
        let rows = screen(&view, 40);
        assert_eq!(
            rows[..4],
            [
                "      ── Fri 2026-12-18 ──",
                "",
                "09:00 ❯ xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
                "      xxxxxxxxxxxxxxxxxx",
            ],
            "{rows:#?}"
        );
        let buf = draw(&view, 40);
        let theme = crate::ui::theme::Theme::default();
        assert_eq!(
            buf.cell((0, 2)).expect("the time's cell").fg,
            theme.status_suffix,
            "the time is muted"
        );
    }

    /// `c` hides the time gutter, giving its columns back to the text, and
    /// shows it again; a view with no times has no gutter to toggle.
    #[test]
    fn c_hides_and_shows_the_time_gutter() {
        let mut view = view_of(&[prompt("hello")], true, 40);
        assert!(view.toggle_times());
        assert_eq!(screen(&view, 40)[2], "❯ hello");
        assert!(view.toggle_times());
        assert_eq!(screen(&view, 40)[2], "09:00 ❯ hello");
        let mut untimed = view_of(&[prompt("hello")], false, 40);
        assert!(!untimed.toggle_times());
        assert_eq!(screen(&untimed, 40)[0], "❯ hello");
    }

    /// With line numbers on too, the time comes first and the number next to
    /// its line, so turning numbers on or off never moves the times.
    #[test]
    fn with_line_numbers_on_the_time_comes_before_the_number() {
        let mut view = view_of(&[prompt("hello")], true, 40);
        view.show_line_numbers = true;
        assert_eq!(screen(&view, 40)[2], "09:00 3 ❯ hello");
    }

    /// A reply's prose is wrapped at the body's width after the time gutter,
    /// so the pager draws each of its lines on one row.
    #[test]
    fn prose_is_wrapped_at_the_width_after_the_time_gutter() {
        let words = "words ".repeat(60);
        let view = view_hinted(
            &[reply(words.trim_end())],
            true,
            Some(super::transcript_width(100)),
        );
        let rows = screen(&view, 100);
        let drawn = rows
            .iter()
            .skip_while(|row| !row.contains("words"))
            .take_while(|row| row.as_str() != "[EOF]")
            .count();
        let lines = view
            .lines
            .iter()
            .filter(|line| line.to_string().contains("word"))
            .count();
        assert!(lines > 1, "the reply wraps");
        assert_eq!(drawn, lines, "{rows:#?}");
    }

    /// A click in the time gutter names no character, and one just right of
    /// it names the line's first, as a drag-select takes them.
    #[test]
    fn a_click_in_the_time_gutter_is_no_character() {
        let view = view_of(&[prompt("hello")], true, 40);
        screen(&view, 40);
        assert_eq!(view.hit_test(2, 2), None);
        assert_eq!(view.hit_test(6, 2), Some((2, 0)));
    }
}

/// A long transcript reaches its view in parts, the newest first.
#[cfg(test)]
mod transcript_parts_tests {
    use std::sync::mpsc::{Receiver, Sender, channel};

    use super::{
        DrainOutcome, PagerStream, PagerView, RenderCtx, TranscriptPart, TranscriptStream,
        newest_first,
    };
    use crate::state::TranscriptDoc;

    /// 1,300 lines, a message that shows its time at every 40th.
    fn long_transcript() -> TranscriptDoc {
        let mut doc = TranscriptDoc::default();
        for i in 0..1300 {
            doc.lines
                .push(format!("line {i} {}", "w ".repeat(i % 50)).into());
            if i % 40 == 0 {
                let time = format!("{:02}:{:02}", i / 60, i % 60);
                doc.display_only.set_time(i, time);
            }
        }
        doc
    }

    fn drain(rx: Receiver<TranscriptPart>) -> impl FnMut(&mut PagerView) -> DrainOutcome {
        let miss = "nothing there".to_owned();
        let mut stream = TranscriptStream {
            id: 1,
            rx,
            miss,
            _open: std::sync::Arc::default(),
        };
        move |view| {
            let ctx = RenderCtx {
                theme: crate::ui::theme::Theme::default(),
                full_width: false,
                cols: 80,
                outline: crate::ui::pager::panel::Look::default(),
                tab_width: 4,
                intraline: crate::config::Intraline::default(),
                dragging: false,
            };
            stream.drain(view, &ctx)
        }
    }

    /// The view as `^a v` mounts it, before the first part, and its worker's
    /// end.
    fn mounted() -> (
        PagerView,
        Sender<TranscriptPart>,
        impl FnMut(&mut PagerView) -> DrainOutcome,
    ) {
        let mut view = PagerView::new_plain("t", Vec::new());
        view.mount = crate::ui::pager::Mount::LowerPane;
        view.streaming = true;
        let (tx, rx) = channel();
        (view, tx, drain(rx))
    }

    fn screen(view: &PagerView) -> Vec<String> {
        let backend = ratatui::backend::TestBackend::new(40, 20);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        let theme = crate::ui::theme::Theme::default();
        terminal
            .draw(|f| crate::ui::pager::render(f, f.area(), view, &theme))
            .unwrap();
        let buf = terminal.backend().buffer();
        (0..20)
            .map(|y| (0..40).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    /// The newest lines are there to read before the older ones, whose arrival
    /// moves nothing: the text, the times and the gutters keep their columns.
    /// Then the view holds the whole transcript.
    #[test]
    fn the_newest_lines_come_first_and_the_rest_go_above_them() {
        let mut parts = newest_first(long_transcript());
        let (mut view, tx, mut drain) = mounted();
        tx.send(parts.next().unwrap()).unwrap();
        assert!(matches!(drain(&mut view), DrainOutcome::Changed));
        assert_eq!(view.lines[0].to_string().trim_end(), "line 800");
        assert!(view.more_above && !view.streaming);
        assert!(matches!(drain(&mut view), DrainOutcome::Idle));

        // As the first frame does.
        assert!(view.pending_scroll_to_bottom.replace(false));
        view.scroll = 77;
        // Without the numbers themselves, which count the lines there are.
        let text = |view: &PagerView| -> Vec<String> {
            let row = |row: String| format!("{}|{}", &row[..6], &row[11..]);
            screen(view).into_iter().map(row).collect()
        };
        let before = text(&view);
        tx.send(parts.next().unwrap()).unwrap();
        assert!(matches!(drain(&mut view), DrainOutcome::Finished));
        assert_eq!(text(&view), before);
        assert!(!view.more_above && !view.pending_scroll_to_bottom.get());

        assert!(parts.next().is_none());
        let whole = long_transcript();
        assert_eq!(view.lines, whole.lines);
        for i in 0..whole.lines.len() {
            assert_eq!(view.display_only.time(i), whole.display_only.time(i));
        }
    }

    /// Both parts in one look, before any frame: the view opens at the bottom.
    #[test]
    fn parts_that_land_together_open_at_the_bottom() {
        let (mut view, tx, mut drain) = mounted();
        newest_first(long_transcript()).for_each(|part| tx.send(part).unwrap());
        assert!(matches!(drain(&mut view), DrainOutcome::Finished));
        assert_eq!(view.lines.len(), 1300);
        assert!(view.pending_scroll_to_bottom.get());
    }

    /// A worker that ends early leaves what it sent, and no word of more.
    #[test]
    fn a_worker_that_ends_early_leaves_what_it_sent() {
        let (mut view, tx, mut drain) = mounted();
        tx.send(newest_first(long_transcript()).next().unwrap())
            .unwrap();
        drop(tx);
        assert!(matches!(drain(&mut view), DrainOutcome::Finished));
        assert!(!view.lines.is_empty() && !view.more_above);
    }

    fn part(lines: &[&str], above: Option<usize>) -> TranscriptPart {
        let mut doc = TranscriptDoc::default();
        let lines = lines.iter().map(|line| (*line).to_owned().into());
        doc.lines.extend(lines);
        TranscriptPart { doc, above }
    }

    /// Nothing to show in what has been read: the view says so and waits, then
    /// shows the first messages that come. When none do it closes.
    #[test]
    fn an_empty_first_part_says_that_older_lines_are_loading() {
        for found in [true, false] {
            let (mut view, tx, mut drain) = mounted();
            tx.send(part(&[], None)).unwrap();
            assert!(matches!(drain(&mut view), DrainOutcome::Changed));
            let shown = screen(&view).concat();
            assert!(shown.contains("still loading"), "{shown}");
            assert!(!shown.contains("[EOF]"), "{shown}");
            if found {
                tx.send(part(&["a prompt"], Some(0))).unwrap();
                assert!(matches!(drain(&mut view), DrainOutcome::Finished));
                let shown = screen(&view).concat();
                assert!(shown.contains("a prompt"), "{shown}");
                assert!(!shown.contains("still loading"), "{shown}");
            }
            drop(tx);
            if !found {
                assert!(matches!(drain(&mut view), DrainOutcome::CloseInfo(_)));
            }
        }
    }

    /// A checker's probe: the same lines there from the start, as the view is
    /// parked then, beside those that came in two parts. Without line numbers,
    /// as `^a v` opens: their gutter keeps the width it was given for the most
    /// lines that could come.
    #[test]
    fn check_view_2_a_short_first_part_ends_where_the_whole_would() {
        let older: Vec<String> = (0..50).map(|i| format!("older {i}")).collect();
        let older: Vec<&str> = older.iter().map(String::as_str).collect();
        let ends = |parts: Vec<TranscriptPart>| {
            let (mut view, tx, mut drain) = mounted();
            view.show_line_numbers = false;
            for part in parts {
                tx.send(part).unwrap();
                drain(&mut view);
                screen(&view);
                if std::mem::take(view.pending_scroll_to_bottom.get_mut()) {
                    view.scroll_to_bottom_auto();
                }
                screen(&view);
            }
            screen(&view)
        };
        let mut all = older.clone();
        all.push("the newest");
        let whole = ends(vec![part(&all, Some(0))]);
        let parts = ends(vec![part(&["the newest"], None), part(&older, Some(0))]);
        println!("PROBE whole ends {:?}", &whole[17..]);
        println!("PROBE parts end {:?}", &parts[17..]);
        assert_eq!(parts, whole);
    }

    /// A first part shorter than the screen leaves rows free, which the lines
    /// above it then fill: the newest line stays at the bottom.
    #[test]
    fn older_lines_fill_the_screen_that_the_newest_left_free() {
        let (mut view, tx, mut drain) = mounted();
        tx.send(part(&["the newest"], None)).unwrap();
        drain(&mut view);
        screen(&view);
        let older: Vec<String> = (0..50).map(|i| format!("older {i}")).collect();
        let older: Vec<&str> = older.iter().map(String::as_str).collect();
        tx.send(part(&older, Some(0))).unwrap();
        assert!(matches!(drain(&mut view), DrainOutcome::Finished));
        let shown = screen(&view);
        assert!(shown[0].contains("older 32"), "{shown:#?}");
        assert!(shown[18].contains("the newest"), "{shown:#?}");
    }
}
