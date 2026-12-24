//! Process I/O machinery for the event loop: the parkable crossterm
//! input-reader thread (`ReaderHandle` / `spawn_input_reader`) and the
//! TUI-teardown foreground-exec runner (`ForegroundExec` /
//! `run_child_in_foreground`). Moved verbatim from `app/mod.rs` (800-LoC
//! campaign). And a terminal attaching to spyc's own jar, which is set up with
//! the reader parked as a foreground child's return is (`settle_own_jar`).

use std::time::Duration;

use anyhow::Result;
use crossterm::event::{self, Event, MouseEventKind};

use crate::spyc_debug;
use crate::{Tui, resume_tui, suspend_tui};

use super::subshell_banner;
use super::{Message, Wake};

/// `tui.input`: in a debug build, the reader's panic at the first F12 it
/// reads, when `SPYC_PANIC_AT` asks.
fn f12_panic_point(ev: &Event) {
    if matches!(ev, Event::Key(k) if k.code == event::KeyCode::F(12)) {
        spyc_jar::panic_at::reached(spyc_jar::panic_at::Point::TuiInput);
    }
}

/// Owns the parkable crossterm input-reader thread (MVU Phase 1). The
/// reader becomes the SOLE caller of `event::poll`/`event::read`. Modelled
/// on `ParserWorker` (src/pane/mod.rs): a stop flag set on `Drop`, then
/// `unpark` + `join`. See `docs/MVU_PLAN.md` Phase 1 for the
/// park/ack/drain handshake the executor below relies on.
pub(super) struct ReaderHandle {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) park: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) acked: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) reader_done: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) read_err: std::sync::mpsc::Receiver<std::io::Error>,
    pub(super) handle: Option<std::thread::JoinHandle<()>>,
    /// The watch that tells of the terminal's close in the reader's stead
    /// (#2242), `None` where it couldn't start; it ends with the handle.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    _close_watch: Option<crate::terminal::close_watch::CloseWatch>,
}

impl ReaderHandle {
    /// Stop the reader without waiting for it, when the terminal is lost.
    /// A closed terminal reads as its end of file, on Linux as on macOS, and
    /// crossterm 0.29 reads again for ever rather than report it, as it does
    /// a failed read: that reader never comes back to its stop flag, and a
    /// join would hold spyc, its jars kept but itself never gone, until a
    /// `SIGHUP`. spyc ends straight after.
    pub(super) fn let_go(mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        drop(self.handle.take());
    }

    /// How long a stop waits for the reader's end. One that hears no bell is
    /// left behind: spyc's own end, or the program it becomes, ends it.
    const STOPS_WITHIN: Duration = Duration::from_secs(2);

    /// Stop the reader, and wait `bound` at most for its end: whether it has
    /// ended.
    fn stop_within(&mut self, bound: Duration) -> bool {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let Some(h) = self.handle.take() else {
            return true;
        };
        h.thread().unpark(); // in case it's parked
        let until = std::time::Instant::now() + bound;
        // It comes back once rung, unless its terminal has closed:
        // crossterm then holds it for ever (#2530), and the watch says so.
        let mut bell = crate::terminal::looks::Bell::default();
        while !h.is_finished() {
            if self.reader_done.load(std::sync::atomic::Ordering::Acquire) {
                return false;
            }
            if std::time::Instant::now() >= until {
                spyc_debug!("the input reader hasn't ended in {bound:?}; spyc goes on");
                return false;
            }
            bell.ring_then_rest();
        }
        let _ = h.join();
        true
    }
}

impl Drop for ReaderHandle {
    fn drop(&mut self) {
        crate::pause::at("reader.stops");
        self.stop_within(Self::STOPS_WITHIN);
    }
}

/// The error a panic of the input reader ends the loop with. A panic is a
/// crash, not a quit, so spyc then leaves every tab's jar running
/// ([`App::end_loop`]).
#[derive(Debug)]
struct ReaderPanicked;

/// An error of the terminal itself, which ends the loop: a read of it failed,
/// or it refused a frame. Its text is the error's own. A closed terminal is a
/// crash, not a quit (#2075), so spyc then leaves every tab's jar running.
#[derive(Debug)]
pub(super) struct TerminalLost(anyhow::Error);

impl std::fmt::Display for TerminalLost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

impl std::error::Error for TerminalLost {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

/// `e`, a failed write of a frame, as the terminal's loss.
pub(super) fn lost_on_write(e: anyhow::Error) -> anyhow::Error {
    TerminalLost(e).into()
}

/// What the input reader ended on, as the loop's error: its panic, or else
/// a read of the terminal that failed, the terminal's loss.
pub(super) fn reader_error(e: std::io::Error) -> anyhow::Error {
    let panicked = e
        .get_ref()
        .is_some_and(<dyn std::error::Error + Send + Sync>::is::<ReaderPanicked>);
    if panicked {
        e.into()
    } else {
        TerminalLost(e.into()).into()
    }
}

/// How the loop ended, for what becomes of the tabs' programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ending {
    /// A quit, or an error of spyc's own: every tab's program is ended.
    Quit,
    /// The input reader panicked: a crash, every jar left running.
    ReaderPanicked,
    /// The terminal was lost, closed or hung up: a crash, every jar left
    /// running.
    TerminalLost,
}

/// How the loop that ended with `result` ended.
pub(super) fn ending(result: &anyhow::Result<()>) -> Ending {
    let Err(e) = result else {
        return Ending::Quit;
    };
    if reader_panicked(result) {
        Ending::ReaderPanicked
    } else if e.downcast_ref::<TerminalLost>().is_some() {
        Ending::TerminalLost
    } else {
        Ending::Quit
    }
}

impl std::fmt::Display for ReaderPanicked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the input reader panicked")
    }
}

impl std::error::Error for ReaderPanicked {}

/// Whether the loop ended on the input reader's panic rather than a read
/// error or a quit.
pub(super) fn reader_panicked(result: &anyhow::Result<()>) -> bool {
    result
        .as_ref()
        .err()
        .and_then(|e| e.downcast_ref::<std::io::Error>())
        .and_then(std::io::Error::get_ref)
        .is_some_and(<dyn std::error::Error + Send + Sync>::is::<ReaderPanicked>)
}

/// Ends the input reader as a read error would, if its thread panics: the loop
/// then exits and restores the terminal, rather than running on deaf.
struct ReaderDeath {
    reader_done: std::sync::Arc<std::sync::atomic::AtomicBool>,
    err_tx: std::sync::mpsc::Sender<std::io::Error>,
    tx: std::sync::mpsc::Sender<Message>,
}

impl Drop for ReaderDeath {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // Error, then flag, then wake: the order a read error takes.
            let _ = self.err_tx.send(std::io::Error::other(ReaderPanicked));
            self.reader_done
                .store(true, std::sync::atomic::Ordering::Release);
            let _ = self.tx.send(Message::Wake(Wake::ReaderExited));
        }
    }
}

/// Spawn the parkable input reader. It waits in `event::poll`, never a bare
/// `event::read()`: a park or a stop rings it out of the wait
/// ([`crate::terminal::looks::Bell`]), so parked it holds no lock and reads no
/// tty, a foreground child's now. On park it first drops what crossterm has
/// buffered, so nothing is stranded across the child's tty ownership.
pub(super) fn spawn_input_reader(
    tx: std::sync::mpsc::Sender<Message>,
    sent: std::sync::Arc<std::sync::atomic::AtomicU64>,
) -> ReaderHandle {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    let stop = Arc::new(AtomicBool::new(false));
    let park = Arc::new(AtomicBool::new(false));
    let acked = Arc::new(AtomicBool::new(false));
    let reader_done = Arc::new(AtomicBool::new(false));
    let (err_tx, read_err) = std::sync::mpsc::channel();
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let close_watch = watch_for_close(&err_tx, &reader_done, &tx);

    let handle = {
        let reader = Reader {
            stop: stop.clone(),
            park: park.clone(),
            acked: acked.clone(),
            done: reader_done.clone(),
            err_tx,
            tx,
            sent,
        };
        std::thread::Builder::new()
            .name(crate::terminal::INPUT_READER.to_string())
            .spawn(move || reader.read_until_stopped())
            .expect("spawn spyc-input-reader thread")
    };

    ReaderHandle {
        stop,
        park,
        acked,
        reader_done,
        read_err,
        handle: Some(handle),
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        _close_watch: close_watch,
    }
}

/// Watch the terminal for its close, which ends the loop as a failed read
/// does: the error, then the flag, then the wake. On macOS and on Linux the
/// reader can't say so itself, held in crossterm's reads of the end of file
/// (#2242); its flag then says only that the reader has nothing more to
/// give, and [`ReaderHandle::let_go`] lets it be.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn watch_for_close(
    err_tx: &std::sync::mpsc::Sender<std::io::Error>,
    done: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    tx: &std::sync::mpsc::Sender<Message>,
) -> Option<crate::terminal::close_watch::CloseWatch> {
    let (err_tx, done, tx) = (err_tx.clone(), done.clone(), tx.clone());
    let watch = crate::terminal::close_watch::watch(move || {
        let closed = std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the terminal closed");
        let _ = err_tx.send(closed);
        done.store(true, std::sync::atomic::Ordering::Release);
        let _ = tx.send(Message::Wake(Wake::ReaderExited));
    });
    watch
        .inspect_err(|e| spyc_debug!("no watch for the terminal's close: {e:#}"))
        .ok()
}

/// The input reader's thread: the flags its handle sets and reads, and where
/// its events and its error go.
struct Reader {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    park: std::sync::Arc<std::sync::atomic::AtomicBool>,
    acked: std::sync::Arc<std::sync::atomic::AtomicBool>,
    done: std::sync::Arc<std::sync::atomic::AtomicBool>,
    err_tx: std::sync::mpsc::Sender<std::io::Error>,
    tx: std::sync::mpsc::Sender<Message>,
    sent: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl Reader {
    fn read_until_stopped(self) {
        use crate::terminal::reply_strings;
        use std::sync::atomic::Ordering::{Acquire, Release};
        spyc_jar::hear_window_changes();
        let _death = ReaderDeath {
            reader_done: self.done.clone(),
            err_tx: self.err_tx.clone(),
            tx: self.tx.clone(),
        };
        // A terminal's late reply is no key (#2208); `last` is when the
        // newest event came, which a held one's wait runs from, `posted`
        // counts the probes' posts of the replies still owed, and `owed` is
        // the wait for those.
        let mut strings = reply_strings::ReplyStrings::default();
        let began = std::time::Instant::now();
        let mut last = began;
        let mut posted = 0;
        let mut owed = reply_strings::Wait::default();
        // An event was read since the terminal was last asked for more (#2574).
        let mut heard = false;
        loop {
            if self.stop.load(Acquire) {
                self.done.store(true, Release);
                return;
            }
            if self.park.load(Acquire) {
                // Reached only at loop top, i.e. AFTER any poll/read
                // returned: we hold no crossterm lock and issue no tty read.
                // Drain buffered events to empty (dropped), what is held
                // with them, so none is stranded across the child's tty
                // ownership, then ack and park. Spurious unparks are safe —
                // the loop top re-checks `park`.
                strings.forget_held();
                while matches!(event::poll(Duration::ZERO), Ok(true)) {
                    if event::read().is_err() {
                        break;
                    }
                }
                self.acked.store(true, Release);
                std::thread::park();
                continue;
            }
            let newly = reply_strings::newly_owed(&mut posted);
            owed.settle(&mut strings, newly, began.elapsed());
            let held = (strings.hold_for()).map(|w| w.saturating_sub(last.elapsed()));
            let wait = crate::terminal::looks::wait(held, owed.remaining(began.elapsed()), heard);
            crate::pause::at_once_made("input.looks");
            let taken = match event::poll(wait) {
                Ok(true) => event::read().map(|ev| {
                    f12_panic_point(&ev);
                    heard = true;
                    last = std::time::Instant::now();
                    // Whether the next event has come already: a reply's
                    // string came with its start, or a key was typed later.
                    let more = matches!(event::poll(Duration::ZERO), Ok(true));
                    strings.sift(ev, more)
                }),
                // Poll timeout: re-check stop/park, and let go of what is
                // held once nothing has come for its wait.
                Ok(false) if strings.hold_for().is_some_and(|w| last.elapsed() >= w) => {
                    Ok(strings.quiet())
                }
                Ok(false) => {
                    if std::mem::take(&mut heard) {
                        crate::terminal::stranded::tell_again();
                    }
                    Ok(Vec::new())
                }
                Err(e) => Err(e),
            };
            match taken {
                Ok(events) => {
                    if !events.into_iter().all(|ev| self.forward(ev)) {
                        self.done.store(true, Release); // main loop gone
                        return;
                    }
                }
                Err(e) => {
                    let _ = self.err_tx.send(e);
                    self.done.store(true, Release);
                    // MVU Phase 3d death-wake: error THEN flag, so the
                    // loop-top Acquire-load sees the error. With no poll
                    // floor, this kicks the blocking recv.
                    let _ = self.tx.send(Message::Wake(Wake::ReaderExited));
                    return;
                }
            }
        }
    }

    /// Pass `ev` to the loop, unless it is the bell or [`reader_forwards`]
    /// drops it; false once the loop is gone.
    fn forward(&self, ev: Event) -> bool {
        use std::sync::atomic::Ordering::Acquire;
        let told = self.park.load(Acquire) || self.stop.load(Acquire);
        if crate::terminal::looks::is_bell(&ev, told) || !reader_forwards(&ev) {
            return true;
        }
        // Counted before it's sent, so the loop never takes an input the
        // count doesn't hold.
        self.sent.fetch_add(1, std::sync::atomic::Ordering::Release);
        self.tx.send(Message::Input(ev)).is_ok()
    }
}

/// Parking-aware wrapper around `run_child_in_foreground` (MVU Phase 1).
/// Synchronously parks + acks + drains the input reader BEFORE the child
/// takes the tty, and re-arms it after — so only the child reads stdin
/// during the takeover (no keystroke leakage either direction).
pub(super) struct ForegroundExec {
    pub(super) park: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) acked: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) reader_done: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) reader: std::thread::Thread,
}

impl ForegroundExec {
    /// Quiesce the reader: clear any stale ack, request park, then wait
    /// (bounded, ~200 ms) for the ack — at which point the reader has
    /// returned from poll/read AND drained crossterm's buffers, so the
    /// tty is clean for the child. Returns early if the reader has
    /// already exited, or the terminal closed (`reader_done`). Bounded so a descheduled reader
    /// can't freeze the UI on an editor/pager launch.
    fn park_and_wait(&self) {
        use std::sync::atomic::Ordering::{Acquire, Release};
        self.acked.store(false, Release);
        self.park.store(true, Release);
        let deadline = std::time::Instant::now() + Duration::from_millis(200);
        let mut bell = crate::terminal::looks::Bell::default();
        while !self.acked.load(Acquire) {
            if self.reader_done.load(Acquire) {
                // The reader exited, or the terminal closed (#2242): there
                // is no tty left to contend for.
                break;
            }
            if std::time::Instant::now() >= deadline {
                spyc_debug!("FG park ack timed out; proceeding");
                break;
            }
            bell.ring_then_rest();
        }
    }

    /// Re-arm the reader after the child returns (clear park BEFORE
    /// unpark — ordering matters so a spurious wake can't strand it).
    fn unpark_reader(&self) {
        self.park.store(false, std::sync::atomic::Ordering::Release);
        self.reader.unpark();
    }

    /// Run `f` with the reader parked, so only `f` reads the tty.
    fn with_reader_parked<R>(&self, f: impl FnOnce() -> R) -> R {
        self.park_and_wait();
        let r = f();
        self.unpark_reader();
        r
    }

    pub(super) fn run(
        &self,
        terminal: &mut Tui,
        program: &str,
        args: &[String],
        pause_after: bool,
        subshell: bool,
        place: ChildPlace,
    ) -> Result<()> {
        self.park_and_wait();
        let cmd = foreground_command(program, args, subshell, place);
        let r = run_child_in_foreground(terminal, cmd, pause_after, subshell);
        self.unpark_reader();
        r
    }
}

/// Where a foreground child starts, and what it adds to spyc's environment.
pub(super) struct ChildPlace<'a> {
    /// `None`: where spyc is.
    pub(super) cwd: Option<&'a std::path::Path>,
    /// The project's `:setenv` variables.
    pub(super) env: &'a [(String, String)],
}

/// The child [`run_child_in_foreground`] starts: `program` in `place`.
fn foreground_command(
    program: &str,
    args: &[String],
    subshell: bool,
    place: ChildPlace,
) -> std::process::Command {
    // A bare name whose `PATH` the environment changes is found here on that
    // `PATH`, as `exec` finds it, and started by its path.
    let found = on_path(program, place.env, place.cwd);
    let mut cmd =
        std::process::Command::new(found.as_deref().unwrap_or(std::path::Path::new(program)));
    #[cfg(unix)]
    if found.is_some() {
        use std::os::unix::process::CommandExt;
        cmd.arg0(program);
    }
    cmd.args(args);
    spyc_jar::knobs::scrub(&mut cmd);
    crate::terminal::named::give_colorterm(&mut cmd);
    cmd.envs(place.env.iter().map(|(k, v)| (k, v)));
    if let Some(dir) = place.cwd {
        cmd.current_dir(dir);
    }
    // process_group(0) ⇒ child becomes leader of a new process group
    // (PGID == child PID). Equivalent to setpgid(0, 0) right before
    // exec. The child no longer shares spyc's group, so a tty signal
    // delivered to spyc's FG group can't accidentally hit it.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    // SPYC-TRAP(foreground-child-takes-terminal): the child's group holds the
    // terminal before its program runs; spyc's hand-over after the start is too
    // late for a shell that looks at once (#2136).
    #[cfg(unix)]
    take_terminal_in_child(&mut cmd);
    if subshell {
        // A marker the shell's own prompt can show (#686); spyc never reads
        // this back, only sets it for the child.
        cmd.env("SPYC_SUBSHELL", "1");
    }
    cmd
}

/// Make `cmd`'s child take its terminal (its standard input's) for its own
/// process group before it runs its program, as a job-control shell's child
/// does: a program that looks at once whether it holds its terminal (an
/// interactive shell) finds it does, whenever spyc's own hand-over in
/// [`run_child_in_foreground`] comes. `SIGTTOU` is ignored around the
/// call, since a process outside the terminal's foreground group that sets
/// it is stopped otherwise. Then it is put at its default, not back as it
/// was: spyc ignores it for itself (`install_signal_handlers`), and an
/// ignored signal stays ignored across `exec` (#1718). An interactive shell
/// sets it for its jobs either way; a program that starts background groups
/// and doesn't, as bash in a `set -m` script, would have `stty tostop` stop
/// none of them.
///
/// A standard input that isn't a terminal is left as it is, and `SIGTTOU`
/// as it was: the program can't hold the terminal, so at its default the
/// signal would stop it as it sets the terminal's modes, spyc waiting on it
/// for good.
///
/// On macOS the program is also handed its standard input, output and error
/// alone (`pty_host::own_fds`).
///
/// A start with a step before `exec` is a fork, never a spawn: on macOS
/// [`run_child_in_foreground`] settles libnotify before it (#1610).
#[cfg(unix)]
fn take_terminal_in_child(cmd: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    #[cfg(target_os = "macos")]
    let mut own = crate::pane::pty_host::own_fds::OwnFds::with_room_for(4096);
    // SAFETY: the closure runs in the forked child before `exec`, where only
    // async-signal-safe calls may run: `signal`, `setpgid`, `getpid` and
    // `tcsetpgrp`, each on POSIX's list, and on macOS what
    // `OwnFds::close_on_exec` calls. It allocates nothing, takes no lock and
    // touches nothing but its own stack and its own copy of `own`.
    unsafe {
        cmd.pre_exec(move || {
            // SPYC-TRAP(foreground-child-fds): macOS marks a new pipe or
            // socket close-on-exec a moment after making it; one another
            // thread was making as spyc forked would stay open here for as
            // long as the program runs.
            #[cfg(target_os = "macos")]
            own.close_on_exec();
            let before = libc::signal(libc::SIGTTOU, libc::SIG_IGN);
            libc::setpgid(0, 0);
            let took = libc::tcsetpgrp(libc::STDIN_FILENO, libc::getpid()) == 0;
            let after = if took { libc::SIG_DFL } else { before };
            if after != libc::SIG_ERR {
                libc::signal(libc::SIGTTOU, after);
            }
            Ok(())
        });
    }
}

/// `program` on the `PATH` that `env` sets, as an `exec` looks for it, its
/// directory made absolute against `cwd` (spyc's own if `None`): the first
/// file there that this user may run (`access(X_OK)`), as `execvp` passes
/// over one it can't. `None` when `program` has a `/`, `env` sets no
/// `PATH`, or no directory on it holds one: then std looks, as it did.
fn on_path(
    program: &str,
    env: &[(String, String)],
    cwd: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    if program.contains('/') {
        return None;
    }
    let path = env.iter().rev().find(|(k, _)| k == "PATH")?.1.as_str();
    let base = cwd.map_or_else(std::env::current_dir, |c| Ok(c.to_path_buf()));
    path.split(':')
        .map(|dir| std::path::Path::new(if dir.is_empty() { "." } else { dir }).join(program))
        .filter_map(|p| {
            if p.is_absolute() {
                Some(p)
            } else {
                base.as_ref().ok().map(|b| b.join(p))
            }
        })
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file())
                && rustix::fs::access(p, rustix::fs::Access::EXEC_OK).is_ok()
        })
}

/// Hand the tty to `cmd`, optionally pausing for a keypress afterwards so the
/// user can read the command's output before we repaint over it.
///
/// Job-control aware: the child is placed in its own process group and
/// becomes the foreground process group of the controlling tty for the
/// duration of the run. This is what a normal shell does when launching
/// a foreground command, and it's what makes Ctrl+C / Ctrl+\ delivery
/// land *only* on the child instead of being broadcast to spyc + child.
/// Without this, less running line-counts would react to ^C *and* spyc
/// would see it (caught by our no-op handler, but the FG-group ambiguity
/// caused other anomalies -- less appearing to miss the signal, etc.).
fn run_child_in_foreground(
    terminal: &mut Tui,
    mut cmd: std::process::Command,
    pause_after: bool,
    subshell: bool,
) -> Result<()> {
    use std::io::Write;
    suspend_tui(terminal)?;
    if subshell {
        paint_subshell_banner(terminal);
    }

    #[cfg(target_os = "macos")]
    crate::pane::pty_host::settle_libnotify_before_fork();
    let mut child = match crate::fork_lock::forking(|| cmd.spawn()) {
        Ok(c) => c,
        Err(e) => {
            // A missing / misspelled $EDITOR or $SHELL (ENOENT) must not tear
            // the session down. We've already suspended the TUI, so restore it
            // before returning the error — otherwise the `?` would skip
            // `resume_tui` and leave the terminal in raw/alt-screen mode on the
            // way out. The caller turns this Err into a flash, not an abort.
            // The child takes the terminal before its `exec`
            // (`take_terminal_in_child`), so one whose `exec` failed has
            // taken it: spyc takes it back first, or its next read is stopped
            // (`SIGTTIN`) under a job-control shell, or refused.
            #[cfg(unix)]
            give_terminal_to(rustix::process::getpgrp());
            resume_tui(terminal)?;
            return Err(e.into());
        }
    };

    // `foreground.spawned`: a debug build held here at a test's asking, the
    // child started and spyc's own hand-over of the terminal still to come.
    crate::pause::at("foreground.spawned");

    // Make the child's process group the foreground group of the
    // controlling tty: the parent's half of the hand-over, the child having
    // taken it itself before its program ran (`take_terminal_in_child`).
    // Now ^C / ^\ from the kernel's tty driver go to the child only.
    // SIGTTOU is ignored globally (see `install_signal_handlers`) so the
    // restore call below doesn't suspend us.
    #[cfg(unix)]
    let child_pid = rustix::process::Pid::from_raw(child.id() as i32);
    #[cfg(unix)]
    let saved_pgid = {
        let our_pgid = rustix::process::getpgrp();
        if let Some(child_pid) = child_pid {
            give_terminal_to(child_pid);
        }
        our_pgid
    };

    // Ignoring status on purpose: non-zero exits (e.g. less with `q`, or a
    // grep that found nothing) are normal and should not crash spyc.
    // SPYC-TRAP(foreground-child-stop-continued): a child stopped from its
    // terminal is continued, never waited on stopped.
    #[cfg(unix)]
    match child_pid {
        Some(pid) => wait_continuing_terminal_stops(pid),
        None => {
            let _ = child.wait();
        }
    }
    #[cfg(not(unix))]
    let _ = child.wait();

    // Restore tty foreground to spyc's group. Without this, the next
    // tty input would still be delivered to the child's (now-dead)
    // group and the kernel would EIO subsequent reads.
    #[cfg(unix)]
    give_terminal_to(saved_pgid);

    if pause_after {
        let mut stdout = std::io::stdout();
        write!(stdout, "\n[spyc] press any key to continue…")?;
        stdout.flush()?;
        // We're not in raw mode right now, so read a single byte directly
        // from stdin. Any key (including Enter) unblocks.
        let mut byte = [0u8; 1];
        let _ = std::io::Read::read(&mut std::io::stdin(), &mut byte);
    }

    resume_tui(terminal)?;
    Ok(())
}

/// Wait for the foreground child `pid` to end, continuing it each time it
/// stops on spyc's terminal: `^Z` (`SIGTSTP`, which vim also sends its own
/// group on `^Z`), a read or write from outside the foreground group
/// (`SIGTTIN`, `SIGTTOU`), or, while its group holds the terminal, `SIGSTOP`,
/// which helix sends its group on `^Z` (#2174). Its group gets the terminal
/// first, then `SIGCONT`, as a shell's `fg` does. spyc keeps no stopped
/// program, and one left stopped holds the terminal while spyc waits on it, so
/// nothing on the screen answers (#2146).
///
/// The kernel tells spyc of its own child's stops alone. Once the child has
/// stopped, a program it runs may still stop itself a moment later, its screen
/// put away first, as GNU `less` does behind `git` or a pipeline (#2173): so
/// from then on spyc looks at the group too, often at first.
#[cfg(unix)]
fn wait_continuing_terminal_stops(pid: rustix::process::Pid) {
    use rustix::process::{Signal, WaitOptions};
    /// How often spyc looks, once the child has stopped, whether it ended.
    const LOOK: Duration = Duration::from_millis(50);
    /// How many looks also look at the group each time; after them, one in as
    /// many does.
    const OFTEN: u32 = 100;
    let from_terminal = [Signal::TSTP, Signal::TTIN, Signal::TTOU].map(Signal::as_raw);
    let run_on = || {
        give_terminal_to(pid);
        let _ = rustix::process::kill_process_group(pid, Signal::CONT);
    };
    // How many looks since the child last stopped; none before it has.
    let mut looks: Option<u32> = None;
    loop {
        let mut how = WaitOptions::UNTRACED;
        how.set(WaitOptions::NOHANG, looks.is_some());
        match rustix::process::waitpid(Some(pid), how) {
            Ok(Some((_, status))) if status.stopped() => {
                let from_terminal = status
                    .stopping_signal()
                    .is_some_and(|s| from_terminal.contains(&s));
                if from_terminal || holds_terminal(pid) {
                    run_on();
                    looks = Some(0);
                }
            }
            Ok(None) => {
                std::thread::sleep(LOOK);
                let n = looks.map_or(0, |n| n.saturating_add(1));
                looks = Some(n);
                if (n <= OFTEN || n.is_multiple_of(OFTEN))
                    && holds_terminal(pid)
                    && crate::proc_group::any_stopped(pid.as_raw_nonzero().get().unsigned_abs())
                {
                    run_on();
                }
            }
            Err(rustix::io::Errno::INTR) => {}
            _ => return,
        }
    }
}

/// Whether `pgid` is the foreground group of spyc's terminal.
#[cfg(unix)]
fn holds_terminal(pgid: rustix::process::Pid) -> bool {
    rustix::termios::tcgetpgrp(rustix::stdio::stdin()).is_ok_and(|held| held == pgid)
}

/// Make `pgid` the foreground group of spyc's terminal (its standard input).
/// spyc ignores `SIGTTOU` (`install_signal_handlers`), so the call succeeds
/// from a group that doesn't hold the terminal. A standard input that isn't a
/// terminal is left as it is.
#[cfg(unix)]
fn give_terminal_to(pgid: rustix::process::Pid) {
    use std::os::fd::AsFd;
    let _ = rustix::termios::tcsetpgrp(std::io::stdin().as_fd(), pgid);
}

/// Print the #686 subshell marker right after `suspend_tui` and set the
/// window title, both from [`subshell_banner::MARKER`]. Best-effort like
/// every other raw write in this handoff — a failed `terminal.size()` or
/// write just skips the line, since `$` must still work without one. The
/// title needs no undo: the `ForegroundExec` after-work resets
/// `last_term_title` to force a re-emit of spyc's own title on the next tick.
fn paint_subshell_banner(terminal: &Tui) {
    use std::io::Write;
    if let Ok(size) = terminal.size() {
        let mut stdout = std::io::stdout();
        let _ = stdout.write_all(subshell_banner::enter(size.width, size.height).as_bytes());
        let _ = stdout.flush();
    }
    let _ = crate::term_title::set(subshell_banner::MARKER);
    // In the terminal before the shell writes there.
    crate::term_out::drain();
}

/// Whether the input reader passes `ev` to the loop: everything but a
/// buttonless mouse `Moved`.
///
/// Every key goes, a release too: the loop hands it to a program that asked for
/// one and drops it before anything redraws. A mouse `Drag` goes: spyc asks for
/// 1002 (button-event tracking), so a drag is a deliberate gesture and its
/// redraw is wanted.
///
/// `Moved` is dropped. 1002 reports motion only while a button is HELD, so a
/// buttonless `Moved` means the terminal reported motion spyc never asked for,
/// and `run.rs` marks a redraw for every `Message::Input`: idle pointer movement
/// would become a redraw-per-motion storm. That is the 1003 hazard arriving by
/// accident, and this is the belt to 1002's braces.
const fn reader_forwards(ev: &Event) -> bool {
    !matches!(ev, Event::Mouse(m) if matches!(m.kind, MouseEventKind::Moved))
}

/// Whether what spyc sends its terminal goes over SSH, for spyc in its own jar:
/// as the attached terminal's client said (`told`), else as spyc started; with
/// none attached, no, since an escape would reach no one and the OS notifier
/// might.
const fn over_ssh(attached: bool, told: Option<bool>, at_start: bool) -> bool {
    if !attached {
        return false;
    }
    match told {
        Some(ssh) => ssh,
        None => at_start,
    }
}

/// The event noted as the terminal leaves spyc's own jar, saying why when
/// it didn't detach.
fn detached_note(why: Option<spyc_jar::state::OwnerLeft>) -> String {
    use spyc_jar::state::OwnerLeft;
    let how = match why {
        Some(OwnerLeft::Silent) => ", silent past the jar's deadline",
        Some(OwnerLeft::Closed) => ", its connection closed",
        Some(OwnerLeft::Detached) | None => "",
    };
    format!("terminal detached{how}: spyc runs on")
}

impl super::App {
    /// Hear spyc's own jar's attaches and detaches, waking the loop for each.
    pub(super) fn watch_own_jar(&mut self) {
        let Some(tx) = self.runtime.pane_wake_tx.clone() else {
            return;
        };
        if let Some(jar) = self.runtime.own_jar.as_mut() {
            jar.watch(move || {
                let _ = tx.send(Message::Wake(Wake::OwnJar));
            });
        }
    }

    /// A terminal attached to spyc's own jar since the last pass: set it up
    /// and probe it with the input reader parked, then repaint in full. A
    /// terminal that attached and left again before this pass is set up on
    /// the next attach.
    fn settle_own_jar(&mut self, terminal: &mut Tui, foreground_exec: &ForegroundExec) -> bool {
        let settled = self.settle_detach(terminal);
        let Some(jar) = &self.runtime.own_jar else {
            return settled;
        };
        let attached = jar.attached();
        let attaches = jar.attaches();
        // The first terminal may have attached before spyc heard the jar, so
        // whether one is attached is what the log follows, as well as each
        // new attach.
        let new_client = attached && attaches != self.runtime.attaches_seen;
        if attached && (new_client || !self.runtime.terminal_noted) {
            let (cols, rows) = crossterm::terminal::size().unwrap_or_default();
            self.state
                .note_event(&format!("terminal attached, {cols}x{rows}"));
        } else if !attached && self.runtime.terminal_noted {
            self.state.note_event(&detached_note(jar.why_left()));
            // OSC 9 and 52 would reach no one.
            self.view.is_ssh = over_ssh(false, None, self.view.ssh_at_start);
        }
        self.runtime.terminal_noted = attached;
        if !new_client {
            return settled;
        }
        self.runtime.attaches_seen = attaches;
        self.follow_attached_agent();
        if let Some(jar) = &self.runtime.own_jar {
            jar.follow_terminal();
        }
        let cli = self.view.cli_color;
        match foreground_exec.with_reader_parked(|| crate::terminal::reattach(terminal, cli)) {
            Ok((picker, colour)) => {
                self.set_picker(picker);
                let config = self.state.active_project().config.layout.color_depth;
                self.view.set_color_depth(colour.resolve(cli, config));
            }
            Err(e) => self
                .state
                .flash_error(format!("the terminal that attached: {e:#}")),
        }
        self.set_shift_esc(crate::terminal::keyboard_enhancement_supported());
        // Read after the probe: its reply came through the client after the
        // client named its terminal.
        let told = self
            .runtime
            .own_jar
            .as_ref()
            .and_then(crate::pane::jar::session::OwnJar::terminal_over_ssh);
        self.view.is_ssh = over_ssh(true, told, self.view.ssh_at_start);
        self.view.last_term_title = None;
        self.view.needs_full_repaint = true;
        // The parked reader heard no change of the window.
        self.follow_window(None);
        true
    }

    /// Count each `SIGCONT` spyc gets, on a thread of its own, and wake the
    /// loop for it. Without its thread spyc still runs; it just doesn't take
    /// the terminal back after an outside stop.
    pub(super) fn watch_continues(&self) {
        let Some(tx) = self.runtime.pane_wake_tx.clone() else {
            return;
        };
        let count = std::sync::Arc::clone(&self.runtime.continues);
        let signals = match signal_hook::iterator::Signals::new([signal_hook::consts::SIGCONT]) {
            Ok(signals) => signals,
            Err(e) => {
                crate::spyc_debug!("SIGCONT isn't watched: {e:#}");
                return;
            }
        };
        let spawned = std::thread::Builder::new()
            .name("sigcont".into())
            .spawn(move || {
                let mut signals = signals;
                for _ in signals.forever() {
                    count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let _ = tx.send(Message::Wake(Wake::Continued));
                }
            });
        if let Err(e) = spawned {
            crate::spyc_debug!("SIGCONT isn't watched: {e:#}");
        }
    }

    /// The terminal changed under spyc since the last pass: one attached to
    /// its own jar, or spyc continued after a stop from outside. Whether
    /// there is anything to draw.
    pub(super) fn settle_terminal(
        &mut self,
        terminal: &mut Tui,
        foreground_exec: &ForegroundExec,
    ) -> bool {
        let attached = self.settle_own_jar(terminal, foreground_exec);
        let continued = self.settle_continued(terminal);
        self.settle_frame_owed() || continued || attached
    }

    /// Whether this frame waits for the terminal to take the last one
    /// (#2188): the loop draws nothing more while it is still writing, so a
    /// terminal that stops reading holds the writer and never the loop.
    /// The writer wakes the loop once it has written everything, and
    /// [`Self::settle_frame_owed`] draws the screen as it is then. A full
    /// repaint asked for waits with it, kept apart from `needs_full_repaint`:
    /// there the loop's next top would take it as a new one and go round
    /// without waiting, for as long as the terminal doesn't read.
    pub(super) fn frame_waits(&mut self, pending_clear: bool) -> bool {
        let waits = self.wake_when_written();
        if waits {
            self.view.frame_owed = true;
            self.view.clear_owed |= pending_clear;
        }
        waits
    }

    /// Whether the terminal's writer still has bytes; if so, it wakes the
    /// loop once it has written them all.
    fn wake_when_written(&self) -> bool {
        let wake = self.runtime.pane_wake_tx.clone();
        crate::term_out::frame_waits(move || {
            if let Some(wake) = wake {
                let _ = wake.send(Message::Wake(Wake::Terminal));
            }
        })
    }

    /// A frame held for the terminal, now that it has taken everything
    /// before it: whether there is one to draw, its full repaint with it.
    /// While the writer still has bytes it is asked again to wake the loop:
    /// its last wake may have gone before them (a mode, OSC 9, the bell or
    /// OSC 52 handed over since), and nothing else would come for the frame.
    fn settle_frame_owed(&mut self) -> bool {
        if !self.view.frame_owed || self.wake_when_written() {
            return false;
        }
        self.view.frame_owed = false;
        self.view.needs_full_repaint |= std::mem::take(&mut self.view.clear_owed);
        true
    }

    /// spyc was continued since the last pass, after a stop from outside it:
    /// take the terminal back and repaint in full, once spyc holds its
    /// foreground. Continued in the background, it waits: the shell's `fg`
    /// that hands the terminal back continues it again.
    fn settle_continued(&mut self, terminal: &mut Tui) -> bool {
        let continues = self
            .runtime
            .continues
            .load(std::sync::atomic::Ordering::Relaxed);
        if continues == self.runtime.continues_seen
            || !self.has_terminal()
            || !crate::terminal::owns_foreground()
        {
            return false;
        }
        self.runtime.continues_seen = continues;
        self.state.note_event("continued: the terminal taken back");
        if let Err(e) = crate::terminal::continued(terminal) {
            self.state
                .flash_error(format!("taking the terminal back: {e:#}"));
        }
        self.view.last_term_title = None;
        self.view.needs_full_repaint = true;
        true
    }

    /// Whether there is a terminal to draw on: always, but for spyc in its
    /// own jar with none attached, or one attached and not yet set up.
    pub(super) fn has_terminal(&self) -> bool {
        self.runtime
            .own_jar
            .as_ref()
            .is_none_or(|jar| jar.attached() && jar.attaches() == self.runtime.attaches_seen)
    }
}

#[cfg(test)]
mod over_ssh_tests {
    use super::over_ssh;

    #[test]
    fn the_attached_terminal_says_whether_it_is_over_ssh_and_none_attached_is_local() {
        assert!(
            over_ssh(true, Some(true), false),
            "an SSH client to a local spyc"
        );
        assert!(
            !over_ssh(true, Some(false), true),
            "a local client to a spyc started over SSH"
        );
        assert!(
            over_ssh(true, None, true),
            "a client that didn't say: as spyc started"
        );
        assert!(!over_ssh(true, None, false));
        assert!(!over_ssh(false, Some(true), true), "none attached");
    }
}

#[cfg(test)]
mod reader_tests {
    use super::reader_forwards;
    use crossterm::event::{
        Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent, MouseEventKind,
    };

    /// Every key reaches the loop, its release too: a program that asked for
    /// releases (kitty flag 2) is owed them, and the loop drops the rest
    /// before anything redraws.
    #[test]
    fn every_key_event_reaches_the_loop() {
        for kind in [
            KeyEventKind::Press,
            KeyEventKind::Repeat,
            KeyEventKind::Release,
        ] {
            let key = KeyEvent::new_with_kind(KeyCode::Char('a'), KeyModifiers::NONE, kind);
            assert!(reader_forwards(&Event::Key(key)), "{kind:?}");
        }
        let moved = MouseEvent {
            kind: MouseEventKind::Moved,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        assert!(!reader_forwards(&Event::Mouse(moved)), "buttonless motion");
    }
}

/// What a foreground program is handed on macOS, where a new pipe or socket is
/// marked close-on-exec only a moment after it is made: a program started in
/// that moment by another thread holds it for its life.
#[cfg(test)]
#[cfg(target_os = "macos")]
mod foreground_fd_tests {
    use super::{ChildPlace, foreground_command};
    use crate::fork_lock::Fork;
    use rustix::io::{FdFlags, fcntl_setfd};
    use std::os::fd::AsRawFd;

    fn foreground(program: &str, args: &[String]) -> std::process::Command {
        let place = ChildPlace {
            cwd: None,
            env: &[],
        };
        foreground_command(program, args, false, place)
    }

    /// What the program of the command `build` makes from `sh`'s arguments
    /// says it holds, of a pipe's end and a socket that aren't close-on-exec
    /// yet: the moment, made to last.
    fn held(build: impl FnOnce(&[String]) -> std::process::Command) -> String {
        let (_read, pipe) = std::io::pipe().unwrap();
        let (_peer, socket) = std::os::unix::net::UnixStream::pair().unwrap();
        fcntl_setfd(&pipe, FdFlags::empty()).unwrap();
        fcntl_setfd(&socket, FdFlags::empty()).unwrap();
        let check =
            crate::test_programs::says_which_it_holds([pipe.as_raw_fd(), socket.as_raw_fd()]);
        let out = build(&["-c".to_string(), check]).fork_output().unwrap();
        let said = String::from_utf8_lossy_owned(out.stdout);
        assert!(said.contains("checked"), "premise: the check ran: {said:?}");
        said
    }

    /// The editor, or `$`'s shell, holds neither end: a tab's start would wait
    /// on that pipe, and a connection stay open, until the program ends.
    #[test]
    fn a_foreground_program_holds_no_descriptor_spyc_held() {
        let plain = held(|args| {
            let mut plain = std::process::Command::new("/bin/sh");
            plain.args(args);
            plain
        });
        assert_eq!(
            plain.matches("held").count(),
            2,
            "premise: a program std starts holds both: {plain:?}"
        );
        let said = held(|args| foreground("/bin/sh", args));
        assert!(!said.contains("held"), "a foreground program: {said:?}");
    }

    /// A program that isn't there is still an error, not a start that seems
    /// to have worked: std's own pipe says so.
    #[test]
    fn a_foreground_program_that_isnt_there_says_so() {
        let error = foreground("/no/such/editor", &[]).fork_spawn().unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }
}

#[cfg(test)]
mod foreground_path_tests {
    use super::{ChildPlace, foreground_command};

    /// An executable `name` in `dir`.
    fn tool(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        crate::fork_lock::write_file(&path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// A bare name with a `PATH` from `:setenv` is started by its path, and
    /// the first directory that holds it as a program wins.
    #[test]
    fn a_bare_name_on_a_setenv_path_starts_by_its_path() {
        let tmp = tempfile::tempdir().unwrap();
        let (first, second) = (tmp.path().join("first"), tmp.path().join("second"));
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        std::fs::write(first.join("tool"), "not a program").unwrap();
        let want = tool(&second, "tool");
        let path = format!("{}:{}", first.display(), second.display());
        let env = [("PATH".to_string(), path)];
        let cmd = foreground_command(
            "tool",
            &["arg".to_string()],
            false,
            ChildPlace {
                cwd: None,
                env: &env,
            },
        );
        assert_eq!(cmd.get_program(), want.as_os_str());
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["arg"]);
    }

    /// The name the program was asked by stays its `argv[0]`: a program that
    /// reads it (a shell, a multi-call binary) sees what it would have.
    #[test]
    fn the_program_keeps_its_name_as_argv0() {
        let tmp = tempfile::tempdir().unwrap();
        tool(tmp.path(), "tool");
        let env = [("PATH".to_string(), tmp.path().display().to_string())];
        let cmd = foreground_command(
            "tool",
            &["arg".to_string()],
            false,
            ChildPlace {
                cwd: None,
                env: &env,
            },
        );
        // std shows a program that isn't its `argv[0]` as `[program] argv0`.
        let shown = format!("{cmd:?}");
        assert!(shown.ends_with(r#"] "tool" "arg""#), "{shown}");
    }

    /// What `execvp` passes over is passed over: a directory with the
    /// program's name, and a file only others may run.
    #[test]
    fn a_directory_or_a_file_this_user_cant_run_is_passed_over() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dirs = ["named", "others", "ours"].map(|d| tmp.path().join(d));
        for dir in &dirs {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::create_dir_all(dirs[0].join("tool")).unwrap();
        let others = tool(&dirs[1], "tool");
        std::fs::set_permissions(&others, std::fs::Permissions::from_mode(0o611)).unwrap();
        let want = tool(&dirs[2], "tool");
        let path = dirs
            .iter()
            .map(|d| d.display().to_string())
            .collect::<Vec<_>>()
            .join(":");
        let env = [("PATH".to_string(), path)];
        let cmd = foreground_command(
            "tool",
            &[],
            false,
            ChildPlace {
                cwd: None,
                env: &env,
            },
        );
        assert_eq!(cmd.get_program(), want.as_os_str());
    }

    /// A relative directory on that `PATH` is the child's: under its
    /// directory, made absolute.
    #[test]
    fn a_relative_directory_on_the_path_is_under_the_childs_directory() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("bin")).unwrap();
        let want = tool(&tmp.path().join("bin"), "tool");
        let env = [("PATH".to_string(), "bin".to_string())];
        let cmd = foreground_command(
            "tool",
            &[],
            false,
            ChildPlace {
                cwd: Some(tmp.path()),
                env: &env,
            },
        );
        assert_eq!(cmd.get_program(), want.as_os_str());
    }

    /// A path, a name with no `PATH` set, and a name on no directory of it
    /// are left as they were given.
    #[test]
    fn a_path_or_a_name_not_found_is_left_as_given() {
        let tmp = tempfile::tempdir().unwrap();
        let with_path = [("PATH".to_string(), tmp.path().display().to_string())];
        for (program, env) in [
            ("/bin/sh", &with_path[..]),
            ("sh", &[][..]),
            ("missing", &with_path[..]),
        ] {
            let cmd = foreground_command(program, &[], false, ChildPlace { cwd: None, env });
            assert_eq!(cmd.get_program(), program, "{program}");
        }
    }
}

#[cfg(test)]
mod foreground_exec_tests {
    use crate::fork_lock::Fork;
    /// A reader thread that panics ends as a read error would: an error to
    /// report, the done flag, and a wake, so the loop exits; one that returns
    /// leaves nothing behind.
    #[test]
    fn a_reader_that_panics_ends_as_a_read_error_would() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        for panics in [true, false] {
            let reader_done = Arc::new(AtomicBool::new(false));
            let (err_tx, read_err) = std::sync::mpsc::channel();
            let (tx, wake) = std::sync::mpsc::channel();
            let death = super::ReaderDeath {
                reader_done: reader_done.clone(),
                err_tx,
                tx,
            };
            let _ = std::thread::spawn(move || {
                let _death = death;
                assert!(!panics, "a parse went wrong");
            })
            .join();
            assert_eq!(reader_done.load(Ordering::Acquire), panics, "{panics}");
            assert_eq!(read_err.try_recv().is_ok(), panics, "{panics}");
            assert_eq!(
                matches!(
                    wake.try_recv(),
                    Ok(super::Message::Wake(super::Wake::ReaderExited))
                ),
                panics,
                "{panics}"
            );
        }
    }

    /// #1875: the loop's end tells a reader's panic from a read error: the
    /// terminal gone (`EIO`), or any other error, and a clean stop.
    #[test]
    fn a_reader_panic_is_told_from_a_read_error() {
        let (err_tx, read_err) = std::sync::mpsc::channel();
        let (tx, _wake) = std::sync::mpsc::channel();
        let death = super::ReaderDeath {
            reader_done: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            err_tx: err_tx.clone(),
            tx,
        };
        let _ = std::thread::spawn(move || {
            let _death = death;
            panic!("a parse went wrong");
        })
        .join();
        let panicked = crate::app::sources::take_reader_result(&read_err);
        assert!(super::reader_panicked(&panicked), "{panicked:?}");
        assert_eq!(
            panicked.as_ref().map_err(ToString::to_string),
            Err("the input reader panicked".to_string())
        );
        for error in [
            std::io::Error::from_raw_os_error(libc::EIO),
            std::io::Error::other("the input reader panicked"),
        ] {
            err_tx.send(error).unwrap();
            let ended = crate::app::sources::take_reader_result(&read_err);
            assert!(!super::reader_panicked(&ended), "{ended:?}");
        }
        assert!(!super::reader_panicked(&Ok(())));
    }

    /// #2075, the owner's ruling: a closed terminal is a crash, not a quit,
    /// however the loss is seen first. A read of the terminal that failed
    /// (`EIO`, or the end of its file) and a frame it refused each leave
    /// every jar running, as the reader's panic does; only a quit, or an error
    /// of spyc's own, ends the tabs' programs. The terminal's error reads as it
    /// did.
    #[test]
    fn a_lost_terminal_is_a_crash_however_it_is_seen() {
        use super::Ending;
        let (err_tx, read_err) = std::sync::mpsc::channel();
        let read = |e: std::io::Error| {
            err_tx.send(e).unwrap();
            crate::app::sources::take_reader_result(&read_err)
        };
        for e in [
            std::io::Error::from_raw_os_error(libc::EIO),
            std::io::ErrorKind::UnexpectedEof.into(),
        ] {
            let text = e.to_string();
            let ended = read(e);
            assert_eq!(super::ending(&ended), Ending::TerminalLost, "{ended:?}");
            assert_eq!(ended.map_err(|e| e.to_string()), Err(text));
        }
        let refused = std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "the terminal refused a write",
        );
        let drawn = super::lost_on_write(refused.into());
        assert_eq!(format!("{drawn:#}"), "the terminal refused a write");
        assert_eq!(super::ending(&Err(drawn)), Ending::TerminalLost);
        assert_eq!(super::ending(&Ok(())), Ending::Quit);
        assert_eq!(
            super::ending(&Err(anyhow::anyhow!("a handler failed"))),
            Ending::Quit
        );
    }

    /// The reader's panic is its own ending, not the terminal's loss.
    #[test]
    fn a_reader_panic_is_not_a_lost_terminal() {
        let (err_tx, read_err) = std::sync::mpsc::channel();
        let (tx, _wake) = std::sync::mpsc::channel();
        let death = super::ReaderDeath {
            reader_done: Arc::new(AtomicBool::new(false)),
            err_tx,
            tx,
        };
        let _ = std::thread::spawn(move || {
            let _death = death;
            panic!("a parse went wrong");
        })
        .join();
        let ended = crate::app::sources::take_reader_result(&read_err);
        assert_eq!(super::ending(&ended), super::Ending::ReaderPanicked);
    }

    use super::ForegroundExec;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::Ordering::{AcqRel, Acquire, Release};
    use std::time::{Duration, Instant};

    /// The ForegroundExec park handshake acks (proving the reader
    /// quiesced before a child would take the tty) and a second cycle
    /// re-acks (proving unpark resumed the parked reader). Driven by a
    /// stub reader mirroring the real reader's park branch — CI-safe, no
    /// tty / no App::run.
    #[test]
    fn park_handshake_acks_and_resumes() {
        let stop = Arc::new(AtomicBool::new(false));
        let park = Arc::new(AtomicBool::new(false));
        let acked = Arc::new(AtomicBool::new(false));
        let reader_done = Arc::new(AtomicBool::new(false));
        let handle = {
            let (stop, park, acked) = (stop.clone(), park.clone(), acked.clone());
            std::thread::spawn(move || {
                loop {
                    if stop.load(Acquire) {
                        return;
                    }
                    if park.load(Acquire) {
                        acked.store(true, Release);
                        std::thread::park();
                        continue;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
        };
        let fe = ForegroundExec {
            park,
            acked: acked.clone(),
            reader_done,
            reader: handle.thread().clone(),
        };

        fe.park_and_wait();
        assert!(acked.load(Acquire), "reader should ack the park");

        fe.unpark_reader();
        fe.park_and_wait();
        assert!(acked.load(Acquire), "reader should re-ack after unpark");

        stop.store(true, Release);
        handle.thread().unpark();
        let _ = handle.join();
    }

    /// #2610: a reader waits for a key with no end, so a stop rings it, and
    /// again until it ends: a ring before crossterm takes the signal is lost.
    /// In a process of its own, as the signal is the whole process's, and
    /// another test's bell would do.
    #[test]
    fn a_stop_rings_a_reader_again_that_missed_the_first_ring() {
        let helper = "app::proc::foreground_exec_tests::a_reader_that_ends_at_the_second_ring";
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", helper, "--ignored", "--nocapture"])
            .env(FG_HELPER, "1")
            .fork_output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success() && said.contains(ASKED),
            "{said}{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// The stand-in for the reader ends once it is told to and has heard the
    /// bell a second time.
    #[test]
    #[ignore = "run by a_stop_rings_a_reader_again_that_missed_the_first_ring"]
    fn a_reader_that_ends_at_the_second_ring() {
        if std::env::var_os(FG_HELPER).is_none() {
            return;
        }
        let rung = Arc::new(AtomicBool::new(false));
        let change = signal_hook::consts::SIGWINCH;
        signal_hook::flag::register(change, Arc::clone(&rung)).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let reader = {
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                for _ring in 0..2 {
                    while !(stop.load(Acquire) && rung.swap(false, AcqRel)) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            })
        };
        let mut handle = handle_on(reader, stop);
        assert!(
            handle.stop_within(crate::patience::HANG_GUARD),
            "the bell wasn't rung again"
        );
        println!("{ASKED}");
    }

    /// The handle of `reader`, a thread that stands in for the input reader,
    /// told to end by `stop`.
    fn handle_on(
        reader: std::thread::JoinHandle<()>,
        stop: Arc<AtomicBool>,
    ) -> super::ReaderHandle {
        super::ReaderHandle {
            stop,
            park: Arc::default(),
            acked: Arc::default(),
            reader_done: Arc::default(),
            read_err: std::sync::mpsc::channel().1,
            handle: Some(reader),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            _close_watch: None,
        }
    }

    /// #2610: a stop waits a while for the reader's end, never for good: a
    /// quit or a `^d` goes on without one that hears no bell.
    #[test]
    fn a_stop_goes_on_without_a_reader_that_hears_no_bell() {
        let (end, held) = std::sync::mpsc::channel::<()>();
        let deaf = std::thread::spawn(move || {
            let _ = held.recv();
        });
        let handle = handle_on(deaf, Arc::default());
        let stopped = std::thread::spawn(move || drop(handle));
        crate::patience::until("the stop's end", Duration::from_millis(1), || {
            stopped.is_finished()
        });
        drop(end);
    }

    /// `park_and_wait` short-circuits (does not burn the full ~200 ms
    /// deadline) when the reader has already exited, and records no ack.
    #[test]
    fn wait_short_circuits_on_reader_done() {
        let park = Arc::new(AtomicBool::new(false));
        let acked = Arc::new(AtomicBool::new(false));
        let reader_done = Arc::new(AtomicBool::new(true)); // already exited
        let dummy = std::thread::spawn(std::thread::park);
        let fe = ForegroundExec {
            park,
            acked: acked.clone(),
            reader_done,
            reader: dummy.thread().clone(),
        };

        let start = Instant::now();
        fe.park_and_wait();
        assert!(
            start.elapsed() < Duration::from_millis(150),
            "must short-circuit on reader_done, not wait the full deadline"
        );
        assert!(
            !acked.load(Acquire),
            "no ack when the reader is already done"
        );

        dummy.thread().unpark();
        let _ = dummy.join();
    }

    /// A foreground child starts in the directory it's given, and without one
    /// where spyc is.
    #[test]
    fn a_foreground_child_starts_in_the_directory_it_is_given() {
        let pwd = |cwd: Option<&std::path::Path>| {
            let args = ["-c".to_string(), "pwd -P".to_string()];
            let out =
                super::foreground_command("sh", &args, false, super::ChildPlace { cwd, env: &[] })
                    .fork_output()
                    .expect("sh runs");
            std::path::PathBuf::from(String::from_utf8(out.stdout).unwrap().trim_end())
        };
        let dir = std::fs::canonicalize(concat!(env!("CARGO_MANIFEST_DIR"), "/docs")).unwrap();
        assert_eq!(pwd(Some(&dir)), dir);
        assert_eq!(
            pwd(None),
            std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap()
        );
    }

    /// A foreground child (`$`, the editor) gets the project's `:setenv`
    /// variables.
    #[test]
    fn a_foreground_child_gets_the_projects_variables() {
        let args = [
            "-c".to_string(),
            "printf %s \"$SPYC_FG_ENV_TEST\"".to_string(),
        ];
        let env = [("SPYC_FG_ENV_TEST".to_string(), "fg".to_string())];
        let out = super::foreground_command(
            "sh",
            &args,
            false,
            super::ChildPlace {
                cwd: None,
                env: &env,
            },
        )
        .fork_output()
        .expect("sh runs");
        assert_eq!(String::from_utf8(out.stdout).unwrap(), "fg");
    }

    /// Set, [`a_foreground_shell_on_its_own_terminal`] starts its shell.
    const FG_HELPER: &str = "SPYC_TEST_FOREGROUND_SHELL";

    /// The prompt of that shell (`PS1`).
    const FG_PROMPT: &str = "FG-READY> ";

    /// A stopped (`T`) child of `parent`: its pid and what it is.
    fn stopped_child(parent: u32) -> Option<(i32, String)> {
        let parent = parent.to_string();
        if std::path::Path::new("/proc").is_dir() {
            return std::fs::read_dir("/proc").ok()?.flatten().find_map(|e| {
                let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
                let (head, rest) = stat.rsplit_once(')')?;
                let mut fields = rest.split_whitespace();
                let (state, ppid) = (fields.next()?, fields.next()?);
                let pid = e.file_name().to_str()?.parse().ok()?;
                (state == "T" && ppid == parent).then(|| (pid, format!("{head}) {state}")))
            });
        }
        let out = std::process::Command::new("ps")
            .args(["-A", "-o", "pid=,ppid=,stat=,comm="])
            .fork_output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout).lines().find_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() >= 4 && f[1] == parent && f[2].starts_with('T') {
                return Some((f[0].parse().ok()?, l.trim().to_string()));
            }
            None
        })
    }

    /// This test binary on a PTY of its own, leading a session there, running
    /// one ignored test.
    struct OnItsTerminal {
        starter: Box<dyn portable_pty::Child + Send + Sync>,
        master: Box<dyn portable_pty::MasterPty + Send>,
        seen: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    }

    impl OnItsTerminal {
        /// `helper`, a test of this module, run there with [`FG_HELPER`] set.
        fn running(helper: &str) -> Self {
            use std::io::Read;
            let pair = portable_pty::native_pty_system()
                .openpty(portable_pty::PtySize {
                    rows: 24,
                    cols: 80,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .unwrap();
            let mut cmd = crate::fork_lock::pty_command(std::env::current_exe().unwrap());
            let helper = format!("app::proc::foreground_exec_tests::{helper}");
            cmd.args([
                "--exact",
                helper.as_str(),
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ]);
            cmd.env(FG_HELPER, "1");
            let starter = crate::fork_lock::spawn_on(&*pair.slave, cmd).unwrap();
            drop(pair.slave);
            let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut reader = pair.master.try_clone_reader().unwrap();
            {
                let seen = std::sync::Arc::clone(&seen);
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = reader.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        seen.lock().unwrap().extend_from_slice(&buf[..n]);
                    }
                });
            }
            Self {
                starter,
                master: pair.master,
                seen,
            }
        }

        /// What its terminal has shown.
        fn shown(&self) -> String {
            String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
        }

        /// Wait for `text` on its terminal.
        fn shows(&self, what: &str, text: &str) {
            let mut patience = crate::patience::Patience::new(what);
            while !self.shown().contains(text) {
                patience.tick(|| format!("the terminal showed: {:?}", self.shown()));
                std::thread::sleep(Duration::from_millis(50));
            }
        }

        /// How it ends.
        fn ended(&mut self) -> portable_pty::ExitStatus {
            let mut patience = crate::patience::Patience::new("the starter ends");
            loop {
                if let Some(status) = self.starter.try_wait().unwrap() {
                    return status;
                }
                patience.tick(|| format!("the terminal showed: {:?}", self.shown()));
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// Whether a foreground child's program, its standard input `input`, has
    /// `SIGTTOU` at its default, by its starter's: at its default, then
    /// ignored. The program, a shell, traps the signal and sends it to
    /// itself: a shell can't trap a signal it was started ignoring, so it
    /// says it caught one only when it wasn't.
    fn at_default_from(input: fn() -> std::process::Stdio) -> [bool; 2] {
        let caught = || {
            let args = [
                "-c".to_string(),
                "trap 'echo caught' TTOU; kill -TTOU $$; echo ran".to_string(),
            ];
            let place = super::ChildPlace {
                cwd: None,
                env: &[],
            };
            let out = super::foreground_command("sh", &args, false, place)
                .stdin(input())
                .stdout(std::process::Stdio::piped())
                .fork_spawn()
                .expect("sh starts")
                .wait_with_output()
                .expect("sh ends");
            let said = String::from_utf8(out.stdout).unwrap();
            assert!(said.ends_with("ran\n"), "premise: the shell ran: {said:?}");
            said.starts_with("caught\n")
        };
        // SAFETY: `signal` sets this test binary's own disposition, put back
        // below; no handler runs.
        let was = unsafe { libc::signal(libc::SIGTTOU, libc::SIG_DFL) };
        let from_default = caught();
        // SAFETY: as above.
        unsafe { libc::signal(libc::SIGTTOU, libc::SIG_IGN) };
        let from_ignored = caught();
        // SAFETY: as above: what was there before the test.
        unsafe { libc::signal(libc::SIGTTOU, was) };
        [from_default, from_ignored]
    }

    /// #1718: a foreground child's program has `SIGTTOU` at its default on
    /// the terminal it takes, though its starter ignores it, as spyc does,
    /// and an ignored signal stays ignored across `exec`. The step before
    /// `exec` ignores the signal itself to take the terminal (#2136), so a
    /// starter with it at its default is asked about too.
    #[test]
    fn a_foreground_command_from_a_spyc_ignoring_sigttou_has_it_at_default() {
        let mut starter = OnItsTerminal::running("a_foreground_childs_sigttou_on_its_own_terminal");
        let status = starter.ended();
        assert!(status.success(), "{}", starter.shown());
        starter.shows("the helper says it asked", ASKED);
    }

    /// What [`a_foreground_childs_sigttou_on_its_own_terminal`] prints once
    /// it has asked.
    const ASKED: &str = "asked-both-starters";

    /// Run by
    /// [`a_foreground_command_from_a_spyc_ignoring_sigttou_has_it_at_default`],
    /// leading a session on a PTY of its own.
    #[test]
    #[ignore = "run by a_foreground_command_from_a_spyc_ignoring_sigttou_has_it_at_default"]
    fn a_foreground_childs_sigttou_on_its_own_terminal() {
        if std::env::var_os(FG_HELPER).is_none() {
            return;
        }
        let [from_default, from_ignored] = at_default_from(std::process::Stdio::inherit);
        assert!(
            from_default,
            "SIGTTOU at its default in the starter, ignored in the child's program"
        );
        assert!(
            from_ignored,
            "SIGTTOU ignored in the starter, as spyc has it, and in the child's program"
        );
        println!("{ASKED}");
    }

    /// A foreground child whose standard input is no terminal (`spyc <
    /// /dev/null`) can't take the terminal, so its program keeps its
    /// starter's `SIGTTOU`: at its default, the program would be stopped for
    /// good as it sets the terminal's modes.
    #[test]
    fn a_foreground_command_with_no_terminal_keeps_its_starters_sigttou() {
        assert_eq!(
            at_default_from(std::process::Stdio::null),
            [true, false],
            "SIGTTOU at its default in the child's program, from a starter with it at its \
             default and from one ignoring it"
        );
    }

    /// #2136: a foreground child holds its terminal before its program runs,
    /// whatever its starter's `SIGTTOU`. An interactive shell looks at once
    /// whether its group holds its terminal and stops itself if not. Started
    /// by a process that hands it nothing itself and ignores no signal (this
    /// test binary, leading a session on a PTY of its own), the shell still
    /// prompts and runs what is typed.
    #[test]
    fn a_foreground_child_holds_its_terminal_before_its_program_runs() {
        use std::io::Write;
        let mut on = OnItsTerminal::running("a_foreground_shell_on_its_own_terminal");
        let pid = on.starter.process_id().unwrap();
        let mut stopped = None;
        let mut patience = crate::patience::Patience::new("the shell prompts, or stops");
        while !on.shown().contains(FG_PROMPT) {
            stopped = stopped_child(pid);
            if stopped.is_some() {
                break;
            }
            patience.tick(|| format!("the terminal showed: {:?}", on.shown()));
            std::thread::sleep(Duration::from_millis(50));
        }
        if let Some((child, what)) = stopped {
            let _ = rustix::process::kill_process(
                rustix::process::Pid::from_raw(child).unwrap(),
                rustix::process::Signal::KILL,
            );
            let _ = on.starter.kill();
            let _ = on.starter.wait();
            panic!(
                "the shell's start stopped before its group held the terminal ({what}), so it \
                 never runs what is typed; the terminal showed: {:?}",
                on.shown()
            );
        }
        let mut keys = on.master.take_writer().unwrap();
        keys.write_all(b"echo answer-$((6*7)); exit\n").unwrap();
        keys.flush().unwrap();
        on.shows("the shell runs what is typed", "answer-42");
        let status = on.ended();
        assert!(status.success(), "the starter failed: {:?}", on.shown());
    }

    /// Run by [`a_foreground_child_holds_its_terminal_before_its_program_runs`],
    /// leading a session on a PTY of its own: an interactive shell started as
    /// spyc starts a foreground child, with no hand-over of the terminal from
    /// this side, waited for.
    #[test]
    #[ignore = "run by a_foreground_child_holds_its_terminal_before_its_program_runs"]
    fn a_foreground_shell_on_its_own_terminal() {
        if std::env::var_os(FG_HELPER).is_none() {
            return;
        }
        let env = [
            ("PS1".to_string(), FG_PROMPT.to_string()),
            ("ENV".to_string(), String::new()),
        ];
        let status = super::foreground_command(
            "sh",
            &["-i".to_string()],
            false,
            super::ChildPlace {
                cwd: None,
                env: &env,
            },
        )
        .fork_spawn()
        .expect("sh starts")
        .wait()
        .expect("sh ends");
        assert!(status.success(), "the shell: {status:?}");
    }
}
