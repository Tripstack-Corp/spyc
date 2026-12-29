//! How a signal ends spyc, or a `spyc attach`: its terminal given back, then gone.
//!
//! The terminal's writer may be in the middle of a frame, and its write may wait for a
//! terminal that hasn't read what it has: a write beside it is refused, or lands inside
//! the frame. So the handler takes the last word (`spyc_jar::last_word`), waits until the
//! writer is done, and writes for as long as the terminal has no room. A second bounds
//! that, for a terminal that has gone or never reads again.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};

use spyc_jar::last_word;

use crate::fs::ops::{Left, end_with_the_last, take_away_now};

/// Set while spyc waits for its own jar at start (`pane::jar::session`): a
/// SIGTERM then stops that wait, which says where the jar is, and doesn't
/// end spyc in [`signal_terminate`].
static TERMINATE_STOPS_A_WAIT: AtomicBool = AtomicBool::new(false);

/// Leave SIGTERM to spyc's wait for its own jar, or take it back.
pub fn leave_terminate_to_a_wait(on: bool) {
    TERMINATE_STOPS_A_WAIT.store(on, Ordering::SeqCst);
}

/// How many `SIGINT`s have come: a `^c` typed while raw mode is off.
static INTERRUPTS: AtomicU32 = AtomicU32::new(0);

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
/// A clipboard helper that hasn't been sent all of its text ends with it, first, lest it
/// takes a part for the whole. So do the remote hosts' ssh masters: each is in a session of
/// its own, which no hangup of the terminal reaches (one still being started is
/// waited for, two seconds at most). Then the terminal is given back, and the
/// folder of each copy still running removed, for a second at most. A folder with a
/// tree in it is for its own thread to remove, which may want a lock of the thread
/// that this stopped: the handler returns then, and that thread ends spyc.
///
/// Async-signal-safe by construction: `write` of strings built at startup to a
/// descriptor that never waits (`RESTORE_OUT`), `poll` of nothing, `tcsetattr`,
/// `alarm`, `pthread_sigmask`, `getpid`, atomics, the calls of [`take_away_now`],
/// then `_exit`. No allocation, no locks, no stdio (`exit` would run atexit
/// handlers and flush buffers — neither is safe here).
extern "C" fn signal_terminate(sig: libc::c_int) {
    // A stop of spyc's wait for its own jar: signal-hook's handler calls this
    // one first, then hands the signal to that wait.
    if sig == libc::SIGTERM && TERMINATE_STOPS_A_WAIT.load(Ordering::SeqCst) {
        return;
    }
    // A program spyc starts is a copy of spyc at first, handler and all: the terminal,
    // the masters and the folders are its parent's.
    if std::process::id() != OURS.load(Ordering::SeqCst) {
        // SAFETY: `_exit` is async-signal-safe.
        unsafe { libc::_exit(128 + sig) }
    }
    // Neither signal comes to this thread again, so none of this begins on top of
    // itself. A closed window's or a logout's second one may come to another: the first
    // goes on.
    last_word::keep_the_signals_off();
    if ENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    crate::clipboard::helper::end_from_a_signal_handler();
    crate::remote::own_session::end_from_a_signal_handler();
    ENDED_BY.store(sig, Ordering::SeqCst);
    if !UNTIMED.load(Ordering::SeqCst) {
        let late = signal_late as *const () as libc::sighandler_t;
        // SAFETY: both are async-signal-safe, and so is `signal_late`.
        unsafe {
            libc::signal(libc::SIGALRM, late);
            libc::alarm(1);
        }
    }
    let mut words = None;
    // 128 + signum is the shell's own convention for death by signal.
    let status = 128 + sig;
    let mut given = false;
    for looks in 0_u32.. {
        // What a client's terminal is sent goes by what the writer's last frame left
        // on its stacks, so it is put together once that has ended.
        if !given
            && last_word::is_ours(looks >= CUT_AFTER.load(Ordering::SeqCst))
            && words.get_or_insert_with(|| LastWords::of(sig)).said()
        {
            put_the_settings_back();
            given = true;
        }
        match take_away_now() {
            Left::Nothing if given => break,
            Left::Trees if given && end_with_the_last(status) => return,
            _ => {}
        }
        // SAFETY: `poll` of nothing, a wait that a signal handler may make.
        unsafe { libc::poll(std::ptr::null_mut(), 0, 1) };
    }
    // SAFETY: as above.
    unsafe { libc::_exit(status) }
}

/// Once a signal is ending spyc, its loop goes no further: a key, or an agent's call,
/// has nothing more to start.
pub fn stop_if_ending() {
    if ENDING.load(Ordering::SeqCst) {
        last_word::stop_for_good();
    }
}

/// The process the handlers were installed in.
static OURS: AtomicU32 = AtomicU32::new(0);
/// A signal is ending spyc.
static ENDING: AtomicBool = AtomicBool::new(false);
/// The signal [`signal_terminate`] ends spyc for.
static ENDED_BY: AtomicI32 = AtomicI32::new(0);
/// Set when a test asks for no second to end in (`fs::ops::untimed`).
static UNTIMED: AtomicBool = AtomicBool::new(false);

/// How many looks, a millisecond or more apart, the writer has to finish its frame in.
/// One that a slow terminal takes longer over, an image, is cut then, which leaves the
/// rest of the second for the terminal to make room for the last words. A test of what
/// follows a whole frame puts it off.
static CUT_AFTER: AtomicU32 = AtomicU32::new(200);

/// `SIGALRM` once [`signal_terminate`] has waited long enough: die without the rest. The
/// terminal may not have been given back; its settings wait for nothing.
extern "C" fn signal_late(_: libc::c_int) {
    put_the_settings_back();
    // SAFETY: `_exit` is async-signal-safe.
    unsafe { libc::_exit(128 + ENDED_BY.load(Ordering::SeqCst)) }
}

fn put_the_settings_back() {
    if let Some(termios) = super::ORIGINAL_TERMIOS.get() {
        // SAFETY: `tcsetattr` is async-signal-safe, and is handed settings that
        // `tcgetattr` filled in.
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, termios) };
    }
}

/// The most entries a signal takes off one stack.
const MOST: usize = 9;

/// What gives a `spyc attach`'s terminal back, for its handler: spyc's restore apart
/// from what takes an entry off a stack, of which it writes as many as its session's
/// spyc has there ([`spyc_jar::attach::left`]). One more would be the shell's.
struct ClientRestore {
    /// Up to the alternate screen's end, and after it.
    parts: [String; 2],
    /// [`MOST`] pops of the keyboard's stack, of the title's, and of the title's on
    /// the terminal that tmux is in.
    pops: [String; 3],
}

static CLIENT_RESTORE: std::sync::OnceLock<ClientRestore> = std::sync::OnceLock::new();

const POP_KEYBOARD: &str = "\x1b[<1u";
const LEAVE: &str = "\x1b[?1049l";

/// Have the handler give the terminal back as a `spyc attach`'s: `restore`, which ends
/// with one of `pop_title`, the terminal's own and that of the one tmux is in.
pub(super) fn restore_as_client(restore: &str, pop_title: [&str; 2]) {
    let (first, rest) = restore
        .split_once(&format!("{POP_KEYBOARD}{LEAVE}"))
        .expect("the restore pops the keyboard's entry and leaves the screen");
    let [title, around_tmux] = pop_title;
    let rest = rest
        .strip_suffix(around_tmux)
        .or_else(|| rest.strip_suffix(title))
        .expect("the restore pops the title last");
    let _ = CLIENT_RESTORE.set(ClientRestore {
        parts: [first, rest].map(String::from),
        pops: [POP_KEYBOARD, title, around_tmux].map(|pop| pop.repeat(MOST)),
    });
}

impl ClientRestore {
    fn words(&self, left: spyc_jar::attach::Left) -> [&str; 7] {
        let [first, rest] = &self.parts;
        let [keyboard, title, around_tmux] = &self.pops;
        let many = |pops: &'_ str, many: u8| pops.len() / MOST * usize::from(many).min(MOST);
        [
            first,
            &keyboard[..many(keyboard, left.keyboard)],
            LEAVE,
            &keyboard[..many(keyboard, left.keyboard_below)],
            rest,
            &title[..many(title, left.title)],
            &around_tmux[..many(around_tmux, left.title_around_tmux)],
        ]
    }
}

/// What the terminal is still to be sent: what gives it back, and for a `spyc attach`
/// ended by SIGTERM why.
struct LastWords<const N: usize>([&'static [u8]; N]);

impl LastWords<8> {
    /// Nothing for a signal that comes before the terminal is taken.
    fn of(sig: libc::c_int) -> Self {
        let in_tmux = super::RESTORE_IN_TMUX.load(Ordering::SeqCst);
        let restore = super::RESTORE_SEQ[usize::from(in_tmux)].get();
        let said = super::TERMINATED_SAYS
            .get()
            .filter(|_| sig == libc::SIGTERM);
        let said = said.map_or("", String::as_str);
        let gives_back = CLIENT_RESTORE.get().map_or_else(
            || [restore.map_or("", String::as_str), "", "", "", "", "", ""],
            |client| client.words(spyc_jar::attach::left()),
        );
        let mut words = [said; 8];
        words[..7].copy_from_slice(&gives_back);
        Self(words.map(str::as_bytes))
    }
}

impl<const N: usize> LastWords<N> {
    /// Write on from where the last write ended, until the terminal has no room: whether
    /// that was all of it, or no one is there to take it.
    fn said(&mut self) -> bool {
        use std::os::fd::AsFd as _;
        let out = super::RESTORE_OUT
            .get()
            .map_or_else(rustix::stdio::stdout, |out| out.as_fd());
        self.said_by(|bytes| rustix::io::write(out, bytes))
    }

    fn said_by(&mut self, mut write: impl FnMut(&[u8]) -> rustix::io::Result<usize>) -> bool {
        use rustix::io::Errno;
        for left in &mut self.0 {
            while !left.is_empty() {
                match write(left) {
                    Ok(0) | Err(Errno::AGAIN) => return false,
                    Ok(n) => *left = left.get(n..).unwrap_or_default(),
                    Err(Errno::INTR) => {}
                    Err(_) => return true,
                }
            }
        }
        true
    }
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
    OURS.store(std::process::id(), Ordering::SeqCst);
    // Here, since the handler can't ask.
    UNTIMED.store(crate::fs::ops::untimed(), Ordering::SeqCst);
    // Signal handler installation is not exposed safely through `rustix` /
    // `signal-hook` for our exact need (SIG_IGN inheritance for SIGTTOU) — see
    // the function-level doc above.
    // SAFETY: each disposition is `SIG_IGN` or an `extern "C" fn(c_int)`, and
    // both handlers are async-signal-safe (see [`signal_terminate`]).
    unsafe {
        // libc::signal returns the previous handler; we don't care
        // about it. SIG_ERR ⇒ failure, but on a sane Unix this
        // doesn't fail for a regular handler install.
        let h = signal_noop as *const () as libc::sighandler_t;
        libc::signal(libc::SIGINT, h);
        libc::signal(libc::SIGQUIT, h);
        libc::signal(libc::SIGTTOU, libc::SIG_IGN);
        // SIGTERM / SIGHUP mean "terminate" and must not skip the terminal
        // restore — see [`signal_terminate`].
        let t = signal_terminate as *const () as libc::sighandler_t;
        libc::signal(libc::SIGTERM, t);
        libc::signal(libc::SIGHUP, t);
    }
}

#[cfg(test)]
#[path = "signal_end_tests.rs"]
mod tests;
