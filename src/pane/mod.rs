//! A pty-hosted subprocess rendered inside a ratatui frame.
//!
//! Bytes from the child are fed into a [`PaneEngine`] which maintains a
//! 2D cell grid we render directly. The engine is reached only through the
//! [`engine::Engine`] and [`engine::TerminalScreen`] traits, so which one it is
//! lives in one type alias. Input keystrokes are encoded as ANSI
//! and written to the master side of the pty.
//!
//! The pane is deliberately a generic pty host; agent-specific defaults
//! (claude, send-selection) live in higher layers.

pub mod engine;
pub mod engine_ghostty;
pub mod input;
pub mod pathref;
pub mod quick_select;
pub mod snapshot;
pub mod ssh_agent;
pub mod tabs;
mod widget;

pub use closes::Closes;
pub use launch::Launch;
pub use tabs::{
    AgentActivity, PaneTabs, ReportedStatus, RetiredReason, RunningAgent, TabEntry, TabInfo,
};
pub use widget::selection_text;
pub use widget::{PaneWidget, cell_style};

// Shared pty kernel that `Pane`, `PendingCapture` and `BackgroundTask`
// all wrap.
pub mod closes;
pub mod earlier;
#[cfg(unix)]
mod end_wake;
mod in_turn;
pub mod jar;
mod kitty;
mod launch;
pub mod launch_env;
pub mod modes;
pub mod paste;
pub mod pty_host;
mod scroll;
mod send;
pub mod unread;

/// The engine `Pane` runs.
///
/// A type alias rather than a generic parameter on `Pane`, deliberately.
/// `Pane` is reached from `PaneTabs`, `App` and the render pass, so a
/// `Pane<E>` would propagate a parameter through all of them for no benefit
/// while this is the only implementation. Everything below the alias speaks
/// through [`engine::Engine`] and [`engine::TerminalScreen`], so swapping the
/// engine is a change to this line and the impls under it — not to a
/// signature anywhere else.
pub type PaneEngine = engine_ghostty::GhosttyEngine;

/// The screen type that engine exposes, spelled once so call sites do not
/// repeat the projection.
pub type PaneScreen = <PaneEngine as engine::Engine>::Screen;

// A few call sites reach the engine by method syntax, so the seam's traits
// must be in scope.
use crate::pane::engine::Engine as _;
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::pane::pty_host::{Bell, PtyEvent, PtyHost, Wake};
use crate::ui::scrollback::{last_lines_with_text, plain_text, tail_lines_from_scrollback};
use waits::LOOK_AGAIN;
#[cfg(test)]
use waits::Waits;

/// An opaque wake callback the parser worker fires when new output arrives,
/// so the unified event loop can sleep instead of polling the pane.
/// `crate::app` builds the closure (capturing its `msg_tx` clone + the pane's
/// `SinkId`) and hands it in at `adopt`; the worker only ever sees `dyn Fn()`
/// and never names `app::Message` — the pane → app layering stays
/// one-directional. Tests pass `Arc::new(|| {})`.
pub type PaneWake = Arc<dyn Fn() + Send + Sync>;

/// A hosted subprocess + its terminal emulator state.
///
/// The pty kernel (master/writer/child/reader thread/event
/// channel/last_size/closed/exit_status/debug_dump) lives in `host: PtyHost`.
/// `Pane` is the terminal-engine shell on top. A `BackgroundTask` holds a
/// `PtyHost` too, so one can move between the two (promotion / demotion).
pub struct Pane {
    /// Shared pty kernel. Owns master/writer/child/reader-thread/
    /// event channel/closed/exit_status/last_size/debug_dump.
    pub host: PtyHost,
    /// Terminal emulator parser — keeps the cell grid we render.
    /// v1.50.84: shared with the parser worker thread via Mutex.
    /// The worker thread (spawned in `adopt`) consumes bytes from
    /// the reader-thread channel and parses them into this state;
    /// the main thread locks it to read the grid, and for a draw only
    /// to copy out what changed ([`Pane::with_frame`]).
    parser: Arc<Mutex<PaneEngine>>,
    /// What the program asked of its terminal, as the engine behind `parser`
    /// last published it: read without its lock.
    modes: modes::SharedModes,
    /// Generation counter incremented by the parser worker each
    /// time it processes a byte chunk. `drain_output()` compares
    /// this to `last_seen_gen` to detect new output without locking
    /// the parser.
    parser_gen: Arc<AtomicU64>,
    /// Most recent `parser_gen` value the loop's drain has observed.
    /// Diffed against `parser_gen` in `drain_output()` to decide
    /// whether a redraw is needed.
    last_seen_gen: u64,
    /// Most recent `parser_gen` value [`Pane::catch_up`] has observed: every
    /// other look at the output keeps its own, so none uses up the loop's.
    caught_up_gen: u64,
    /// The generation a test holds every drain at ([`Pane::hold_output`]).
    #[cfg(test)]
    held_gen: Option<u64>,
    /// How often this pane, not its worker, has locked the parser.
    #[cfg(test)]
    parser_locks: std::cell::Cell<usize>,
    /// Lost-wakeup-safe edge flag. The worker CASes it `false → true` after
    /// bumping `parser_gen` and fires the wake only on the 0→1 transition (so
    /// a byte storm collapses to one channel message). The main loop CLEARS
    /// it (`clear_wake`) at the top of its pre-recv scan, BEFORE
    /// `drain_output`'s gen load — so a chunk racing the clear re-arms and
    /// re-sends (at most one redundant wakeup, never a lost final echo).
    /// Cleared by the consumer, set by the producer.
    wake_pending: Arc<AtomicBool>,
    /// Owns the parser worker thread and its stop-flag. Its `Drop`
    /// guarantees the thread is stopped and joined on every teardown
    /// path (tab close, restart, app exit) — `Pane` can't implement
    /// `Drop` itself because `take_host` moves `host` out, which
    /// `Drop` forbids (E0509).
    worker: ParserWorker,
    /// Set by `drain_output()` when new bytes arrived; cleared after render.
    pub output_dirty: bool,
    /// When > 0, the visible viewport is shifted into the scrollback
    /// by this many lines. Independent of `scrolling` so entering
    /// scroll mode doesn't jump the view (we set the flag without
    /// shifting).
    scroll_offset: usize,
    /// True when the pane is in scroll mode: keys navigate the
    /// scrollback instead of being forwarded to the child.
    /// `drain_output()` still runs so no output is lost.
    scrolling: bool,
    /// The process group that pushed the kitty keyboard flags in force: only
    /// it gets kitty-encoded keys (#1176). Noted at the drain after the push,
    /// so a program that exits or stops hands the shell legacy keys.
    kitty_owner: Option<u32>,
    /// A tab taken back from its jar: the jar's answer to who owns the flags
    /// in force, until it comes (`kitty::take_kitty_answer`).
    kitty_owner_asked: Option<crate::pane::jar::KittyOwnerAnswer>,
    /// The jar's answer once it has come, until the flags are on to apply it.
    kitty_owner_named: Option<kitty::Answer>,
    /// What was sent the program while the answer was awaited, in order
    /// (`send::Held`).
    held_input: send::HeldInput,
    /// A stand-in whose program runs on in its jar and may be being typed at:
    /// what is sent meanwhile is held for it (`Pane::hold_input`).
    holds_input: bool,
    /// Why held input went by the program in front, for the event log.
    kitty_note: Option<String>,
    /// A stand-in for a tab whose jar is starting or being taken back, which
    /// spyc replaces when the worker's pane lands (`app::pane_starts`).
    starting: bool,
    /// The worker starting it, as a stand-in's restart sees it.
    start: Option<jar::Watch>,
}

impl Pane {
    /// Build a `Pane` around an already-spawned `PtyHost` and a
    /// terminal engine. The promotion path: a backgrounded task hands over
    /// its `PtyHost`, we wrap it in a fresh parser (or one pre-fed with the
    /// task's captured output), and the pty keeps running through the
    /// transition.
    ///
    /// Takes the byte-event receiver out of the host and spawns a parser
    /// worker thread. The thread owns the receiver and consumes bytes into
    /// the (mutex-wrapped) parser. Main thread reads grid state via
    /// `with_screen` / `with_screen_mut`.
    pub fn adopt(mut host: PtyHost, parser: PaneEngine, wake: PaneWake) -> Self {
        let modes = parser.modes().clone();
        let parser = Arc::new(Mutex::new(parser));
        let parser_gen = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        // Edge flag shared with the worker. Fresh per `adopt`, so a
        // re-promoted (demote→promote) pane gets a new flag and the old
        // worker's wake can never re-arm this one.
        let wake_pending = Arc::new(AtomicBool::new(false));
        let event_rx = host
            .take_event_rx()
            .expect("PtyHost::take_event_rx returned None — already taken");
        if let Some(jar) = host.jar_signals() {
            jar.notify(Arc::clone(&wake));
        }
        let opts = WorkerOpts {
            debug_dump: host.debug_dump,
            sync_timeout: SYNC_TIMEOUT,
            replies: Some(host.reply_writer()),
            snapshots: host.snapshot_sink().map(jar::Snapshotter::new),
            program: host.process_id().filter(|_| !host.jarred()),
            #[cfg(test)]
            waits: Waits::default(),
        };
        let parser_clone = Arc::clone(&parser);
        let gen_clone = Arc::clone(&parser_gen);
        let stop_clone = Arc::clone(&stop);
        let wake = Wake {
            pending: Arc::clone(&wake_pending),
            fire: wake,
        };
        // Channel the worker ships its byte receiver back through when it
        // exits — normal return OR panic-unwind. The receiver no longer
        // rides the `JoinHandle` return value: a panicked thread can't
        // hand a value back through `join()`, which would strand the
        // receiver (see `RxReturn` / `parser_worker`). The receiver + its
        // return path travel together as the `RxReturn` guard.
        let (rx_home_tx, rx_home_rx) = std::sync::mpsc::channel();
        let rx_guard = RxReturn {
            rx: Some(event_rx),
            home: rx_home_tx,
        };
        #[cfg(test)]
        let waits = Arc::clone(&opts.waits);
        let handle = thread::spawn(move || {
            parser_worker(rx_guard, stop_clone, parser_clone, gen_clone, wake, opts);
        });
        let bell = host.bell();
        Self {
            host,
            parser,
            modes,
            parser_gen,
            last_seen_gen: 0,
            caught_up_gen: 0,
            #[cfg(test)]
            held_gen: None,
            #[cfg(test)]
            parser_locks: std::cell::Cell::new(0),
            wake_pending,
            worker: ParserWorker {
                stop,
                bell,
                handle: Some(handle),
                rx_home_rx,
                #[cfg(test)]
                waits,
            },
            output_dirty: false,
            kitty_owner: None,
            kitty_owner_asked: None,
            kitty_owner_named: None,
            held_input: send::HeldInput::default(),
            holds_input: false,
            kitty_note: None,
            scroll_offset: 0,
            scrolling: false,
            starting: false,
            start: None,
        }
    }

    /// Clear the wake edge flag. Called by the main loop at the top of its
    /// pre-recv pane scan, BEFORE `drain_output`'s gen load
    /// (clear-before-read). MUST NOT be folded into `drain_output` — that
    /// runs from render's `drain_all` every frame and would re-clear the
    /// flag mid-stream, defeating the worker-side CAS coalescer.
    pub fn clear_wake(&self) {
        self.wake_pending.store(false, Ordering::Release);
    }

    /// Stop the parser worker and return the underlying `PtyHost`
    /// with the byte-event receiver restored. Used by the
    /// pane → background-task demotion path: after this call, a
    /// `BackgroundTask` can take the host and drain raw bytes from
    /// the receiver as before.
    pub fn take_host(mut self) -> PtyHost {
        if let Some(rx) = self.worker.stop_and_reclaim_rx() {
            self.host.event_rx = Some(rx);
        }
        self.host
    }

    /// The loop's drain (`App::drain_pane_output`): whether the parser
    /// worker has processed new bytes since its last call. Bytes are consumed
    /// continuously on the worker thread; this samples the generation
    /// counter. The loop takes what the program reported in that output
    /// (`take_program_events`) only when this says there is some, so nothing
    /// else may call it: everyone else calls [`Self::catch_up`].
    ///
    /// Also syncs the closed-state mirror from the atomic the reader
    /// thread sets on EOF — without this the main thread can't see
    /// the close transition since `PtyHost::drain` (which used to
    /// observe `PtyEvent::Closed`) no longer runs for `Pane`.
    pub fn drain_output(&mut self) -> bool {
        let gen_now = self.sync_output();
        let new = gen_now != self.last_seen_gen;
        if new {
            self.last_seen_gen = gen_now;
            self.saw_output();
        }
        // A taken-back tab's jar may have answered with no output since.
        self.settle_kitty_answer();
        new
    }

    /// [`Self::drain_output`] for every look but the loop's (a frame, the
    /// scrollback, a dump): whether output arrived since the last such look,
    /// on a generation of its own, so the loop's drain still sees it.
    pub fn catch_up(&mut self) -> bool {
        let gen_now = self.sync_output();
        if gen_now == self.caught_up_gen {
            return false;
        }
        self.caught_up_gen = gen_now;
        self.saw_output();
        true
    }

    /// Sync the closed-state mirror, and the parser's generation now.
    fn sync_output(&mut self) -> u64 {
        // `host.closed` is the main-thread mirror used by callers (and by
        // `shutdown` to short-circuit). The atomic is set by the reader
        // thread on EOF.
        if !self.host.closed && self.host.closed_atomic.load(Ordering::Acquire) {
            self.host.closed = true;
        }
        // Non-blocking harvest — same as `PtyHost::drain` — at each drain
        // until it lands: the close can come before the program's end, and
        // `end_wake` wakes the loop for it then (#2311).
        if self.host.closed {
            self.try_harvest_exit_status();
        }
        seen_gen(self, self.parser_gen.load(Ordering::Acquire))
    }

    fn saw_output(&mut self) {
        self.output_dirty = true;
        self.note_kitty_owner();
    }

    /// True once the subprocess has exited (reader thread saw EOF).
    pub const fn is_closed(&self) -> bool {
        self.host.closed
    }

    /// Exit status captured from the reaped child, if available.
    /// Replaces the pre-v1.5 `pub exit_status` field.
    pub const fn exit_status(&self) -> Option<&portable_pty::ExitStatus> {
        self.host.exit_status.as_ref()
    }

    /// Retry harvesting the exit status if `drain_output` missed it
    /// (the reader thread closes before `try_wait` can reap).
    /// `tabs.rs::label_exited_panes` calls this once per tick.
    pub fn try_harvest_exit_status(&mut self) {
        if self.host.exit_status.is_none()
            && let Ok(Some(status)) = self.host.child.try_wait()
        {
            self.host.exit_status = Some(status);
        }
    }

    /// Whether the terminal has closed and the program runs on past it, as far
    /// as spyc has seen: closing the tab ends it. A look, which takes its exit
    /// if that has come.
    pub fn outlived_its_terminal(&mut self) -> bool {
        self.host.closed && self.host.outlived_its_terminal()
    }

    /// Tell the pty about a new size. We also resize the emulator so the
    /// cell grid matches — without this, the child keeps drawing at the
    /// old dimensions.
    pub fn resize(&mut self, rows: u16, cols: u16) -> anyhow::Result<()> {
        // A tiny terminal can produce a 0-row pane rect, and a terminal
        // has at least one row and column, so never hand the engine or
        // the child a zero dimension.
        let rows = rows.max(1);
        let cols = cols.max(1);
        if (rows, cols) == self.host.last_size {
            return Ok(());
        }
        // Held from before the program is told until the screen has the size:
        // what it draws for the size at once is never read onto the old one,
        // where it would stay wrong until the program drew it all again.
        let mut parser = self
            .parser
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.host.resize(rows, cols)?;
        // `set_size` is the engine's own resize; the seam does not expose it
        // because only the pane calls it.
        parser.screen_mut().set_size(rows, cols);
        drop(parser);
        Ok(())
    }

    /// PID of the spawned child, if available. `None` after the child
    /// has been reaped or if portable_pty couldn't surface it.
    pub fn process_id(&self) -> Option<u32> {
        self.host.process_id()
    }

    /// The pty's foreground process group (`tcgetpgrp`) — the *agent's* job
    /// when the pane wraps it in an interactive shell, distinct from the
    /// wrapper-shell `process_id`. Used by the `^z` suspend to stop the agent.
    pub fn foreground_pgrp(&self) -> Option<u32> {
        self.host.foreground_pgrp()
    }

    /// `^z`: stop the program's job, or continue it ([`PtyHost::suspend`]).
    #[cfg(unix)]
    pub fn suspend(&self, resume: bool) -> anyhow::Result<()> {
        self.host.suspend(resume)
    }

    /// Whether the program runs in a jar.
    pub const fn jarred(&self) -> bool {
        self.host.jarred()
    }

    /// Whether the program was taken back from its jar rather than started.
    pub const fn adopted(&self) -> bool {
        self.host.adopted()
    }

    /// Whether the tab's jar runs on for another spyc, and nothing runs here.
    pub const fn detached(&self) -> bool {
        !self.starting && self.host.detached()
    }

    /// Whether the program's jar has answered nothing for a while: its tab
    /// reads `[not answering]` until the jar's next frame.
    pub fn not_answering(&self) -> bool {
        self.host.jar_silent()
    }

    /// Whether [`Self::not_answering`] changed since last asked.
    pub fn take_answering_change(&self) -> bool {
        self.host.take_jar_silence_change()
    }

    /// What the program's jar refused of what this tab sent, since last
    /// asked: each a sentence for the user.
    pub fn take_jar_notes(&self) -> Vec<String> {
        self.host.take_jar_notes()
    }

    /// Whether the program's jar ended this spyc's lease while it ran, as it
    /// does a spyc stopped past its deadline: the jar holds the program still,
    /// for this spyc to take back. Never once the client rule closed the
    /// connection (SPYC-TRAP `jar-client-rule`).
    pub fn lease_lapsed(&self) -> bool {
        self.host.jarred()
            && self.host.closed
            && self.host.jar_met().is_none()
            && self
                .host
                .exit_status
                .as_ref()
                .and_then(portable_pty::ExitStatus::signal)
                == Some(jar::Lost::Held.label())
    }

    /// Whether this is a stand-in for a tab whose jar is starting or being
    /// taken back: nothing runs here yet, and what's typed is dropped.
    pub const fn starting(&self) -> bool {
        self.starting
    }

    /// The jar's socket, when the program runs in one or a detached tab's
    /// still does.
    pub fn jar_socket(&self) -> Option<&std::path::Path> {
        self.host.jar_socket()
    }
    /// Best-effort kill of just the immediate child (no signal-group
    /// escalation). Used by tab-restart, which then re-spawns.
    pub fn try_kill(&mut self) {
        let _ = self.host.child.kill();
    }

    /// Orderly shutdown of the child and its descendants. Sends
    /// `SIGTERM` to the child's process group (negative PID — reaches
    /// every grandchild, which is the actual user-reported scenario:
    /// `npm run dev` → node → esbuild → workers all need to die when
    /// the tab closes), waits up to `grace` for voluntary exit, then
    /// `SIGKILL`s the group if it's still alive. Reaps the child so
    /// no zombies are left behind.
    ///
    /// A pane's program starts in a session of its own (`setsid`), so
    /// the child's PID is also its process-group leader — sending to
    /// `-pid` reaches the whole tree. Already-exited children
    /// short-circuit (the reader thread set `closed`).
    ///
    /// The tests' own: a quit does this through the pane's host
    /// (`run::end_at_quit`), and the interactive close uses
    /// [`Self::shutdown_detached`].
    #[cfg(test)]
    pub fn shutdown_reporting(&mut self, grace: std::time::Duration, on_linger: impl FnOnce()) {
        self.host.shutdown_reporting(grace, on_linger);
    }

    /// Off-thread child shutdown for the **interactive** tab close.
    /// The SIGTERM→grace→SIGKILL→reap can block up to `grace` (~20-250 ms) on
    /// a child that doesn't exit promptly on SIGTERM (a `npm run dev` tree,
    /// say); running it on the input thread froze the UI for that long on
    /// every close. The whole `Pane` moves to a thread of `closes`, so the
    /// parser-worker stop/join leaves the input thread too. `PtyHost::Drop`
    /// (hard SIGKILL) is the backstop.
    ///
    /// The thread dies with the process, so a quit and a handover wait for
    /// what `closes` still ends. `what` names the tab for them.
    pub fn shutdown_detached(mut self, grace: std::time::Duration, what: String, closes: &Closes) {
        if self.starting {
            // The worker starting it sees the tab go now, not once the
            // thread below has dropped it (`jar::Watch::wanted`).
            self.try_kill();
        }
        closes.end_off_loop(grace, what, closes::Closed::Pane(Box::new(self)));
    }

    /// The visible-grid text of a selection, for a clipboard copy; see
    /// [`widget::selection_text`].
    pub fn selection_text(&self, start: (u16, u16), end: (u16, u16)) -> String {
        self.with_screen(|s| widget::selection_text(s, start, end))
    }

    /// Run `f` with a shared reference to the screen. The parser is
    /// mutex-protected (the worker thread owns the write path); this acquires
    /// the lock for the duration of `f`, so keep the closure body short.
    /// Returns whatever `f` returns.
    pub fn with_screen<R, F: FnOnce(&PaneScreen) -> R>(&self, f: F) -> R {
        let guard = self.lock_parser();
        f(engine::Engine::screen(&*guard))
    }

    /// Run `f` with the screen as it is now, for a draw. The parser is locked
    /// while the rows that changed are copied out and not while `f` runs, so a
    /// draw doesn't hold up the worker. `f` must not read this pane's screen
    /// another way ([`engine_ghostty::read_frame`]).
    pub fn with_frame<R>(&self, f: impl FnOnce(&engine_ghostty::Frame) -> R) -> R {
        engine_ghostty::read_frame(self.lock_parser(), f)
    }

    /// Lock the parser, tolerating poison. The worker recovers a
    /// panicked parser in place (see [`parser_worker`]); a poisoned
    /// guard here would otherwise crash the render thread, turning a
    /// recoverable one-frame glitch into a whole-session crash.
    fn lock_parser(&self) -> std::sync::MutexGuard<'_, PaneEngine> {
        #[cfg(test)]
        self.parser_locks.set(self.parser_locks.get() + 1);
        self.parser
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Take what the program said about itself since the last call: its
    /// status reports and the shell's prompt starts, oldest first (#927).
    pub fn take_program_events(&self) -> Vec<engine::ProgramEvent> {
        if !self.modes.get().program_events {
            return Vec::new();
        }
        engine::Engine::take_program_events(&mut *self.lock_parser())
    }

    /// Run `f` with a mutable reference to the engine's screen.
    /// Used by the scrollback adapter (which walks scrollback by
    /// temporarily shifting the offset). Same lock semantics as
    /// `with_screen` — keep the closure short.
    pub fn with_screen_mut<R, F: FnOnce(&mut PaneScreen) -> R>(&self, f: F) -> R {
        let mut guard = self.lock_parser();
        f(engine::Engine::screen_mut(&mut *guard))
    }

    /// True when the child has switched to the xterm alternate screen
    /// (`\e[?1049h` or `\e[?47h`). Full-screen TUIs (codex, claude
    /// post-startup, vim, htop, lazygit) live there. Content drawn in
    /// alt-screen never enters main-screen scrollback, so spyc's
    /// `^a v` scroll-back has nothing to show in that mode — callers
    /// can flash a hint pointing the user at the app's own history
    /// viewer instead.
    pub fn is_alternate_screen(&self) -> bool {
        self.modes.get().alternate_screen
    }

    /// Has the child enabled bracketed-paste mode (DECSET 2004)? Gates paste
    /// wrapping: claude/codex/a shell with the mode on want the `\e[200~`…`\e[201~`
    /// markers; a plain shell that never turned it on (e.g. a remote `/bin/sh`
    /// over ssh) would take those bytes as literal input.
    pub fn bracketed_paste_enabled(&self) -> bool {
        self.modes.get().bracketed_paste
    }

    /// Has the child asked for mouse reporting, and in which protocol/encoding?
    ///
    /// The gate on forwarding: when the mode is `None` the child never opted in,
    /// and the escape bytes would land as literal input at its prompt — the same
    /// failure [`Self::bracketed_paste_enabled`] exists to prevent (#170).
    pub fn mouse_protocol(&self) -> (engine::MouseMode, engine::MouseEncoding) {
        self.modes.get().mouse
    }

    /// True when the child requested any mouse reporting.
    pub fn wants_mouse(&self) -> bool {
        self.mouse_protocol().0 != engine::MouseMode::None
    }

    /// Has the child switched its cursor keys to application mode (DECCKM,
    /// `\e[?1h`)? Selects the SS3 arrow form in [`input::encode_key`] — a strict
    /// child in this mode drops the CSI form, which presents as a pane whose
    /// arrows do nothing while bare control bytes (`^C`) still land.
    pub fn application_cursor(&self) -> bool {
        self.modes.get().application_cursor
    }

    /// Return visible screen content as individual lines (plain text,
    /// no ANSI escapes). When the pane is in scroll mode, this is
    /// exactly the viewport the user is looking at — *not* the live
    /// tail. Use `pickable_text` for picker/scanner code that should
    /// follow the user's eye.
    pub fn visible_lines(&self) -> Vec<String> {
        self.with_screen(|s| {
            engine::TerminalScreen::contents(s)
                .lines()
                .map(String::from)
                .collect()
        })
    }

    /// Text that interactive pickers (`gf`/`gF`, `^a u`) should scan:
    /// what the user is currently looking at. While scrolling, that
    /// is the exact visible viewport at the user's scroll position;
    /// while live, we widen to the last `recent_n` lines so
    /// paths/URLs that just rolled past the bottom are still
    /// findable. Without this distinction, scanning from a fixed
    /// slice means a user who scrolled up to find a URL would have
    /// it ignored — the picker would read a different region than
    /// their eyes.
    pub fn pickable_text(&self, recent_n: usize) -> Vec<String> {
        if self.is_scrolling() {
            self.visible_lines()
        } else {
            self.recent_lines(recent_n)
        }
    }

    /// Return the most recent `max_lines` of output (scrollback + visible
    /// screen). Used by `gf`/`gF` so path references that scrolled past
    /// the viewport are still found.
    pub fn recent_lines(&self, max_lines: usize) -> Vec<String> {
        // The seam's `contents()` is viewport-only — it returns at most
        // terminal_height rows at the current scrollback offset. Reaching
        // into the scrollback requires the page-walk in
        // `tail_lines_from_scrollback`.
        self.with_screen_mut(|s| plain_text(tail_lines_from_scrollback(s, max_lines)))
    }

    /// The newest `n` lines of output, ending at the last with text: what
    /// `:yank-lines` copies, wherever the pane is scrolled to.
    pub fn last_lines(&self, n: usize) -> Vec<String> {
        self.with_screen_mut(|s| plain_text(last_lines_with_text(s, n)))
    }
}

/// Append raw pty bytes to the `SPYC_PTY_DEBUG` dump. Owner-only in the
/// state dir — never the old world-readable, symlink-followable
/// `/tmp/spyc_pty_debug.bin` (raw pty bytes can carry secrets the child
/// printed). One helper so the two dump sites (this worker and
/// `PtyHost::drain`) can't drift: the /tmp→state-dir hardening once
/// landed in `drain` but missed the copy in `parser_worker`.
fn append_pty_debug(bytes: &[u8]) {
    if let Some(mut f) = crate::state::open_state_file_append("spyc_pty_debug.bin") {
        let _ = f.write_all(bytes);
    }
}

/// Replace a torn parser with a fresh one at its CURRENT size — NOT a captured
/// adopt-time size. (The worker's `catch_unwind` calls this when `process`
/// panics; `Cargo.toml`'s `[profile.release]` says why that net stays.)
/// `Pane::resize` coalesces same-size resizes, so a stale size would
/// never get corrected. Reading the live size off the parser keeps the
/// recovered grid the right shape; the size fields survive a `process` panic
/// (it tears cell/cursor state, not dimensions).
fn rebuild_parser_preserving_size(p: &mut PaneEngine) {
    let (rows, cols) = engine::TerminalScreen::size(engine::Engine::screen(p));
    let modes = p.modes().clone();
    *p = <PaneEngine as engine::Engine>::new(rows, cols, 10_000);
    p.publish_in(modes);
}

/// How long a child's synchronized update may stay open before the pane shows
/// it anyway. Ghostty's own bound (`sync_reset_ms`).
const SYNC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

/// A parser worker's settings, and where the terminal's replies to the
/// child's queries go (`None` drops them).
struct WorkerOpts {
    debug_dump: bool,
    sync_timeout: std::time::Duration,
    replies: Option<pty_host::ReplyWriter>,
    /// A jarred pane's snapshots of its engine.
    snapshots: Option<jar::Snapshotter>,
    /// The pid of the program, a child of this process: `None` in a jar,
    /// whose program is the jar's child.
    program: Option<u32>,
    /// How long each of the worker's waits for output may last, in order.
    #[cfg(test)]
    waits: Waits,
}

/// `replies`, unless they answer a jarred pane's replayed tail, whose
/// queries were answered before the takeover (#1432).
fn passed(opts: &WorkerOpts, replies: Vec<u8>) -> Vec<u8> {
    if opts
        .snapshots
        .as_ref()
        .is_none_or(jar::Snapshotter::replies_pass)
    {
        replies
    } else {
        Vec::new()
    }
}

fn parser_worker(
    guard: RxReturn,
    stop: Arc<AtomicBool>,
    parser: Arc<Mutex<PaneEngine>>,
    parser_gen: Arc<AtomicU64>,
    wake: Wake,
    mut opts: WorkerOpts,
) {
    // `guard` owns the byte receiver and ships it back to the pane on EVERY
    // exit from this function — normal return AND panic-unwind. A worker
    // that unwinds (e.g. the caller-supplied `wake.fire` closure panics)
    // can't return its receiver through `join()`; without the guard that
    // strands the channel, and `take_host` would then hand back a
    // receiver-less `PtyHost` — the demoted task drains nothing forever,
    // and a later `Pane::adopt` panics on the missing rx. The guard's
    // `Drop` runs during the unwind, so the receiver always makes it home.
    // Fire the wake once for the close transition too, so the loop runs
    // `drain_output` (and sees `closed`) within one wakeup — but ONLY on a
    // natural EOF, never a deliberate stop (close/demote/restart sets `stop`
    // then enqueues/observes Closed; waking then would target a just-removed
    // pane).
    let wake_on_close = || {
        if !stop.load(Ordering::Acquire) {
            (wake.fire)();
        }
    };
    // `printed` where there are bytes, or a frame, for the loop to show.
    let publish = |printed: bool| {
        // Publish the grid (UNCHANGED Release edge; pairs with
        // `drain_output`'s Acquire gen load). MUST stay BEFORE the
        // wake so a woken loop that Acquire-loads the gen always
        // sees these bytes.
        if printed {
            parser_gen.fetch_add(1, Ordering::Release);
        }
        // Wake the loop only on the 0→1 edge, so a byte storm collapses to
        // one channel message. The loop clears the flag (clear-before-read)
        // before its gen load, so a chunk racing the clear re-arms and
        // re-sends.
        if wake
            .pending
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
        {
            (wake.fire)();
        }
    };
    // When the child's open synchronized update was first seen. Nothing is
    // published until it closes: the screen would only present the frame
    // before it anyway.
    let mut sync_opened: Option<std::time::Instant> = None;
    loop {
        if stop.load(Ordering::Acquire) {
            return;
        }
        let rx = guard.rx.as_ref().expect("rx present until worker exit");
        match opts.next_event(rx, sync_opened) {
            // The bell: the look at `stop` above is what it asks for.
            Ok(PtyEvent::Bytes(bytes)) if bytes.is_empty() => continue,
            Ok(PtyEvent::Bytes(bytes)) => {
                if let Some(s) = &mut opts.snapshots {
                    s.parsed(bytes.len());
                }
                if opts.debug_dump {
                    append_pty_debug(&bytes);
                }
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut p = parser
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    engine::Engine::process(&mut *p, &bytes);
                    (
                        engine::Engine::synchronized_update(&*p),
                        engine::Engine::take_replies(&mut *p),
                    )
                }));
                let (open, replies) = result.unwrap_or_else(|_| {
                    crate::spyc_debug!(
                        "terminal engine panicked on {} bytes; replacing it to recover",
                        bytes.len()
                    );
                    // The panic unwound through a held MutexGuard, so the
                    // mutex is now poisoned. Recover the guard via
                    // into_inner, install a fresh parser at the parser's
                    // CURRENT size (NOT the adopt-time `initial_size`), then
                    // clear the poison so the main thread's render lock is
                    // healthy again (the child repaints into the blank grid).
                    {
                        let mut p = parser
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        rebuild_parser_preserving_size(&mut p);
                    }
                    parser.clear_poison();
                    (false, Vec::new())
                });
                let replies = passed(&opts, replies);
                // Sent with the lock released, and even while output is held:
                // a child may wait on the reply before it closes its update.
                if let (false, Some(writer)) = (replies.is_empty(), &opts.replies)
                    && let Err(e) = writer.send(replies)
                {
                    crate::spyc_debug!("reply to a pane query dropped: {e:#}");
                }
                if open {
                    sync_opened.get_or_insert_with(std::time::Instant::now);
                } else {
                    sync_opened = None;
                    publish(true);
                }
            }
            Ok(PtyEvent::Closed) => {
                // EOF — done. Reader thread already set the `closed_atomic`
                // on PtyHost. One final wake (natural EOF only) so the loop
                // runs `drain_output`, observes `closed`, and renders
                // `[exited]` within one wakeup once the poll floor is gone.
                // The program may not have ended yet: one more wake once it
                // has, armed before this one, so an end between them is seen.
                #[cfg(unix)]
                if let Some(pid) = opts.program.filter(|_| !stop.load(Ordering::Acquire)) {
                    end_wake::wake_at_end(pid, Arc::clone(&wake.fire), Arc::clone(&stop));
                }
                wake_on_close();
                return;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                wake_on_close();
                return;
            }
        }
        if let Some(s) = &mut opts.snapshots {
            if let Some(reached) = s.note_replay(&parser) {
                publish(reached > 0);
            }
            s.tick(&parser, sync_opened.is_none());
        }
        if sync_opened.is_some_and(|t| t.elapsed() >= opts.sync_timeout) {
            let mut p = parser
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            engine::Engine::end_synchronized_update(&mut *p);
            drop(p);
            sync_opened = None;
            publish(true);
        }
    }
}

/// Owns the parser worker thread and its stop-flag, with a `Drop`
/// that guarantees the thread is signalled and joined. This lives as a
/// `Pane` field rather than a `Pane: Drop` impl because `take_host`
/// moves `host` out of `self`, and a type that implements `Drop`
/// can't be partially moved (E0509). As a field, its own `Drop` still
/// fires on every `Pane` teardown — including the leftover after
/// `take_host` reclaims the receiver.
struct ParserWorker {
    stop: Arc<std::sync::atomic::AtomicBool>,
    /// Ends the worker's wait for output, for it to see `stop`.
    bell: Bell,
    handle: Option<thread::JoinHandle<()>>,
    /// Receiving end of the worker's byte-receiver-return channel. The
    /// worker ships its `Receiver<PtyEvent>` back through here (via the
    /// [`RxReturn`] guard) when it exits — including on a panic-unwind,
    /// which a `JoinHandle` value can't survive. Drained by
    /// [`Self::stop_and_reclaim_rx`].
    rx_home_rx: std::sync::mpsc::Receiver<std::sync::mpsc::Receiver<PtyEvent>>,
    /// The worker's waits ([`WorkerOpts`]).
    #[cfg(test)]
    waits: Waits,
}

impl ParserWorker {
    /// Signal the worker to stop, join it, and hand back the byte-event
    /// receiver (so the pane→background demotion can resume draining on
    /// the main thread). The receiver comes back via `rx_home_rx`, not the
    /// join value, so it survives even a panicked worker. Idempotent — a
    /// second call returns `None`.
    fn stop_and_reclaim_rx(&mut self) -> Option<std::sync::mpsc::Receiver<PtyEvent>> {
        self.stop.store(true, Ordering::Release);
        self.bell.ring();
        if let Some(h) = self.handle.take() {
            // Wait for the worker to fully exit; its `RxReturn` guard sends
            // the receiver into `rx_home_rx` as it unwinds/returns, so by
            // the time `join` resolves the receiver is already home.
            let _ = h.join();
        }
        self.rx_home_rx.try_recv().ok()
    }
}

/// Carries the parser worker's byte receiver back to the pane when the
/// worker exits. Its `Drop` fires on a normal return **and** during a
/// panic-unwind — the latter is the point: a panicked worker thread
/// can't return its receiver through `JoinHandle::join`, so without this
/// the channel would be stranded and the host left receiver-less. See
/// [`parser_worker`].
struct RxReturn {
    rx: Option<std::sync::mpsc::Receiver<PtyEvent>>,
    home: std::sync::mpsc::Sender<std::sync::mpsc::Receiver<PtyEvent>>,
}

impl Drop for RxReturn {
    fn drop(&mut self) {
        if let Some(rx) = self.rx.take() {
            let _ = self.home.send(rx);
        }
    }
}

impl Drop for ParserWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.bell.ring();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// The generation a drain sees: the one published, or the one a test holds
/// the pane at.
#[cfg(test)]
fn seen_gen(pane: &Pane, published: u64) -> u64 {
    pane.held_gen.map_or(published, |held| published.min(held))
}

#[cfg(not(test))]
const fn seen_gen(_: &Pane, published: u64) -> u64 {
    published
}

#[cfg(test)]
impl Pane {
    /// Holds open, for a test, the window between the parser worker taking
    /// output in and publishing it: until [`Self::release_output`], no drain
    /// sees output newer than the drains had seen, while the screen shows all
    /// of it.
    pub(crate) fn hold_output(&mut self) {
        self.held_gen = Some(self.last_seen_gen.min(self.caught_up_gen));
    }

    /// Ends [`Self::hold_output`]: the drains see what was published.
    pub(crate) fn release_output(&mut self) {
        self.held_gen = None;
    }
}

// `Drop` is in `pty_host.rs` and `reader_loop` in `pty_host/reader.rs`:
// `Pane` doesn't own the pty kernel directly, so the safety-net SIGKILL and
// the byte-pump thread live with the kernel. PtyHost::Drop fires when a Pane
// is dropped (PtyHost is the only field that owns the child).

/// Human-readable preview of bytes for `key_trace::log_tx`. ASCII
/// printables stay as-is; controls render with `^X` notation
/// (CR → `^M`, ESC → `^[`, etc.). Truncated past 32 bytes so a
/// large paste doesn't dump the whole buffer into the log.
fn preview_bytes(bytes: &[u8]) -> String {
    const MAX: usize = 32;
    let slice = &bytes[..bytes.len().min(MAX)];
    let mut out = String::with_capacity(slice.len() * 2 + 2);
    out.push('"');
    for &b in slice {
        match b {
            0x20..=0x7e if b != b'"' && b != b'\\' => out.push(b as char),
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\r' => out.push_str("^M"),
            b'\n' => out.push_str("^J"),
            b'\t' => out.push_str("^I"),
            0x1b => out.push_str("^["),
            0x00..=0x1f => {
                use std::fmt::Write;
                let _ = write!(out, "^{}", (b + b'@') as char);
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(out, "\\x{b:02x}");
            }
        }
    }
    out.push('"');
    if bytes.len() > MAX {
        use std::fmt::Write;
        let _ = write!(out, "+{}", bytes.len() - MAX);
    }
    out
}

#[cfg(test)]
mod frame_tests;
#[cfg(test)]
mod idle_tests;
#[cfg(test)]
mod kitty_take_back_tests;
#[cfg(test)]
mod modes_tests;
#[cfg(test)]
mod tests;
mod waits;
