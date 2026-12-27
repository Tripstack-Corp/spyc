//! The host terminal: entering and leaving the TUI, handing the tty to a
//! foreground child and back, the mouse-reporting modes, and the signal
//! handlers that restore all of it when spyc is killed. Every hand-over moves
//! fd 2 with the screen (`crate::stderr_capture`).

mod ask;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod close_watch;
mod image_probe;
pub mod looks;
pub mod named;
pub mod reply_strings;
pub mod stranded;
pub mod taken;
mod typed_early;

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use crossterm::{
    cursor::MoveTo,
    event::{
        DisableBracketedPaste, EnableBracketedPaste, KeyboardEnhancementFlags,
        PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::{
        Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
        enable_raw_mode,
    },
};
use ratatui::{Terminal, backend::CrosstermBackend};

use crate::term_title;

pub use ask::ask_at_start;
pub use named::Named;

pub type Tui = Terminal<CrosstermBackend<crate::term_out::TermOut>>;

/// Hide the mouse pointer while the TUI is active. Uses the "pointer
/// mode" extension supported by xterm, iTerm2, Kitty, WezTerm, and
/// most modern terminals. Terminals that don't recognize it silently
/// ignore the sequence.
struct HideMousePointer;
struct ShowMousePointer;

impl crossterm::Command for HideMousePointer {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        // XTSMPOINTER: set pointer mode to 0 (hide when typing).
        // Widely supported; ignored by terminals that don't know it.
        f.write_str("\x1b[>1p")
    }
    #[cfg(windows)]
    fn execute_winapi(&self) -> std::io::Result<()> {
        Ok(())
    }
}

impl crossterm::Command for ShowMousePointer {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        f.write_str("\x1b[>0p")
    }
    #[cfg(windows)]
    fn execute_winapi(&self) -> std::io::Result<()> {
        Ok(())
    }
}

/// DEC private mode 1007: translate scroll-wheel into arrow keys while in the
/// alternate screen. This prevents the terminal from scrolling its main
/// scrollback buffer without capturing mouse clicks/drags (text selection
/// still works normally).
struct EnableAlternateScroll;
struct DisableAlternateScroll;

impl crossterm::Command for EnableAlternateScroll {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        f.write_str("\x1b[?1007h")
    }
    #[cfg(windows)]
    fn execute_winapi(&self) -> std::io::Result<()> {
        Ok(())
    }
}

impl crossterm::Command for DisableAlternateScroll {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        f.write_str("\x1b[?1007l")
    }
    #[cfg(windows)]
    fn execute_winapi(&self) -> std::io::Result<()> {
        Ok(())
    }
}

/// DEC private modes 1000 (button press/release), 1002 (button-event tracking)
/// and 1006 (SGR extended coordinates) — real mouse reporting, so spyc gets
/// `ScrollUp`/`ScrollDown`, button and drag events *with coordinates* instead of
/// 1007's coordinate-free arrow keys.
///
/// **1002 yes, 1003 emphatically no**, and the difference is the whole reason
/// drags are affordable. 1002 reports motion only while a button is HELD; 1003
/// (any-event) reports every pointer move. `run.rs` marks a redraw for every
/// `Message::Input` and `coalesce_pending` surfaces one per loop iteration, so
/// 1003 turns idle pointer movement into a redraw-per-motion storm — straight
/// through the 0-dps-at-idle invariant. Under 1002 an untouched mouse generates
/// nothing at all, and the redraws during a drag are the ones a drag needs.
/// `crossterm::event::EnableMouseCapture` emits 1003, which is why spyc doesn't
/// use it (guarded by `production_code_never_uses_crossterms_mouse_capture`).
///
/// 1006h keeps coordinates correct past column 223. Mutually exclusive with
/// [`EnableAlternateScroll`]: a terminal honouring both could deliver one tick
/// twice (once as arrows, once as a mouse event), so the two are always toggled
/// as a pair.
struct EnableWheelReporting;
struct DisableWheelReporting;

impl crossterm::Command for EnableWheelReporting {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        f.write_str("\x1b[?1000h\x1b[?1002h\x1b[?1006h")
    }
    #[cfg(windows)]
    fn execute_winapi(&self) -> std::io::Result<()> {
        Ok(())
    }
}

impl crossterm::Command for DisableWheelReporting {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        // Reverse order of the enable, so a terminal that tracks a mode stack
        // unwinds cleanly.
        //
        // Clears 1003, which spyc never enables: a foreground child (vim, htop)
        // sets its own any-motion reporting, and one that dies without resetting
        // — SIGKILL, a crash — hands the tty back with it still on. Clearing only
        // what spyc turned on would leave motion reporting live, which both
        // defeats the 1007 exclusivity `resume_tui` re-establishes and leaks
        // motion events into the user's shell after spyc exits.
        f.write_str("\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1000l")
    }
    #[cfg(windows)]
    fn execute_winapi(&self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Whether the TERMINAL is currently in real mouse reporting — as distinct from
/// whether the user asked for it (`[mouse] capture` + the `:mouse` override).
///
/// A process-global rather than a field on `ViewState`, because two of the three
/// things that change this state run outside `App` and cannot reach its fields:
/// [`restore_terminal`] and the **panic hook**, which restores the terminal when
/// a panic on the UI thread ends the TUI ([`panic_ends_the_tui`]).
///
/// Every reader and writer runs on the UI thread: the writers take the `Tui`
/// the UI thread owns, the panic hook writes only for a panic on that thread,
/// and the readers are `App`'s. So a test build gives each thread its own
/// (libtest runs each test on a thread of its own), and one test driving the
/// loop can't turn another's capture off (#1460). Reached only through
/// [`record_mouse_capture`] and [`mouse_capture_is_on`], which a debug build
/// checks are called from one thread.
#[cfg(not(test))]
static MOUSE_CAPTURE_ON: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    static MOUSE_CAPTURE_ON: AtomicBool = const { AtomicBool::new(false) };
}

/// Record whether the terminal is in mouse reporting.
#[cfg(not(test))]
fn record_mouse_capture(on: bool) {
    on_the_flags_thread();
    MOUSE_CAPTURE_ON.store(on, Ordering::Relaxed);
}

/// In a debug build, that the flag is reached from one thread only, the one
/// that reached it first (the UI thread): the test build's per-thread flag
/// rests on it, and a debug `spyc` the integration tests run fails on a
/// reader or writer anywhere else. A release build checks nothing.
#[cfg(not(test))]
fn on_the_flags_thread() {
    #[cfg(debug_assertions)]
    {
        static FIRST: std::sync::OnceLock<std::thread::ThreadId> = std::sync::OnceLock::new();
        let here = std::thread::current().id();
        assert_eq!(
            *FIRST.get_or_init(|| here),
            here,
            "the mouse-capture flag reached off the thread that first reached it"
        );
    }
}

/// Record whether this test's terminal is in mouse reporting.
#[cfg(test)]
fn record_mouse_capture(on: bool) {
    MOUSE_CAPTURE_ON.with(|c| c.store(on, Ordering::Relaxed));
}

/// Whether the real terminal replied to the kitty keyboard-enhancement query
/// the probe makes at startup and on each attach (`ask`). Cached so
/// `suspend_tui`/`resume_tui` don't repeat that round-trip on every
/// `$EDITOR`/`;`/`$` handoff — a plain `AtomicBool` for the same
/// cross-function reason as `MOUSE_CAPTURE_ON`.
static KEYBOARD_ENHANCEMENT_SUPPORTED: AtomicBool = AtomicBool::new(false);

/// Read the terminal's actual mouse-reporting state. The `settle_mouse_mode`
/// reconcile compares this against what the user asked for.
#[cfg(not(test))]
pub fn mouse_capture_is_on() -> bool {
    on_the_flags_thread();
    MOUSE_CAPTURE_ON.load(Ordering::Relaxed)
}

/// This test's terminal's mouse-reporting state.
#[cfg(test)]
pub fn mouse_capture_is_on() -> bool {
    MOUSE_CAPTURE_ON.with(|c| c.load(Ordering::Relaxed))
}

/// Whether the terminal took the kitty keyboard flag at startup, so a
/// modified `Esc` (`Shift-Esc`) reaches spyc apart from a bare one.
pub fn keyboard_enhancement_supported() -> bool {
    KEYBOARD_ENHANCEMENT_SUPPORTED.load(Ordering::Relaxed)
}

/// Set the terminal-state flag WITHOUT touching the terminal — tests only.
///
/// Lets a unit test stand in for the executor / panic hook / `suspend_tui`, none
/// of which a test can drive (they need a real `Tui`).
#[cfg(test)]
pub fn set_mouse_capture_for_test(on: bool) {
    record_mouse_capture(on);
}

/// Serialize the tests that drive the mouse. [`MOUSE_CAPTURE_ON`] is each
/// test's own in a test build; the terminal's other flags those tests reach
/// (`KEYBOARD_ENHANCEMENT_SUPPORTED`, `KEY_EVENT_TYPES_ON`) are
/// process-wide.
///
/// `cargo test` runs tests on parallel threads, so without this they
/// clobber each other's setup — an intermittent failure that
/// depends on scheduling, which is the worst kind to chase (see the CI-only gix
/// index-lock flake for the same lesson). Recovers from a poisoned lock so one
/// failing test doesn't cascade into every other test in the group.
#[cfg(test)]
pub fn mouse_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The escape sequence [`set_mouse_capture`] emits for `capture`.
///
/// Extracted from the `execute!` so the exclusivity invariant is unit-testable:
/// `set_mouse_capture` takes `&mut Tui`, which no test can construct, so before
/// this the one rule the whole feature rests on — 1007 and 1000 are never both
/// enabled — had no test at all.
fn mouse_mode_seq(capture: bool) -> String {
    let mut s = String::new();
    if capture {
        let _ = crossterm::Command::write_ansi(&DisableAlternateScroll, &mut s);
        let _ = crossterm::Command::write_ansi(&EnableWheelReporting, &mut s);
    } else {
        let _ = crossterm::Command::write_ansi(&DisableWheelReporting, &mut s);
        let _ = crossterm::Command::write_ansi(&EnableAlternateScroll, &mut s);
    }
    s
}

/// Everything [`restore_terminal`] writes, precomputed at startup, and as
/// each terminal attaches, so the SIGTERM/SIGHUP handler can restore the
/// terminal with one `write`: outside tmux, then in it.
///
/// SPYC-TRAP(signal-teardown-precomputed): built here, never inside the
/// handler. A signal handler may only call async-signal-safe functions, and
/// building this calls into crossterm's formatting and asks whether the
/// terminal is tmux — neither is safe there. Nothing but `write` +
/// `tcsetattr` + `_exit` may run in the handler itself.
static RESTORE_SEQ: [std::sync::OnceLock<String>; 2] = [const { std::sync::OnceLock::new() }; 2];

/// Which of [`RESTORE_SEQ`] is the terminal's: the second in tmux, whose
/// title is popped through its passthrough. A session may go from one to the
/// other (#1864).
static RESTORE_IN_TMUX: AtomicBool = AtomicBool::new(false);

/// The pre-raw-mode terminal settings, captured before `enable_raw_mode`.
///
/// crossterm keeps its own copy but doesn't expose it, and `disable_raw_mode`
/// takes an internal lock — not usable from a handler.
static ORIGINAL_TERMIOS: std::sync::OnceLock<libc::termios> = std::sync::OnceLock::new();

/// The terminal on standard output, opened again for the signal teardown's
/// restore, non-blocking (`own_terminal`).
///
/// SPYC-TRAP(restore-write-never-waits): the teardown writes through this,
/// never standard output. A terminal that stopped reading takes what fits and
/// the handler goes on to its `_exit`; written to standard output, it waited
/// in the write, and a takeover's SIGTERM never ended a client whose terminal
/// had stalled (#2189).
static RESTORE_OUT: std::sync::OnceLock<std::os::fd::OwnedFd> = std::sync::OnceLock::new();

/// The line [`signal_terminate`] leaves on the terminal for a SIGTERM, built
/// with [`RESTORE_SEQ`]: `spyc attach`'s, which says why it ended (#2191).
static TERMINATED_SAYS: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Standard output's terminal opened again, non-blocking: a description of its
/// own, so the flag leaves standard output's, which the shell shares, as it
/// was. `None` when standard output is no terminal or its path can't be read.
fn own_terminal() -> Option<std::os::fd::OwnedFd> {
    use std::os::unix::fs::OpenOptionsExt;
    let out = io::stdout();
    if !rustix::termios::isatty(&out) {
        return None;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(terminal_path(&out)?)
        .ok()
        .map(Into::into)
}

/// Where the terminal `out` writes to is: its device's path.
#[cfg(target_os = "macos")]
fn terminal_path(out: &io::Stdout) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let path = rustix::fs::getpath(out).ok()?;
    Some(std::ffi::OsStr::from_bytes(path.as_bytes()).into())
}

/// Where the terminal `_out`, standard output, writes to is: its device's
/// path.
#[cfg(not(target_os = "macos"))]
fn terminal_path(_out: &io::Stdout) -> Option<std::path::PathBuf> {
    std::fs::read_link("/proc/self/fd/1").ok()
}

/// The escape sequence that undoes every mode spyc sets: what quit, a panic,
/// a signal and `^d` in spyc's own jar each write, so none can lack one. It
/// ends the synchronized update a frame may have left open.
///
/// A function so a test can read the bytes: `restore_terminal` takes `&mut
/// Tui`, which no test can construct.
fn terminal_restore_seq() -> String {
    use crossterm::Command as _;
    let mut s = String::new();
    // First: a spyc ended mid-frame leaves the terminal holding output until
    // its own timeout.
    let _ = crossterm::terminal::EndSynchronizedUpdate.write_ansi(&mut s);
    let _ = PopKeyboardEnhancementFlags.write_ansi(&mut s);
    let _ = LeaveAlternateScreen.write_ansi(&mut s);
    let _ = DisableBracketedPaste.write_ansi(&mut s);
    let _ = DisableAlternateScroll.write_ansi(&mut s);
    // Unconditional, matching the panic hook: cheap when capture was never on,
    // and a leaked `?1000h` spams the user's next shell with mouse reports.
    let _ = DisableWheelReporting.write_ansi(&mut s);
    let _ = ShowMousePointer.write_ansi(&mut s);
    let _ = crossterm::cursor::Show.write_ansi(&mut s);
    s.push_str(&term_title::pop_sequence());
    s
}

/// Set while spyc waits for its own jar at start (`pane::jar::session`): a
/// SIGTERM then stops that wait, which says where the jar is, and doesn't
/// end spyc in [`signal_terminate`].
static TERMINATE_STOPS_A_WAIT: AtomicBool = AtomicBool::new(false);

/// Leave SIGTERM to spyc's wait for its own jar, or take it back.
pub fn leave_terminate_to_a_wait(on: bool) {
    TERMINATE_STOPS_A_WAIT.store(on, Ordering::SeqCst);
}

/// How many `SIGINT`s have come: a `^c` typed while raw mode is off.
static INTERRUPTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// How many `^c` spyc has been sent as a signal, for a wait it ends (`App::far_left`).
pub fn interrupts() -> u32 {
    INTERRUPTS.load(Ordering::SeqCst)
}

/// Handler for SIGINT / SIGQUIT, which only counts the first. Replaces the
/// default "terminate-the-process" disposition so spyc can survive a stray
/// `^C` (or `^\`) that arrives while raw mode is off and the kernel
/// is generating signals from tty input.
// A handler, and not SIG_IGN, which children would inherit.
extern "C" fn signal_noop(sig: libc::c_int) {
    if sig == libc::SIGINT {
        // An atomic add, which a signal handler may do.
        INTERRUPTS.fetch_add(1, Ordering::SeqCst);
    }
}

/// Restore the terminal, then die, for signals that mean "terminate": SIGTERM
/// (`pkill spyc`, a service manager, an OOM-adjacent kill) and SIGHUP (the
/// terminal closed, or a logout).
///
/// Without this the default disposition kills spyc with no cleanup, handing the
/// shell back on the alt screen, in raw mode, and — since `[mouse] capture`
/// defaults on — with `?1000h` still armed, so every pointer move and click
/// emits escape garbage into the shell for the rest of the session.
///
/// The remote hosts' ssh masters end with it, first: each is in a session of
/// its own, which no hangup of the terminal reaches.
///
/// Async-signal-safe by construction: a signal to each master (one still being
/// started waited for, two seconds at most), two atomic reads, a `write` each of at most two strings built at startup
/// to a descriptor that never waits (`RESTORE_OUT`), one `tcsetattr`, the folder of each copy still running
/// removed (`fs::ops::take_away_running`), then `_exit`. No allocation, no locks, no stdio (`exit`
/// would run atexit handlers and flush buffers — neither is safe here).
extern "C" fn signal_terminate(sig: libc::c_int) {
    // A stop of spyc's wait for its own jar: signal-hook's handler calls this
    // one first, then hands the signal to that wait.
    if sig == libc::SIGTERM && TERMINATE_STOPS_A_WAIT.load(Ordering::SeqCst) {
        return;
    }
    crate::remote::own_session::end_from_a_signal_handler();
    // SAFETY: the only calls here are `write`, `tcsetattr`, `signal`, `alarm`,
    // `_exit` and those of `take_away_running`, all async-signal-safe. The statics are read-only by now; an
    // uninitialized one (signal before `setup_terminal`) just skips its step.
    unsafe {
        let in_tmux = RESTORE_IN_TMUX.load(Ordering::SeqCst);
        let out = RESTORE_OUT
            .get()
            .map_or(libc::STDOUT_FILENO, std::os::fd::AsRawFd::as_raw_fd);
        // Best-effort: a partial or failed write can't be retried safely, and
        // we're about to exit regardless.
        if let Some(seq) = RESTORE_SEQ[usize::from(in_tmux)].get() {
            libc::write(out, seq.as_ptr().cast::<libc::c_void>(), seq.len());
        }
        if let Some(said) = TERMINATED_SAYS.get().filter(|_| sig == libc::SIGTERM) {
            libc::write(out, said.as_ptr().cast::<libc::c_void>(), said.len());
        }
        if let Some(termios) = ORIGINAL_TERMIOS.get() {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, termios);
        }
        // The one step here that waits, on a copy and the disk it goes to: last, and
        // ended after a second, which another signal doesn't begin again.
        ENDED_BY.store(sig, Ordering::SeqCst);
        if !ENDED_IN_TIME.load(Ordering::SeqCst) {
            let late = signal_late as *const () as libc::sighandler_t;
            libc::signal(libc::SIGALRM, late);
            libc::alarm(1);
            ENDED_IN_TIME.store(true, Ordering::SeqCst);
        }
        crate::fs::ops::take_away_running();
        // 128 + signum is the shell's own convention for death by signal.
        libc::_exit(128 + sig);
    }
}

/// The signal [`signal_terminate`] ends spyc for.
static ENDED_BY: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
/// Set once the alarm that bounds [`signal_terminate`]'s wait is, and from the start
/// when a test asks for none (`fs::ops::untimed`).
static ENDED_IN_TIME: AtomicBool = AtomicBool::new(false);

/// `SIGALRM` once [`signal_terminate`] has waited long enough: die without the rest.
extern "C" fn signal_late(_: libc::c_int) {
    // SAFETY: `_exit` is async-signal-safe.
    unsafe { libc::_exit(128 + ENDED_BY.load(Ordering::SeqCst)) }
}

/// Install no-op handlers for SIGINT and SIGQUIT so spyc never dies
/// from a Ctrl+C / Ctrl+\ that wasn't intended for it, plus SIG_IGN
/// for SIGTTOU so the post-child `tcsetpgrp` restore succeeds.
///
/// **The bug this fixes:** spyc runs in raw mode, where the kernel's
/// tty signal generation (`ISIG`) is disabled and `^C` arrives as a
/// regular key event. But `p` → `$PAGER`, `v` → `$EDITOR`, and `;`
/// foreground commands all call `suspend_tui` first, which restores
/// canonical mode + `ISIG`. Now a `^C` from the tty driver is sent
/// as `SIGINT` to the *foreground process group* of the controlling
/// terminal — which is spyc's process group, since the child
/// inherited it. Both spyc and the child receive the signal:
///   - The child (less, vim) installs its own `SIGINT` handler at
///     startup and treats it as "interrupt current operation" (less
///     stops counting lines, vim cancels current input).
///   - spyc, with the default disposition, *terminates*. The tty
///     session leader exits, the kernel sends `SIGHUP` to remaining
///     foreground processes, less + sh die too. From the user's
///     perspective: "spyc died on ^C in less."
///
/// Fix: install a custom no-op handler for SIGINT (and SIGQUIT for
/// the same reason). spyc receives the signal, ignores it. Per
/// POSIX `execve(2)` semantics, custom handlers are reset to
/// `SIG_DFL` in the child, so the child receives the signal with
/// normal disposition and handles it correctly. (Pure `SIG_IGN`
/// would inherit across exec, breaking the child's signal handling.)
///
/// SIGTTOU is raised on a process not in the FG process group when
/// it calls `tcsetpgrp()`. We use `tcsetpgrp` to hand tty foreground
/// to/from children for `p` / `v` / `;` takeovers — the *restore*
/// call after the child exits comes from a process that's no longer
/// the FG group. POSIX `tcsetpgrp(3)` succeeds in that situation
/// only if SIGTTOU is **blocked or ignored**. A custom Rust handler
/// (signal-hook style) does NOT satisfy this: the kernel still
/// delivers SIGTTOU, the syscall returns `EINTR`, and the FG group
/// stays pointed at the dead child's group — leaving spyc unable to
/// read stdin without first being SIGTTIN'd. So we use raw `SIG_IGN`
/// here. An ignored signal stays ignored across exec, so it is put back at
/// its default before a program runs: a foreground child's in the child, once
/// it holds the terminal (`app::proc::take_terminal_in_child`, #1718), a
/// jarred program's by its jar (SPYC-TRAP `jar-program-ttou-default`). A tab
/// without a jar runs with it ignored.
pub fn install_signal_handlers() {
    // Here, since the handler can't ask.
    if crate::fs::ops::untimed() {
        ENDED_IN_TIME.store(true, Ordering::SeqCst);
    }
    // Signal handler installation is not exposed safely through `rustix` /
    // `signal-hook` for our exact need (SIG_IGN inheritance for SIGTTOU) — see
    // the function-level doc above.
    // SAFETY: each disposition is `SIG_IGN` or an `extern "C" fn(c_int)`, and
    // both handlers are async-signal-safe (see `signal_terminate`).
    unsafe {
        // libc::signal returns the previous handler; we don't care
        // about it. SIG_ERR ⇒ failure, but on a sane Unix this
        // doesn't fail for a regular handler install.
        let h = signal_noop as *const () as libc::sighandler_t;
        libc::signal(libc::SIGINT, h);
        libc::signal(libc::SIGQUIT, h);
        libc::signal(libc::SIGTTOU, libc::SIG_IGN);
        // SIGTERM / SIGHUP mean "terminate" and must not skip the terminal
        // restore — see `signal_terminate`.
        let t = signal_terminate as *const () as libc::sighandler_t;
        libc::signal(libc::SIGTERM, t);
        libc::signal(libc::SIGHUP, t);
    }
}

/// Take the terminal for the TUI. Nothing is asked of it here: the one probe
/// asks everything ([`ask_at_start`]).
pub fn setup_terminal() -> Result<Tui> {
    stash_restore();
    // `$NO_COLOR` is `ui::color_depth`'s to settle, not crossterm's.
    crossterm::style::force_color_output(true);

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        // Blank the buffer we just entered. On terminals that honour the alt
        // screen this is redundant (the alt buffer starts empty), but GNU
        // screen with `altscreen off` (macOS's bundled 4.00.03 default) ignores
        // `?1049h` and leaves us on the main buffer with the shell's content
        // still there. ratatui's first draw diffs against an all-blank previous
        // buffer, so it never emits cells for regions spyc keeps blank — the old
        // shell text bleeds through below the file list. `\x1b[2J` wipes it once;
        // no cursor read, so the SSH trap (see `force_full_repaint`) doesn't apply.
        Clear(ClearType::All),
        MoveTo(0, 0),
        EnableBracketedPaste,
        EnableAlternateScroll,
        HideMousePointer
    )?;
    // Save the current window title so we can restore it on quit.
    // Best-effort: terminals that don't implement xterm CSI 22;0t just
    // ignore it.
    let _ = term_title::push();
    // SPYC-TRAP(terminal-writes-through-term-out): from here on every write
    // to the terminal goes through the writer (`term_out`): one straight to
    // standard output can wait on a terminal that stopped reading, and lands
    // between a frame's bytes.
    let backend = CrosstermBackend::new(crate::term_out::TermOut::default());
    let terminal = Terminal::new(backend)?;
    Ok(terminal)
}

/// Stash what the signal teardown needs BEFORE the terminal is touched: the
/// pre-raw termios, and the restore string (built here because the handler may
/// not build it — see `signal_terminate`).
fn stash_restore() {
    let mut termios = std::mem::MaybeUninit::<libc::termios>::uninit();
    // SAFETY: `termios` is a writable `libc::termios`.
    if unsafe { libc::tcgetattr(libc::STDIN_FILENO, termios.as_mut_ptr()) } == 0 {
        // SAFETY: `tcgetattr` succeeded, so it filled `termios`.
        let _ = ORIGINAL_TERMIOS.set(unsafe { termios.assume_init() });
    }
    let in_tmux = named::in_tmux();
    let _ = RESTORE_SEQ[usize::from(in_tmux)].set(terminal_restore_seq());
    RESTORE_IN_TMUX.store(in_tmux, Ordering::SeqCst);
    if RESTORE_OUT.get().is_none()
        && let Some(fd) = own_terminal()
    {
        let _ = RESTORE_OUT.set(fd);
    }
}

/// `^d` in spyc's own jar: leave the terminal as it was before spyc, the way
/// quitting does, before the jar ends its client. The next attach sets every
/// mode again (`reattach`).
pub fn detach_reset(terminal: &mut Tui) -> Result<()> {
    use std::io::Write as _;
    record_mouse_capture(false);
    KEY_EVENT_TYPES_ON.store(false, Ordering::Relaxed);
    let out = terminal.backend_mut();
    out.write_all(terminal_restore_seq().as_bytes())?;
    out.flush()?;
    // In the terminal before the jar ends its client.
    crate::term_out::drain();
    Ok(())
}

/// `spyc attach`: a terminal showing a spyc through its jar is restored as
/// spyc restores its own when a signal ends it. A takeover ends the old client
/// with SIGTERM, and that terminal is then left as it was before, `said` on it.
pub fn restore_on_signal(said: &str) {
    let _ = TERMINATED_SAYS.set(format!("{said}\r\n"));
    stash_restore();
    install_signal_handlers();
}

/// Whether spyc's process group holds the terminal's foreground, so it may
/// set the terminal's modes and draw: not while a shell has it after an
/// outside stop, which hands it back with `fg`.
pub fn owns_foreground() -> bool {
    let Ok(tty) = crossterm_tty() else {
        return false;
    };
    rustix::termios::tcgetpgrp(&tty).is_ok_and(|pgrp| pgrp == rustix::process::getpgrp())
}

/// The terminal crossterm drives: standard input when it is one, else
/// `/dev/tty`.
fn crossterm_tty() -> io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::AsFd;
    let stdin = rustix::stdio::stdin();
    if rustix::termios::isatty(stdin) {
        return stdin.as_fd().try_clone_to_owned();
    }
    Ok(std::fs::File::open("/dev/tty")?.into())
}

/// Set the terminal raw, whatever crossterm believes, never by way of its line
/// mode: a line holds 4095 bytes on Linux, and the terminal drops what is
/// typed past them (#2620).
fn set_raw(tty: impl std::os::fd::AsFd) -> io::Result<()> {
    use rustix::termios::{OptionalActions, tcgetattr, tcsetattr};
    let mut modes = tcgetattr(&tty)?;
    modes.make_raw();
    tcsetattr(&tty, OptionalActions::Now, &modes)?;
    Ok(())
}

/// Take the terminal back after spyc was stopped from outside and continued
/// (`kill -STOP`, then the shell's `fg`). While spyc was stopped the shell
/// put the terminal in its own line mode, drew its own lines over spyc's
/// screen, and may have turned bracketed paste or the kitty keyboard flags
/// off: set them again, then repaint in full. crossterm's `enable_raw_mode`
/// does nothing while it believes raw mode is on, so spyc sets the modes
/// itself. The kitty flag is popped before it is pushed, so the stack
/// holds one of spyc's whatever the shell did to it. Mouse reporting and key
/// event types come back through their reconciles.
pub fn continued(terminal: &mut Tui) -> Result<()> {
    enable_raw_mode()?;
    set_raw(crossterm_tty()?)?;
    crate::pause::at_once_made("continued.modes");
    record_mouse_capture(false);
    KEY_EVENT_TYPES_ON.store(false, Ordering::Relaxed);
    let _ = execute!(terminal.backend_mut(), PopKeyboardEnhancementFlags);
    execute!(
        terminal.backend_mut(),
        EnterAlternateScreen,
        Clear(ClearType::All),
        MoveTo(0, 0),
        EnableBracketedPaste,
        DisableWheelReporting,
        EnableAlternateScroll
    )?;
    if KEYBOARD_ENHANCEMENT_SUPPORTED.load(Ordering::Relaxed) {
        let _ = execute!(
            terminal.backend_mut(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );
    }
    terminal.hide_cursor()?;
    force_full_repaint(terminal)?;
    Ok(())
}

/// A terminal attached to spyc's own jar (`pane::jar::session`). It may be
/// another emulator than the last, at another size, with another keyboard and
/// image protocol: set every mode again, probe it and repaint in full, as
/// `setup_terminal` did for the first. Mouse reporting and key event types
/// come back through their reconciles. The input reader must be parked, since
/// the probe reads the terminal's replies, and the terminal named
/// (`named::attached`). The image protocol it found is returned, `None` when
/// the probe couldn't be written, and what is known of its colours, asked for
/// `cli`, the `--color` spyc was given; and what was typed at it before it had
/// answered.
pub fn reattach(
    terminal: &mut Tui,
    cli: crate::config::ColorMode,
) -> Result<(
    Option<ratatui_image::picker::Picker>,
    crate::ui::color_depth::Hints,
    Vec<crossterm::event::Event>,
)> {
    stash_restore();
    record_mouse_capture(false);
    KEY_EVENT_TYPES_ON.store(false, Ordering::Relaxed);
    enable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        EnterAlternateScreen,
        Clear(ClearType::All),
        MoveTo(0, 0),
        EnableBracketedPaste,
        EnableAlternateScroll,
        HideMousePointer
    )?;
    let known = ask_at_start(true, cli);
    let _ = term_title::push();
    terminal.hide_cursor()?;
    force_full_repaint(terminal)?;
    Ok(known)
}

pub fn restore_terminal(terminal: &mut Tui) -> Result<()> {
    crate::stderr_capture::release();
    restore_screen(terminal)
}

/// [`restore_terminal`] for a terminal that was lost: standard error stays with
/// the run's log, since a print to a closed terminal panics (#2268).
pub fn restore_screen(terminal: &mut Tui) -> Result<()> {
    disable_raw_mode()?;
    // Pop the kitty keyboard enhancement flag (best-effort -- if
    // we never pushed it because the terminal didn't support it,
    // the pop is a no-op). Terminals that *do* support it leave
    // the flag set if we don't pop, which would affect any other
    // TUI started in the same shell session.
    use std::io::Write as _;
    let out = terminal.backend_mut();
    out.write_all(terminal_restore_seq().as_bytes())?;
    out.flush()?;
    // A terminal that has gone refuses it: known here, not by whichever write
    // comes next.
    crate::term_out::drain();
    record_mouse_capture(false);
    KEY_EVENT_TYPES_ON.store(false, Ordering::Relaxed);
    terminal.show_cursor()?;
    crate::term_out::drain();
    Ok(())
}

/// The input reader thread's name (`app::proc`): the panic hook knows it by
/// it, since its end ends the TUI.
pub const INPUT_READER: &str = "spyc-input-reader";

/// Whether a panic on `thread` takes the TUI down, so the panic hook restores
/// the terminal for the shell: only one on `ui`, the thread that runs the TUI.
/// spyc outlives a panic on any other thread, a worker's (noted for the loop to
/// show, and its task landing as stopped through `app::landing::spawn_worker`)
/// or a pane parser's (caught, and the parser rebuilt), so the terminal it is
/// drawing in must stay as it is.
pub fn panic_ends_the_tui(thread: std::thread::ThreadId, ui: std::thread::ThreadId) -> bool {
    thread == ui
}

thread_local! {
    /// Whether this thread runs the TUI: its panic ends spyc.
    static RUNS_THE_TUI: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Mark this thread as the one that runs the TUI, whose panic ends spyc.
pub fn this_thread_runs_the_tui() {
    RUNS_THE_TUI.set(true);
}

/// Whether a panic on this thread ends spyc: only one on the thread that runs
/// the TUI. spyc outlives any other: a worker's, caught by
/// `app::landing::spawn_worker`, a pane parser's, or a thread's that just
/// ends. The input reader's ends spyc through `App::end_loop`, which severs
/// the jars itself.
pub fn a_panic_here_ends_spyc() -> bool {
    on_the_first_thread()
}

/// Whether this is spyc's first thread, which runs the TUI, and by which
/// other spycs judge whether this one runs (`running::spyc_has_ended`).
pub fn on_the_first_thread() -> bool {
    RUNS_THE_TUI.get()
}

/// The panic hook's half of [`restore_terminal`]: it has no `Tui` to write
/// through, so it hands the writer its last bytes, after any frame a slow
/// terminal hasn't taken yet (#2209).
pub fn restore_on_panic() {
    // SPYC-TRAP(stderr-follows-the-screen): first, so the panic's message
    // reaches the terminal rather than the log.
    crate::stderr_capture::release();
    // Best-effort terminal restore — ignore errors. Mirror
    // `restore_terminal` so a crash doesn't leave the shell in raw mode,
    // on the alt screen, or — the two that were easy to miss here — with
    // the kitty keyboard-enhancement flag still pushed or alternate-scroll
    // still on. Both of those silently corrupt the next TUI / scroll-wheel
    // behaviour in the *same shell session*, long after the panic.
    let _ = disable_raw_mode();
    crate::term_out::last(terminal_restore_seq().as_bytes());
    // The flags follow the terminal, as `restore_terminal`'s do.
    record_mouse_capture(false);
    KEY_EVENT_TYPES_ON.store(false, Ordering::Relaxed);
}

/// Switch the terminal between 1007 alternate-scroll (wheel as arrow keys, native
/// selection intact) and real mouse reporting (`?1000h?1006h`).
///
/// The two are mutually exclusive on purpose — a terminal honouring both could
/// deliver one wheel tick twice, once as arrows and once as a mouse event — so
/// this always emits the disable of one alongside the enable of the other. Called
/// only from the `Effect::SetMouseMode` executor, which in turn is emitted only by
/// the reconcile in `App::settle_mouse_mode`.
pub fn set_mouse_capture(terminal: &mut Tui, capture: bool) -> Result<()> {
    use std::io::Write as _;
    // One write of the paired sequence (see `mouse_mode_seq`) so the disable and
    // the enable cannot be separated by a failure between two `execute!` calls.
    let seq = mouse_mode_seq(capture);
    terminal.backend_mut().write_all(seq.as_bytes())?;
    terminal.backend_mut().flush()?;
    // Record only on success: a failed write leaves the terminal in its previous
    // mode, and claiming otherwise is what makes the reconcile go quiet on a
    // state it never reached.
    record_mouse_capture(capture);
    Ok(())
}

/// Whether the terminal reports key repeats and releases (kitty flag 2) on
/// top of the disambiguation spyc pushed. A process-global for the reason
/// `MOUSE_CAPTURE_ON` is one: `suspend_tui` pops the entry it lives on.
static KEY_EVENT_TYPES_ON: AtomicBool = AtomicBool::new(false);

/// Whether the terminal is reporting key repeats and releases; the
/// `settle_key_event_types` reconcile compares this with what a pane wants.
pub fn key_event_types_on() -> bool {
    KEY_EVENT_TYPES_ON.load(Ordering::Relaxed)
}

/// The escape that sets the flags on the entry spyc pushed: disambiguation,
/// and with `on` key repeats and releases too.
fn key_event_types_seq(on: bool) -> String {
    let mut flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES;
    if on {
        flags |= KeyboardEnhancementFlags::REPORT_EVENT_TYPES;
    }
    // `CSI = flags ; 1 u` sets the top entry's flags rather than pushing one.
    format!("\x1b[={};1u", flags.bits())
}

/// Turn key repeat and release reports on or off. Called only from the
/// `Effect::SetKeyEventTypes` executor.
pub fn set_key_event_types(terminal: &mut Tui, on: bool) -> Result<()> {
    use std::io::Write as _;
    terminal
        .backend_mut()
        .write_all(key_event_types_seq(on).as_bytes())?;
    terminal.backend_mut().flush()?;
    KEY_EVENT_TYPES_ON.store(on, Ordering::Relaxed);
    Ok(())
}

/// Release the tty so a child process (editor, pager, shell) can own it,
/// without exposing the user's shell scrollback in the interim.
///
/// Key detail: we **stay in the alternate screen**. If we call
/// `LeaveAlternateScreen`, the terminal flips back to the main buffer for
/// the split second between our call and the child's own `smcup`, which
/// causes the "flash of old shell content" glitch. Instead, we blank our
/// alt screen and let the child's `smcup` reuse or stack on top of it.
pub fn suspend_tui(terminal: &mut Tui) -> Result<()> {
    // SPYC-TRAP(stderr-follows-the-screen): the child inherits fd 2, and its
    // errors belong on the screen it now owns.
    crate::stderr_capture::release();
    disable_raw_mode()?;
    // Pop the kitty keyboard-enhancement flag BEFORE the child can see any
    // input: left pushed, a plain `$SHELL` (or any program that doesn't
    // negotiate the protocol itself) receives CSI-u sequences for Ctrl+<key>
    // instead of the legacy C0 control bytes its line discipline expects —
    // Ctrl+C/Ctrl+D/Ctrl+\ silently stop generating SIGINT/EOF/SIGQUIT in the
    // child (#686). Unconditional and best-effort, matching `restore_terminal`:
    // a terminal that never had it pushed just ignores an unknown CSI.
    let _ = execute!(terminal.backend_mut(), PopKeyboardEnhancementFlags);
    // The pop took key repeats and releases with it; the reconcile asks again
    // once spyc is back.
    KEY_EVENT_TYPES_ON.store(false, Ordering::Relaxed);
    execute!(
        terminal.backend_mut(),
        Clear(ClearType::All),
        MoveTo(0, 0),
        DisableBracketedPaste,
        DisableAlternateScroll,
        // Hand the mouse to the child: `less`/`vim` set up their own reporting,
        // and leaving ours on would have both of us reading the same events.
        DisableWheelReporting,
    )?;
    // The child owns the mouse now. Clearing this is what makes
    // `settle_mouse_mode` reclaim it on the next iteration after we resume.
    record_mouse_capture(false);
    terminal.show_cursor()?;
    // The child writes to the terminal itself.
    crate::term_out::drain();
    Ok(())
}

/// Re-acquire the tty after the child has exited.
///
/// `EnterAlternateScreen` is idempotent on most terminals; sending it
/// here means that if the child's `rmcup` did drop us to the main screen
/// we bounce right back before anything is visible.
pub fn resume_tui(terminal: &mut Tui) -> Result<()> {
    crate::stderr_capture::reclaim();
    enable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        EnterAlternateScreen,
        // Wipe the child's leftover output. Without a working alt screen (old
        // GNU screen) the editor/pager we just returned from is still on the
        // main buffer; the `force_full_repaint` below only repaints spyc's
        // non-blank cells, so clear the rest here. See `setup_terminal`.
        Clear(ClearType::All),
        MoveTo(0, 0),
        EnableBracketedPaste,
        // Clear any reporting the child left behind BEFORE turning 1007 back on.
        // A child killed without resetting (SIGKILLed vim, a crashed TUI) hands
        // the tty back with its own 1000/1002/1003 still live; enabling 1007 on
        // top of that is the both-modes-on state the pairing exists to prevent,
        // and the terminal may then deliver one wheel tick twice.
        //
        // Resuming therefore comes back with mouse reporting OFF, deliberately:
        // `settle_mouse_mode` re-enables it on the next loop iteration if
        // `[mouse] capture` says so, which keeps one path deciding it.
        DisableWheelReporting,
        EnableAlternateScroll
    )?;
    // Re-push the kitty keyboard-enhancement flag `suspend_tui` popped, iff
    // the terminal answered the probe's query (`ask`, cached,
    // so no reply is awaited on every return). Only once back on the
    // alternate screen: a terminal keeps one flag stack per screen, and a
    // child that exits on the main screen (vim's `rmcup`) would otherwise
    // take the push there, where the login shell inherits it after spyc quits.
    if KEYBOARD_ENHANCEMENT_SUPPORTED.load(Ordering::Relaxed) {
        let _ = execute!(
            terminal.backend_mut(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );
    }
    terminal.hide_cursor()?;
    force_full_repaint(terminal)?;
    Ok(())
}

// SPYC-TRAP(cursor-read-ssh): do not "simplify" this back to
// `Terminal::clear()` — its `ESC[6n` cursor round-trip silently hangs/crashes
// the session, but only over SSH, so it passes every local test.
/// Clear the whole screen and force a full repaint on the next draw.
///
/// Avoids ratatui's `Terminal::clear()`, which does a `get_cursor_position()`
/// (`ESC[6n`) round-trip: over SSH the reply can exceed crossterm's timeout and
/// races the just-unparked input reader, failing with "cursor position could
/// not be read" and tearing the session down. `Terminal::resize()` to the
/// current size clears and forces a full repaint without reading the cursor.
pub fn force_full_repaint(terminal: &mut Tui) -> Result<()> {
    let area = ratatui::layout::Rect::from(terminal.size()?);
    terminal.resize(area)?;
    Ok(())
}

#[cfg(test)]
#[path = "terminal_probe_tests.rs"]
mod probe_tests;

#[cfg(test)]
mod mouse_reporting_tests {
    use super::{DisableWheelReporting, EnableWheelReporting};
    use crossterm::Command;

    fn ansi(cmd: &impl Command) -> String {
        let mut out = String::new();
        cmd.write_ansi(&mut out).expect("write to String");
        out
    }

    /// The bytes matter and are invisible in manual testing on a still pointer:
    /// `?1003h` (any-event motion) would wake the loop and mark a redraw on every
    /// pointer move, straight through the 0-dps-at-idle invariant — and you'd only
    /// notice by waving the mouse while watching the `A` overlay. `crossterm`'s own
    /// `EnableMouseCapture` emits it, which is exactly why spyc doesn't use that.
    ///
    /// **1002 is requested and 1003 is not**, which is not a fine distinction: 1002
    /// reports motion only while a button is held, so an untouched mouse generates
    /// nothing and the invariant is untouched. Asserting only "no motion modes"
    /// would have made drag support impossible to add without deleting the guard
    /// that matters.
    #[test]
    fn enable_asks_for_buttons_drags_and_sgr_but_never_any_event_motion() {
        let seq = ansi(&EnableWheelReporting);
        assert!(seq.contains("\x1b[?1000h"), "button reporting: {seq:?}");
        assert!(
            seq.contains("\x1b[?1002h"),
            "button-event tracking, for drags: {seq:?}"
        );
        assert!(seq.contains("\x1b[?1006h"), "SGR coordinates: {seq:?}");
        assert!(
            !seq.contains("1003"),
            "must never request ANY-EVENT motion (?1003h) — that is the idle \
             redraw storm: {seq:?}"
        );
    }

    /// A leaked `?1000h` silently breaks click-drag selection in the user's shell
    /// for the rest of the session, so the disable has to undo everything the
    /// enable asked for — this is the pair the panic hook and `restore_terminal`
    /// rely on.
    #[test]
    fn disable_undoes_every_mode_the_enable_set() {
        let disable = ansi(&DisableWheelReporting);
        for mode in ["1000", "1006"] {
            assert!(
                disable.contains(&format!("\x1b[?{mode}l")),
                "?{mode}l missing from {disable:?}"
            );
        }
        // Unwound in reverse, so a terminal tracking a mode stack pops cleanly.
        let sgr = disable.find("1006").expect("1006");
        let btn = disable.find("1000").expect("1000");
        assert!(sgr < btn, "expected 1006l before 1000l: {disable:?}");
    }

    /// The disable also clears 1002/1003, which spyc never *enables*.
    ///
    /// A foreground child (vim, htop) sets its own motion reporting; one killed
    /// without resetting hands the tty back with those still live. Clearing only
    /// our own pair would leave motion reporting on — which breaks the 1007
    /// exclusivity `resume_tui` re-establishes, and leaks motion events into the
    /// user's shell after spyc exits.
    #[test]
    fn disable_also_clears_a_childs_leftover_motion_reporting() {
        let disable = ansi(&DisableWheelReporting);
        for mode in ["1002", "1003"] {
            assert!(
                disable.contains(&format!("\x1b[?{mode}l")),
                "?{mode}l missing — a child's leaked motion mode would survive: {disable:?}"
            );
        }
    }

    /// **The invariant the whole feature rests on**, in both directions: DEC 1007
    /// (wheel-as-arrows) and DEC 1000 (real reporting) are never both enabled. A
    /// terminal honouring both delivers one wheel tick twice — once as arrow keys,
    /// once as a mouse event.
    ///
    /// Untestable before `mouse_mode_seq` was split out of `set_mouse_capture`,
    /// which takes `&mut Tui` — a type no unit test can construct. So the one rule
    /// that matters most had no coverage at all.
    #[test]
    fn the_two_modes_are_never_both_enabled() {
        // Enabling capture: 1007 off, 1000/1006 on.
        let on = super::mouse_mode_seq(true);
        assert!(on.contains("\x1b[?1007l"), "must disable 1007: {on:?}");
        assert!(on.contains("\x1b[?1000h"), "must enable 1000: {on:?}");
        assert!(!on.contains("\x1b[?1007h"), "must not enable 1007: {on:?}");

        // Disabling capture: the mirror.
        let off = super::mouse_mode_seq(false);
        assert!(off.contains("\x1b[?1000l"), "must disable 1000: {off:?}");
        assert!(off.contains("\x1b[?1007h"), "must enable 1007: {off:?}");
        assert!(
            !off.contains("\x1b[?1000h"),
            "must not enable 1000: {off:?}"
        );

        // Ordering: in each direction the disable precedes the enable, so there is
        // no instant with both modes live even for a terminal applying them
        // sequentially.
        assert!(
            on.find("1007l") < on.find("1000h"),
            "disable 1007 before enabling 1000: {on:?}"
        );
        assert!(
            off.find("1000l") < off.find("1007h"),
            "disable 1000 before enabling 1007: {off:?}"
        );
    }

    /// Neither direction may request ANY-EVENT motion — the `?1003h` redraw storm
    /// is invisible on a still pointer, so only a byte assertion catches it.
    ///
    /// `?1002h` (motion only while a button is held) is expected when enabling and
    /// absent when disabling.
    #[test]
    fn neither_direction_requests_any_event_motion() {
        for capture in [true, false] {
            let seq = super::mouse_mode_seq(capture);
            assert!(
                !seq.contains("1003h"),
                "capture={capture} must not request ?1003h: {seq:?}"
            );
        }
        assert!(
            super::mouse_mode_seq(true).contains("1002h"),
            "enabling capture must ask for drags"
        );
        assert!(
            !super::mouse_mode_seq(false).contains("1002h"),
            "disabling capture must not enable anything"
        );
    }

    /// The SIGTERM/SIGHUP restore must undo every mode `setup_terminal` set.
    ///
    /// This is the byte-level contract of a path no test can drive end-to-end
    /// (it ends in `_exit`), and the leak it prevents is invisible until you're
    /// back in your shell with the mouse spewing escapes.
    #[test]
    fn signal_restore_undoes_every_mode_setup_enabled() {
        let seq = super::terminal_restore_seq();
        for (mode, why) in [
            ("\x1b[?1049l", "leave the alt screen"),
            ("\x1b[?2004l", "disable bracketed paste"),
            ("\x1b[?1007l", "disable alternate scroll"),
            ("\x1b[?1000l", "disable mouse reporting"),
            ("\x1b[?1002l", "disable drag reporting"),
            ("\x1b[?1006l", "disable SGR coordinates"),
            ("\x1b[?25h", "show the cursor"),
            ("\x1b[>0p", "show the mouse pointer"),
            ("\x1b[23;0t", "pop the window title"),
        ] {
            assert!(
                seq.contains(mode),
                "restore must {why} ({mode:?} missing): {seq:?}"
            );
        }
    }

    /// The fixed reset the attach client writes (`crates/spyc-jar/src/attach.rs`
    /// `RESET`), read from its source: spyc's test can't name a private
    /// constant of the jar's crate.
    fn attach_client_reset() -> String {
        let src = include_str!("../crates/spyc-jar/src/attach.rs");
        let literal = src
            .split_once("const RESET: &[u8] =")
            .expect("attach.rs has RESET")
            .1
            .split_once("b\"")
            .expect("RESET is a byte string")
            .1
            .split_once('"')
            .expect("RESET ends")
            .0;
        literal.replace("\\x1b", "\x1b")
    }

    /// What a spyc prints once it has left its screen stays, the attach
    /// client's own reset and last line after it: a terminal puts the cursor
    /// back where it was before the alternate screen each time that is left,
    /// though it was left already (#2192). A spyc that died on it leaves the
    /// client to do so, and the line goes where the shell was.
    #[test]
    fn the_attach_clients_last_line_goes_below_what_spyc_printed_last() {
        use crate::pane::engine::{Engine as _, TerminalScreen as _};
        let last = "[the program exited]\r\n";
        let shown = |ended: &str| {
            let mut screen = crate::pane::PaneEngine::new(6, 60, 100);
            screen.process(b"$ spyc attach\r\n\x1b[?1049h\x1b[4;9Hspyc's screen");
            screen.process(ended.as_bytes());
            screen.process(attach_client_reset().as_bytes());
            screen.process(last.as_bytes());
            screen.screen().contents()
        };
        let quit = format!("{}session SAGE moved\r\n", super::terminal_restore_seq());
        assert_eq!(
            shown(&quit).trim_end(),
            "$ spyc attach\nsession SAGE moved\n[the program exited]"
        );
        assert_eq!(
            shown("").trim_end(),
            "$ spyc attach\n[the program exited]",
            "a spyc that died on its screen"
        );
    }

    /// Every mode spyc sets on its terminal, each as the bytes that set it:
    /// the commands this file's production half names (a new one fails until
    /// it is placed here), the reconciles' strings, the title push, a hidden
    /// cursor, and the synchronized update every frame opens (`app::run`).
    fn modes_spyc_sets() -> Vec<String> {
        let production = crate::guard_support::production_half(include_str!("terminal.rs"));
        let named =
            regex::Regex::new(r"\b(Enter\w+|Enable\w+|Hide\w+|Push\w+|Begin\w+)\b").unwrap();
        let mut sets = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for line in production.lines() {
            let code = line.split("//").next().unwrap_or_default();
            if code.contains("struct ")
                || code.contains(" for ")
                || code.trim_start().starts_with("use ")
            {
                continue;
            }
            for m in named.find_iter(code) {
                seen.insert(m.as_str().to_string());
            }
        }
        assert!(
            !seen.is_empty(),
            "no mode found: the scan reads the wrong text"
        );
        for name in &seen {
            let s = match name.as_str() {
                "EnterAlternateScreen" => ansi(&super::EnterAlternateScreen),
                "EnableBracketedPaste" => ansi(&super::EnableBracketedPaste),
                "EnableAlternateScroll" => ansi(&super::EnableAlternateScroll),
                "EnableWheelReporting" => ansi(&EnableWheelReporting),
                "HideMousePointer" => ansi(&super::HideMousePointer),
                "PushKeyboardEnhancementFlags" => ansi(&super::PushKeyboardEnhancementFlags(
                    super::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES,
                )),
                other => panic!("{other} sets a mode this test doesn't know: place it here"),
            };
            sets.push(s);
        }
        sets.push(super::mouse_mode_seq(true));
        sets.push(super::mouse_mode_seq(false));
        sets.push(super::key_event_types_seq(true));
        sets.push("\x1b[22;0t".into());
        sets.push(ansi(&crossterm::cursor::Hide));
        sets.push(ansi(&crossterm::terminal::BeginSynchronizedUpdate));
        assert!(
            include_str!("app/run.rs").contains("BeginSynchronizedUpdate"),
            "premise: each frame opens a synchronized update"
        );
        sets
    }

    /// What undoes the escape `set`, one per mode it sets.
    fn undoes(set: &str) -> Vec<String> {
        let private = regex::Regex::new(r"\x1b\[\?(\d+)([hl])").unwrap();
        let mut undo: Vec<String> = private
            .captures_iter(set)
            .filter(|c| &c[2] == "h" || &c[1] == "25")
            .map(|c| {
                let back = if &c[2] == "h" { "l" } else { "h" };
                format!("\x1b[?{}{back}", &c[1])
            })
            .collect();
        if set.contains("\x1b[>1p") {
            undo.push("\x1b[>0p".into());
        }
        if set.contains("22;0t") {
            undo.push("23;0t".into());
        }
        undo
    }

    /// #1445: spyc's restore string and the attach client's fixed reset each
    /// end a synchronized update and undo every mode spyc sets, and each pops
    /// the one kitty keyboard entry spyc pushes, no more: a pop of ten takes
    /// the shell's entries with it.
    #[test]
    fn every_restore_undoes_every_mode_spyc_sets() {
        let sets = modes_spyc_sets();
        let pops = regex::Regex::new(r"\x1b\[<(\d*)u").unwrap();
        let mut missing = Vec::new();
        for (what, restore) in [
            ("spyc's restore", super::terminal_restore_seq()),
            ("the attach client's reset", attach_client_reset()),
        ] {
            for set in &sets {
                for undo in undoes(set) {
                    if !restore.contains(&undo) {
                        missing.push(format!("{what} lacks {undo:?} (undoing {set:?})"));
                    }
                }
            }
            let popped: Vec<String> = pops
                .captures_iter(&restore)
                .map(|c| c[1].to_string())
                .collect();
            // Each screen keeps its own kitty keyboard stack, and spyc pushes
            // on the alternate one: popped after leaving it, the pop takes the
            // shell's entry on the main screen and leaves spyc's.
            if let (Some(pop), Some(leave)) = (pops.find(&restore), restore.find("\x1b[?1049l"))
                && pop.start() > leave
            {
                missing.push(format!(
                    "{what} pops the kitty entry after leaving the alternate screen"
                ));
            }
            if popped != ["1"] && popped != [""] {
                missing.push(format!(
                    "{what} pops kitty entries {popped:?}, not the one spyc pushes"
                ));
            }
        }
        assert!(missing.is_empty(), "{missing:#?}");
    }

    /// Every path that gives the terminal back writes the one restore string
    /// (#1445): quit, a panic, a signal and `^d` in spyc's own jar.
    #[test]
    fn every_restore_path_writes_the_one_restore_string() {
        let production = crate::guard_support::production_half(include_str!("terminal.rs"));
        let mut wrong = Vec::new();
        for f in [
            "pub fn restore_screen(",
            "pub fn restore_on_panic(",
            "pub fn detach_reset(",
            "fn stash_restore(",
        ] {
            let body = production
                .split_once(f)
                .unwrap_or_else(|| panic!("{f} exists"))
                .1
                // `\u{7d}` is a closing brace, written so: one in the text
                // would end this module early for `production_half`, which
                // counts braces.
                .split_once("\n\u{7d}\n")
                .expect("its body ends")
                .0;
            if !body.contains("terminal_restore_seq()") {
                wrong.push(f);
            }
        }
        assert!(
            wrong.is_empty(),
            "these restore by a list of their own: {wrong:?}"
        );
    }

    /// The restore must not *enable* anything. `restore_terminal` deliberately
    /// omits `EnableAlternateScroll` (unlike `mouse_mode_seq(false)`, which is
    /// re-arming a live session) — spyc is exiting, so leaving 1007 on would
    /// hand the shell a wheel that still emits arrow keys.
    #[test]
    fn signal_restore_enables_nothing() {
        let seq = super::terminal_restore_seq();
        for enable in [
            "1000h", "1002h", "1003h", "1006h", "1007h", "1049h", "2004h",
        ] {
            assert!(
                !seq.contains(enable),
                "restore must not enable ?{enable}: {seq:?}"
            );
        }
    }

    /// True when `banned` appears in `src` outside a comment.
    ///
    /// The whole-file exemption this replaces existed so `lib.rs` could *name*
    /// the constant in prose — at the cost of blinding the guard to the only file
    /// holding `setup_terminal` / `restore_terminal` / `resume_tui`, the three
    /// places that could reintroduce the storm. Ignoring comments keeps the prose
    /// and the coverage.
    fn code_mentions(src: &str, banned: &str) -> bool {
        src.lines()
            .map(|line| {
                if line.trim_start().starts_with("//") {
                    return "";
                }
                line.split_once("//").map_or(line, |(code, _)| code)
            })
            .any(|code| code.contains(banned))
    }

    /// Source-scan guard: nothing in `src/` may use crossterm's own
    /// `EnableMouseCapture`.
    ///
    /// The byte tests above only cover the structs spyc defines. `EnableMouseCapture`
    /// emits `?1000h ?1002h ?1003h ?1015h ?1006h` — the motion modes included — so
    /// one convenient-looking call anywhere (`setup_terminal`, `resume_tui`, a future
    /// feature) reintroduces the redraw storm while every existing test still passes.
    /// It reads as the obvious API to reach for, which is exactly why this is a
    /// guard and not a comment.
    #[test]
    fn production_code_never_uses_crossterms_mouse_capture() {
        use std::path::{Path, PathBuf};

        // Assembled so this test's own source doesn't trip the scan.
        let banned = ["Enable", "MouseCapture"].concat();

        fn scan(dir: &Path, banned: &str, offenders: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).expect("read src dir") {
                let path = entry.expect("dir entry").path();
                if path.is_dir() {
                    scan(&path, banned, offenders);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let src = std::fs::read_to_string(&path).expect("read .rs");
                    if code_mentions(&src, banned) {
                        offenders.push(path);
                    }
                }
            }
        }

        let mut offenders = Vec::new();
        scan(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &banned,
            &mut offenders,
        );
        // Built from `banned` rather than spelled out: this line is code, and the
        // scan is now honest enough to flag its own failure message.
        assert!(
            offenders.is_empty(),
            "crossterm's {banned} emits ?1003h (any-motion) — use \
             EnableWheelReporting instead. Offenders: {offenders:?}"
        );
    }

    /// The guard above has to survive its own exemption being needed.
    ///
    /// It previously dropped every file named `lib.rs`, so the prose reference in
    /// `EnableWheelReporting`'s doc comment could coexist with it — at the cost of
    /// blinding it to `setup_terminal`, `restore_terminal` and `resume_tui`, which
    /// lived in that file then and live in this one now. Injecting the call there
    /// and watching the guard stay green is how that was found, so the injection
    /// is the test.
    #[test]
    fn the_capture_guard_sees_code_in_the_file_that_sets_the_terminal_up() {
        let banned = ["Enable", "MouseCapture"].concat();
        let src = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/terminal.rs"),
        )
        .expect("read terminal.rs");

        // As it stands: named in prose, so a naive substring scan flags it...
        assert!(
            src.contains(&banned),
            "this file is supposed to mention it in prose"
        );
        // ...but the scan the guard actually uses does not.
        assert!(
            !code_mentions(&src, &banned),
            "a comment must not read as a violation"
        );
        // And a real call in this file does.
        let injected = format!("    execute!(out, {banned})?;\n");
        assert!(
            code_mentions(&injected, &banned),
            "an actual call must be caught wherever it lives"
        );
        // Including one with a trailing comment, the shape a scan splitting on
        // `//` could drop.
        assert!(code_mentions(
            &format!("    execute!(out, {banned})?; // needed for X\n"),
            &banned
        ));
    }
}

#[cfg(test)]
mod keyboard_enhancement_tests {
    /// #686: a `$`/`;`/`$EDITOR` handoff must leave the child's own Ctrl+C /
    /// Ctrl+D / Ctrl+\ working. Left pushed, those arrive as kitty-protocol
    /// CSI-u sequences instead of the C0 bytes a plain shell's line discipline
    /// expects, so SIGINT/EOF/SIGQUIT silently stop firing in the child —
    /// `suspend_tui`/`resume_tui` had no coverage of this at all before, the
    /// same gap `the_two_modes_are_never_both_enabled`'s own doc comment
    /// names for the mouse-mode pair. `&mut Tui` still can't be unit-built, so
    /// this scans the source instead of calling the functions.
    #[test]
    fn suspend_pops_and_resume_conditionally_repushes_the_flag() {
        let production = crate::guard_support::production_half(include_str!("terminal.rs"));
        let suspend_body = production
            .split_once("pub fn suspend_tui(")
            .expect("suspend_tui exists")
            .1
            .split_once("pub fn resume_tui(")
            .expect("resume_tui exists")
            .0;
        assert!(
            suspend_body.contains("PopKeyboardEnhancementFlags"),
            "suspend_tui must unconditionally pop the flag before the child \
             can see any input: {suspend_body:?}"
        );
        let resume_body = production
            .split_once("pub fn resume_tui(")
            .expect("resume_tui exists")
            .1;
        assert!(
            resume_body.contains("PushKeyboardEnhancementFlags")
                && resume_body.contains("KEYBOARD_ENHANCEMENT_SUPPORTED"),
            "resume_tui must re-push the flag, gated on the cached support \
             bit from the probe's query: {resume_body:?}"
        );
    }

    /// A terminal keeps one keyboard-flag stack per screen (the kitty spec;
    /// ghostty's `Screen.kitty_keyboard`), and a child such as vim leaves on
    /// the main screen. A push written before `EnterAlternateScreen` lands on
    /// the main screen's stack: spyc runs without the flag, and once it quits
    /// the login shell keeps it, so Ctrl+C and Ctrl+D stop working there.
    #[test]
    fn resume_pushes_the_flag_onto_the_alt_screen() {
        let production = crate::guard_support::production_half(include_str!("terminal.rs"));
        let body: String = production
            .split_once("pub fn resume_tui(")
            .expect("resume_tui exists")
            .1
            .split_once("\n}\n")
            .expect("resume_tui ends")
            .0
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let at = |needle: &str| {
            body.find(needle)
                .unwrap_or_else(|| panic!("resume_tui names {needle}: {body}"))
        };
        let alt = at("EnterAlternateScreen");
        let gate = at("KEYBOARD_ENHANCEMENT_SUPPORTED");
        let push = at("PushKeyboardEnhancementFlags");
        assert!(
            alt < gate && gate < push,
            "resume_tui must re-enter the alternate screen, then push the flag \
             if the terminal supports it: {body}"
        );
    }
}

#[cfg(test)]
mod key_event_types_tests {
    /// Repeats and releases are set on the entry spyc pushed, never pushed as
    /// their own: the one pop on suspend or quit takes them away with it.
    #[test]
    fn key_reports_are_set_on_the_entry_spyc_pushed() {
        assert_eq!(super::key_event_types_seq(true), "\x1b[=3;1u");
        assert_eq!(super::key_event_types_seq(false), "\x1b[=1;1u");
    }

    /// The pop on suspend takes the reports with it, so spyc must not go on
    /// believing they're on: the reconcile asks again once it's back.
    #[test]
    fn suspend_forgets_the_key_reports() {
        let production = crate::guard_support::production_half(include_str!("terminal.rs"));
        let suspend_body = production
            .split_once("pub fn suspend_tui(")
            .expect("suspend_tui exists")
            .1
            .split_once("pub fn resume_tui(")
            .expect("resume_tui exists")
            .0;
        assert!(
            suspend_body.contains("KEY_EVENT_TYPES_ON.store(false"),
            "{suspend_body}"
        );
    }
}

#[cfg(test)]
mod panic_tests {
    use super::panic_ends_the_tui;

    /// A worker thread's panic, which spyc survives, leaves the terminal as it
    /// is: only a panic on the UI thread ends the TUI and restores it.
    #[test]
    fn only_a_panic_on_the_ui_thread_ends_the_tui() {
        let ui = std::thread::current().id();
        assert!(panic_ends_the_tui(ui, ui));
        let on_a_worker =
            std::thread::spawn(move || panic_ends_the_tui(std::thread::current().id(), ui))
                .join()
                .unwrap();
        assert!(
            !on_a_worker,
            "a worker's panic must leave the terminal alone"
        );
    }
}

#[cfg(test)]
mod capture_per_test_tests {
    use super::{mouse_capture_is_on, set_mouse_capture_for_test};

    /// A test's mouse-capture state is its own. libtest runs tests on parallel
    /// threads, and one that drives the loop records the state its own test
    /// terminal took, while spyc drops another test's mouse events whenever
    /// capture reads off (#1460: the HUD double-click test, its capture turned
    /// off by a test that ran the loop without the lock).
    #[test]
    fn another_tests_mouse_capture_never_reaches_this_one() {
        let _lock = crate::mouse_test_lock();
        set_mouse_capture_for_test(true);
        std::thread::spawn(|| set_mouse_capture_for_test(false))
            .join()
            .unwrap();
        let seen = mouse_capture_is_on();
        set_mouse_capture_for_test(false);
        assert!(seen, "another test's terminal state reached this one");
    }

    /// Where `MOUSE_CAPTURE_ON` is named in `src`, the file `path`: the
    /// function each use is in (a method as `a method, name`), `its
    /// definition` for the `static` and the `thread_local!` that declare it,
    /// or `outside any function`. A use inside a macro's tokens counts.
    fn capture_flag_uses(path: &str, src: &str) -> Vec<String> {
        use syn::visit::Visit;
        const NAME: &str = "MOUSE_CAPTURE_ON";
        struct Uses {
            path: String,
            within: Option<String>,
            found: Vec<String>,
        }
        impl Uses {
            fn note(&mut self, what: Option<&str>) {
                let at = what
                    .map(str::to_string)
                    .or_else(|| self.within.clone())
                    .unwrap_or_else(|| "outside any function".into());
                self.found.push(format!("{}: {at}", self.path));
            }
            fn tokens(&mut self, tokens: proc_macro2::TokenStream, what: Option<&str>) {
                for token in tokens {
                    match token {
                        proc_macro2::TokenTree::Ident(i) if i == NAME => self.note(what),
                        proc_macro2::TokenTree::Group(g) => self.tokens(g.stream(), what),
                        _ => {}
                    }
                }
            }
            fn inside(&mut self, name: String, visit: impl FnOnce(&mut Self)) {
                let outer = self.within.replace(name);
                visit(self);
                self.within = outer;
            }
        }
        impl<'a> Visit<'a> for Uses {
            fn visit_item_fn(&mut self, f: &'a syn::ItemFn) {
                self.inside(f.sig.ident.to_string(), |s| syn::visit::visit_item_fn(s, f));
            }
            fn visit_impl_item_fn(&mut self, f: &'a syn::ImplItemFn) {
                self.inside(format!("a method, {}", f.sig.ident), |s| {
                    syn::visit::visit_impl_item_fn(s, f);
                });
            }
            fn visit_trait_item_fn(&mut self, f: &'a syn::TraitItemFn) {
                self.inside(format!("a method, {}", f.sig.ident), |s| {
                    syn::visit::visit_trait_item_fn(s, f);
                });
            }
            fn visit_item_static(&mut self, s: &'a syn::ItemStatic) {
                if s.ident == NAME && self.within.is_none() {
                    self.note(Some("its definition"));
                    self.visit_expr(&s.expr);
                } else {
                    syn::visit::visit_item_static(self, s);
                }
            }
            fn visit_macro(&mut self, m: &'a syn::Macro) {
                let defines = m.path.is_ident("thread_local") && self.within.is_none();
                self.tokens(m.tokens.clone(), defines.then_some("its definition"));
            }
            fn visit_ident(&mut self, i: &'a proc_macro2::Ident) {
                if i == NAME {
                    self.note(None);
                }
            }
        }
        let file = syn::parse_file(src).unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut uses = Uses {
            path: path.to_string(),
            within: None,
            found: Vec::new(),
        };
        uses.visit_file(&file);
        uses.found
    }

    /// The guard's reading: each way to reach the flag is found where it is
    /// (#1460).
    #[test]
    fn every_reach_of_the_capture_flag_is_found() {
        for (path, src, want) in [
            (
                "src/terminal.rs",
                "fn f() { MOUSE_CAPTURE_ON.store(true, Ordering::SeqCst); }",
                "src/terminal.rs: f",
            ),
            (
                "src/terminal.rs",
                "impl Command for HideMousePointer { fn write_ansi(&self) { \
                 MOUSE_CAPTURE_ON.store(false, Ordering::SeqCst); } }",
                "src/terminal.rs: a method, write_ansi",
            ),
            (
                "src/terminal.rs",
                "fn keyboard_enhancement_supported() -> bool { \
                 debug_assert!(MOUSE_CAPTURE_ON.load(Ordering::SeqCst) || true); true }",
                "src/terminal.rs: keyboard_enhancement_supported",
            ),
            (
                "src/terminal/image_probe.rs",
                "fn f() { super::MOUSE_CAPTURE_ON.store(true, Ordering::SeqCst); }",
                "src/terminal/image_probe.rs: f",
            ),
            (
                "src/terminal.rs",
                "static PEEK: fn() -> bool = || MOUSE_CAPTURE_ON.load(Ordering::SeqCst);",
                "src/terminal.rs: outside any function",
            ),
            (
                "src/terminal.rs",
                "static MOUSE_CAPTURE_ON: AtomicBool = AtomicBool::new(false);",
                "src/terminal.rs: its definition",
            ),
            (
                "src/terminal.rs",
                "thread_local! { static MOUSE_CAPTURE_ON: AtomicBool = const { AtomicBool::new(false) }; }",
                "src/terminal.rs: its definition",
            ),
        ] {
            assert_eq!(
                capture_flag_uses(path, src),
                vec![want.to_string()],
                "{src}"
            );
        }
    }

    /// Every access of the capture flag goes through its two helpers, which
    /// give each test its own; one direct access would make it process-wide in
    /// tests again (#1460). The static is private to terminal.rs, but its child
    /// modules reach it too, so every file under `src` that names it is read.
    /// Fails closed: it must read the code, find the two definitions, and find
    /// both helpers' accesses.
    #[test]
    fn the_capture_flag_is_reached_only_through_its_helpers() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut dirs = vec![root.join("src")];
        let (mut scanned, mut found) = (0, Vec::new());
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                scanned += 1;
                let text = std::fs::read_to_string(&path).unwrap();
                if text.contains("MOUSE_CAPTURE_ON") {
                    let rel = path.strip_prefix(root).unwrap().display().to_string();
                    found.extend(capture_flag_uses(&rel, &text));
                }
            }
        }
        assert!(
            scanned > 100,
            "premise: the scan reads the code ({scanned} files)"
        );
        let named = |what: &str| {
            found
                .iter()
                .filter(|f| *f == &format!("src/terminal.rs: {what}"))
                .count()
        };
        assert_eq!(
            named("its definition"),
            2,
            "the static and the thread_local!: {found:?}"
        );
        for helper in ["record_mouse_capture", "mouse_capture_is_on"] {
            assert!(
                named(helper) > 0,
                "premise: the scan finds {helper}'s access: {found:?}"
            );
        }
        let elsewhere: Vec<_> = found
            .iter()
            .filter(|f| {
                !matches!(
                    f.as_str(),
                    "src/terminal.rs: its definition"
                        | "src/terminal.rs: record_mouse_capture"
                        | "src/terminal.rs: mouse_capture_is_on"
                )
            })
            .collect();
        assert!(
            elsewhere.is_empty(),
            "MOUSE_CAPTURE_ON reached outside its helpers: {elsewhere:?}"
        );
    }
}

#[cfg(test)]
mod set_raw_tests {
    use rustix::fs::{Mode, OFlags};
    use rustix::pty::OpenptFlags;
    use rustix::termios::{LocalModes, tcgetattr};

    /// #2620: what was typed before spyc sets its terminal's modes is still
    /// there to read after.
    #[test]
    fn what_was_typed_before_the_terminal_is_raw_is_kept() {
        let master = rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        rustix::pty::grantpt(&master).unwrap();
        rustix::pty::unlockpt(&master).unwrap();
        let name = rustix::pty::ptsname(&master, Vec::new()).unwrap();
        let flags = OFlags::RDWR | OFlags::NOCTTY;
        let tty = rustix::fs::open(name.as_c_str(), flags, Mode::empty()).unwrap();
        rustix::io::write(&master, b"typed\n").unwrap();
        crate::patience::until(
            "the terminal has it",
            std::time::Duration::from_millis(5),
            || rustix::io::ioctl_fionread(&tty).unwrap() == 6,
        );
        super::set_raw(&tty).unwrap();
        let local = tcgetattr(&tty).unwrap().local_modes;
        assert!(!local.contains(LocalModes::ICANON), "not raw");
        assert_eq!(rustix::io::ioctl_fionread(&tty).unwrap(), 6);
    }
}
