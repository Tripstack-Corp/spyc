//! The attach client, which relays a real terminal to a jar.
//!
//! `spyc-jar attach SOCKET TOKEN_FILE` reaches a jar as a terminal or `ssh host
//! spyc-jar attach …` would reach spyc's outer jar. It puts the terminal in raw mode, sends what is typed as input, writes
//! output back, and on detach (`^\` read alone but for the terminal's own answers, or
//! last of what was typed as it connected) or the program's exit sends a fixed reset:
//! a relay that doesn't parse can't know which modes the program turned on. It knows
//! only what the program has on the terminal's stacks (`entries`), whose entries
//! below are the shell's.
//! What was typed before it started is dropped, as typed blind; what is typed
//! as it connects waits in the terminal until it can go.
//!
//! Its frames go out through an [`Outbox`](crate::client::Outbox), whose
//! writer pings the jar whenever it has had nothing to send. A write to a
//! terminal that has stopped reading (a terminal app paused while its
//! computer sleeps) waits on the output thread alone, and the jar still
//! hears from its owner inside the deadline.
//!
//! A client that isn't running can't ping: stopped, or a whole computer
//! asleep but for one of its background wakes. The jar drops it once its
//! deadline passes and records why (`owner_left`), and the client, running
//! again, finds its connection closed, asks why, and attaches again when the
//! jar dropped it for silence; a jar parked for an upgrade is asked again
//! until it answers. Any other end, a detach among them, ends it. A critical
//! kind it doesn't know ends it under the client rule (`client/rule.rs`):
//! the connection closed, no connect again, and the kind said as it ends.
//! It replays from what the terminal last showed, so nothing printed
//! meanwhile is lost, and spyc, told a terminal attached, repaints. What was typed
//! and waited to go is lost (`typed`), and how much of it is said once.

use std::borrow::Cow;
use std::io::Write;
use std::os::fd::AsFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use anyhow::Context;
use rustix::termios::{self, OptionalActions};

use crate::client::{Client, Outbox, Receiver, Refusal, UnknownKind, Unsent, Unsplit, met_in};
use crate::proto::{Msg, Role, reason};
use crate::state::{OWNER_LEFT, OwnerLeft};

mod answers;
mod entries;
mod typed;
mod window;
use answers::{Leaves, cut_in, leaves};
use entries::Entries;
pub use entries::{Left, left};
use typed::{EndsWith, Typed};
use window::Window;

/// How long `attach` waits to reach its jar.
const ATTACH_WAIT: Duration = Duration::from_secs(5);
/// How often an attached client with nothing to send pings its jar.
const ATTACH_PING: Duration = Duration::from_secs(2);
/// A jar whose socket takes no bytes for this long has stopped: past the
/// longest it reads nothing, parked for an upgrade.
const WRITE_STALL: Duration = Duration::from_secs(20);

/// When a client the jar dropped, asking it what became of it, says that it
/// waits: past the longest a jar answers nothing, parked for an upgrade.
const DESCRIBE_PATIENCE: Duration = Duration::from_secs(20);

// SPYC-TRAP(jar-outwait): the client is heard from inside the jar's deadline,
// and outwaits the jar's longest silence before taking it for gone.
const _: () = {
    assert!(ATTACH_PING.as_millis() < crate::limits::OWNER_DEADLINE.as_millis());
    assert!(WRITE_STALL.as_millis() > crate::limits::PARKED_AT_MOST.as_millis());
    assert!(DESCRIBE_PATIENCE.as_millis() > crate::limits::PARKED_AT_MOST.as_millis());
};

/// How often an attached client looks at its terminal's size.
const SIZE_POLL: Duration = Duration::from_millis(250);

/// How soon a client the jar dropped for silence asks again, while the jar
/// still holds its old lease.
const RECONNECT_RETRY: Duration = Duration::from_millis(50);

/// Why the relay ends when its program does.
const EXITED: &str = "the program exited";

/// `^\`, as dtach uses.
const DETACH: u8 = 0x1c;

/// How long a `^\` waits for the rest of an answer that the same read ended in the
/// middle of: a terminal writes an answer whole, so its rest is on its way.
const ANSWER_REST: Duration = Duration::from_millis(50);

/// End a synchronized update; save the cursor, since leaving the alternate
/// screen puts back the one saved, and on a screen its program had already left
/// that is above what the program printed as it ended; pop the one kitty keyboard entry spyc pushes,
/// on the alternate screen, before leaving it (each screen keeps its own
/// stack, and a pop after leaving, or more than one, takes the shell's); end
/// mouse reporting, alternate scroll and bracketed paste; show the mouse pointer;
/// pop the window title spyc pushed; show the cursor; reset SGR. spyc's own
/// restore (`terminal_restore_seq`) undoes the same modes, and a test there
/// compares the two with every mode spyc sets. An entry the program has taken off
/// itself is left out ([`Entries::taken_off_by`]).
const RESET: &str = "\x1b[?2026l\x1b7\x1b[<1u\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1007l\x1b[?2004l\x1b[>0p\x1b[23;0t\x1b[?25h\x1b[0m";

/// Attach this terminal to the jar at `socket` until detach or exit.
///
/// `tells` has the program show a line as the client attaches again, one that
/// repaints then and would paint over what is printed here; false when it
/// can't, and the line is printed.
pub fn run(socket: &Path, token: &[u8], tells: &dyn Fn(&str) -> bool) -> anyhow::Result<()> {
    let stdin = std::io::stdin();
    let saved = termios::tcgetattr(stdin.as_fd())?;
    let mut raw = saved.clone();
    raw.make_raw();
    termios::tcsetattr(stdin.as_fd(), OptionalActions::Now, &raw)?;
    // The terminal goes back as it was found however this ends, a panic
    // unwinding through here included.
    let entries = Shown::default();
    let given_back = GiveBack(saved, Arc::clone(&entries));
    // Keys typed before the program could be seen were typed blind: they
    // would land wherever its focus is now. Drop them, never queue them.
    let _ = termios::tcflush(stdin.as_fd(), termios::QueueSelector::IFlush);
    crate::panic_at::reached(crate::panic_at::Point::AttachRelay);
    let ended = relay(socket, token, &entries, tells);
    drop(given_back);
    let why = ended?;
    crate::said::say(format_args!("[{why}]"));
    Ok(())
}

/// The terminal's settings before the attach, put back with [`RESET`] when
/// this drops: on the way out, or as a panic unwinds.
struct GiveBack(termios::Termios, Shown);

/// What the output shown so far left on the terminal's stacks, and whether more of it
/// is to be shown.
#[derive(Default)]
struct Showing {
    entries: Mutex<Entries>,
    over: AtomicBool,
}

type Shown = Arc<Showing>;

impl Showing {
    fn lock(&self) -> std::sync::MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_over(&self) -> bool {
        self.over.load(Ordering::SeqCst)
    }
}

impl Drop for GiveBack {
    fn drop(&mut self) {
        reset(std::io::stdout(), &self.1);
        let _ = termios::tcsetattr(std::io::stdin().as_fd(), OptionalActions::Now, &self.0);
    }
}

/// Write [`RESET`] to the terminal, for what is on its stacks, once it has taken the
/// frame under way. Nothing is shown after it.
///
/// A terminal that takes nothing holds this where the write of it would wait too, and
/// not where that says so at once.
fn reset(mut out: impl Write, shown: &Shown) {
    // First, so that the relay, with frame after frame to show, doesn't keep the lock.
    shown.over.store(true, Ordering::SeqCst);
    let mut entries = shown.lock();
    let _ = out.write_all(entries.taken_off_by(RESET).as_bytes());
    let _ = out.flush();
    // A signal from here on finds the stacks the shell's.
    *entries = Entries::default();
    entries.tell();
}

/// The key the attached client sets in its jar: `ssh` when this terminal
/// reaches its machine over SSH, else `local`.
pub const TERMINAL_KEY: &str = "terminal";

/// [`TERMINAL_KEY`]'s value for a terminal that is, or isn't, over SSH.
pub const fn terminal_kind(ssh: bool) -> &'static str {
    if ssh { "ssh" } else { "local" }
}

/// The window's size as the terminal reads: 0 on a side it was never given.
fn size() -> (u16, u16) {
    termios::tcgetwinsize(std::io::stdout().as_fd()).map_or((24, 80), |w| (w.ws_row, w.ws_col))
}

/// What ends a connection, told to the relay by the thread that saw it.
enum Ended {
    /// The relay is over, and why.
    Leave(&'static str),
    /// Connection `n` closed under the client; by the client rule, when it
    /// met a critical kind the client doesn't know.
    Lost(u64, Option<UnknownKind>),
}

/// The connection keys and sizes go out on, `None` between connections.
type Link = Arc<Mutex<Option<Connected>>>;

/// A connection in use, and the window as this connection last told it: kept
/// with the connection, so a resize the last one missed is seen as one by the
/// next (#2525).
struct Connected {
    tx: Outbox,
    typed: Arc<Typed>,
    window: Window,
}

impl Connected {
    /// Look at the window, which `changed` since the last look or didn't, and
    /// tell the jar what it must hear.
    fn look_at_window(&mut self, changed: bool) {
        self.window
            .look(size(), changed, |msgs| self.tx.send_all(msgs));
    }
}

fn lock(link: &Link) -> std::sync::MutexGuard<'_, Option<Connected>> {
    link.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Relay until detach, exit or a lost connection; why it ended. A
/// connection the jar dropped for silence is made again, and what waited to go
/// on the last one is said to be left ([`typed`]), once, by `tells` or here.
fn relay(
    socket: &Path,
    token: &[u8],
    entries: &Shown,
    tells: &dyn Fn(&str) -> bool,
) -> anyhow::Result<Cow<'static, str>> {
    let (mut client, welcome) = Client::connect(socket, Role::Owner, ATTACH_WAIT, token)?;
    let Msg::Welcome { head, .. } = welcome else {
        anyhow::bail!("expected a welcome");
    };
    // Where the terminal is in the program's output, kept across connections.
    let written = Arc::new(AtomicU64::new(head));
    let link: Link = Arc::default();
    let (ended_tx, ended) = mpsc::channel();
    relay_size(&link)?;
    for n in 0.. {
        let connected = match start(client, n, &written, entries, &ended_tx) {
            Ok(connected) => connected,
            Err(e) => return met_in(&e).map(|met| met.to_string().into()).ok_or(e),
        };
        crate::pause::at("attach-linking");
        let (tx, typed) = (connected.tx.clone(), Arc::clone(&connected.typed));
        {
            let mut current = lock(&link);
            // What waits in the terminal's input was typed while this client
            // had no connection: dropped as typed blind, under the lock the
            // input thread reads under, so none of it reaches this one.
            if n > 0 {
                let _ = termios::tcflush(std::io::stdin().as_fd(), termios::QueueSelector::IFlush);
            }
            *current = Some(connected);
        }
        // Not before the first connection is in use: what is typed as the
        // client attaches would be read and go nowhere.
        if n == 0 {
            relay_input(&link, ended_tx.clone())?;
        }
        let end = loop {
            match ended.recv() {
                Ok(Ended::Lost(k, _)) if k != n => {}
                Ok(end) => break end,
                Err(_) => break Ended::Leave("ended"),
            }
        };
        lock(&link).take();
        let mut left = typed.finish(WRITE_STALL);
        let mut unsent = tx.close_and_wait(WRITE_STALL);
        if matches!(end, Ended::Lost(..)) {
            // Said by how much of it there was, so not again by its kind.
            left = typed.left(tx.typed_unsent());
            unsent.0.retain(|kind| !crate::proto::is_input(*kind));
        }
        if let Some(said) = said_unsent(unsent) {
            say_raw(&said);
        }
        let why = match end {
            Ended::Leave(why) => why.into(),
            Ended::Lost(_, Some(met)) => met.to_string().into(),
            Ended::Lost(_, None) => {
                let again = (left > 0).then(|| with_left("attached again", left));
                let mut told = false;
                let tell = || told = again.as_deref().is_some_and(tells);
                match reconnect(socket, token, &ended, tell) {
                    Ok(next) => {
                        if let Some(line) = again.filter(|_| !told) {
                            say_raw(&line);
                        }
                        client = next;
                        continue;
                    }
                    Err(why) => why,
                }
            }
        };
        return Ok(if left > 0 && why != EXITED {
            with_left(&why, left).into()
        } else {
            why
        });
    }
    Ok("ended".into())
}

/// `what`, and that `left` bytes typed may be lost.
fn with_left(what: &str, left: usize) -> String {
    format!("{what}; {left} bytes typed may not have been read")
}

/// Say `line` on the terminal while it is raw, where a line ends in `\r\n`.
fn say_raw(line: &str) {
    crate::said::say_text(format_args!("[{line}]\r\n"));
}

/// What the client says of the frames it never sent: those whose loss loses
/// something, as a quit says ([`Unsent::lost`]). A session that detaches
/// closes with the last output shown but not yet acknowledged.
fn said_unsent(unsent: Unsent) -> Option<String> {
    let lost = unsent.lost();
    (!lost.is_empty()).then(|| format!("the jar never took {lost}"))
}

/// Begin connection `n`: name the terminal, replay what it hasn't shown, give
/// its size, and relay the output on a thread of its own. A failure on the way
/// is told by what the jar sent before the connection ended
/// ([`set_up_failed`]).
fn start(
    client: Client,
    n: u64,
    written: &Arc<AtomicU64>,
    entries: &Shown,
    ended: &mpsc::Sender<Ended>,
) -> anyhow::Result<Connected> {
    crate::pause::at("attach-welcomed");
    let (mut rx, tx) = match client.split_queued(ATTACH_PING, WRITE_STALL) {
        Ok(halves) => halves,
        Err(Unsplit { mut rx, error }) => return Err(set_up_failed(&mut rx, error)),
    };
    let window = match send_start(&tx, written) {
        Ok(window) => window,
        Err(e) => return Err(set_up_failed(&mut rx, e)),
    };
    let typed = Arc::new(Typed::default());
    let answers = Arc::clone(&typed);
    relay_output(
        rx,
        tx.clone(),
        answers,
        n,
        (Arc::clone(written), Arc::clone(entries)),
        ended.clone(),
    )?;
    let (sending, out) = (Arc::clone(&typed), tx.clone());
    crate::threads::start("attach-typed", move || sending.send_on(&out))
        .context("a thread for what is typed")?;
    Ok(Connected { tx, typed, window })
}

/// What a connection starts with: the terminal, the replay and the window,
/// which it returns as it told it.
fn send_start(tx: &Outbox, written: &AtomicU64) -> std::io::Result<Window> {
    // What kind of terminal this is, sent before any input: the program reads
    // it once a terminal attaches (spyc routes OSC 52 and 9 by it).
    tx.send(&Msg::SetInfo {
        key: TERMINAL_KEY.into(),
        value: terminal_kind(std::env::var_os("SSH_CONNECTION").is_some()).into(),
    })?;
    crate::pause::at("attach-starting");
    let from = written.load(Ordering::SeqCst);
    tx.send(&Msg::Replay { from })?;
    // SPYC-TRAP(new-owner-caught-up): said even when nothing is to be sent: the
    // jar starts a new owner as far behind as the last one left it.
    tx.send(&Msg::Ack { offset: from })?;
    // The jar tells its program this owner attached (`attached`), and the
    // program repaints for it; this terminal's size is all it needs from here.
    let window = Window::starting(size());
    tx.send(&window.first())?;
    Ok(window)
}

/// Why setting up `rx`'s connection failed, read from what the jar sent
/// before the connection ended, never from the failure `e`: the critical
/// kind this client doesn't know, if the jar sent one (the client rule), or
/// else the connection's end. `e` is the answer only when the connection is
/// still open with nothing more to read.
fn set_up_failed(rx: &mut Receiver, e: std::io::Error) -> anyhow::Error {
    loop {
        match rx.recv(ATTACH_PING) {
            Ok(Some(_)) => {}
            Ok(None) => return e.into(),
            Err(end) if met_in(&end).is_some() => return end,
            Err(end) => return end.context("the connection to the jar ended"),
        }
    }
}

/// Output to the terminal, acknowledged once written, and the jar's answers to
/// what is typed; what ends connection `n` is told to the relay.
fn relay_output(
    mut rx: Receiver,
    tx: Outbox,
    typed: Arc<Typed>,
    n: u64,
    (written, entries): (Arc<AtomicU64>, Shown),
    ended: mpsc::Sender<Ended>,
) -> anyhow::Result<()> {
    crate::threads::start("attach-output", move || {
        // A panic here would otherwise leave the relay waiting on an end no
        // one sends, the screen still: the relay hears that it stopped.
        let mut told = Told(Some(ended));
        let _answered = EndsWith(&typed);
        crate::last_word::keep_the_signals_off();
        let out = std::io::stdout();
        let end = loop {
            match rx.recv(ATTACH_PING) {
                Ok(Some(Msg::Output { offset, bytes })) => {
                    crate::panic_at::reached(crate::panic_at::Point::AttachOutput);
                    if show(&out, &entries, &bytes).is_err() {
                        break Ended::Leave("the terminal went away");
                    }
                    let shown = offset + bytes.len() as u64;
                    written.store(shown, Ordering::SeqCst);
                    let _ = tx.send(&Msg::Ack { offset: shown });
                }
                Ok(Some(Msg::Exited { .. })) => {
                    let _ = tx.send(&Msg::AckExit);
                    break Ended::Leave(EXITED);
                }
                Ok(Some(Msg::Pong { n })) => typed.pong(n),
                Ok(Some(Msg::Refused { reason, .. })) => typed.refused(reason),
                // The outbox pings while there is nothing to send.
                Ok(Some(_) | None) => {}
                Err(e) => break Ended::Lost(n, met_in(&e)),
            }
        };
        told.tell(end);
    })
    .context("a thread for the program's output")?;
    Ok(())
}

/// Write `bytes` of the program's output to the terminal, and count what each part
/// leaves there as it is taken: a signal may cut off the rest. The lock is held to
/// the end of it, so a reset comes after the whole frame, and nothing after a reset.
fn show(out: impl AsFd, shown: &Shown, bytes: &[u8]) -> std::io::Result<()> {
    let mut entries = shown.lock();
    if shown.is_over() {
        return Err(std::io::ErrorKind::BrokenPipe.into());
    }
    let told = |taken: &[u8]| {
        entries.shown(taken);
        entries.tell();
    };
    crate::last_word::write_told(out, bytes, told, || shown.is_over())
}

/// Write `bytes` as the output relay does, for a test of a signal that comes then.
#[cfg(feature = "test-support")]
pub fn shows(out: impl AsFd, bytes: &[u8]) -> std::io::Result<()> {
    show(out, &Shown::default(), bytes)
}

/// How the output relay's end reaches the relay: told once, or, if the
/// thread unwinds first, that it stopped.
struct Told(Option<mpsc::Sender<Ended>>);

impl Told {
    fn tell(&mut self, end: Ended) {
        if let Some(ended) = self.0.take() {
            let _ = ended.send(end);
        }
    }
}

impl Drop for Told {
    fn drop(&mut self) {
        self.tell(Ended::Leave("the output relay stopped"));
    }
}

/// Input to the program. A read of `^\` alone detaches, the terminal's own answers
/// beside it aside, and a read that holds it among other bytes, a paste or keys,
/// goes to the program whole, but for the first ([`leaves`]). Keys typed
/// between connections were typed blind, and go nowhere: each read is made and
/// sent under the link's lock, which a reconnect holds while it drops what
/// waits and sets the next connection, so keys read under one connection never
/// go out on the next.
fn relay_input(link: &Link, ended: mpsc::Sender<Ended>) -> anyhow::Result<()> {
    let link = Arc::clone(link);
    crate::threads::start("attach-input", move || {
        let stdin = std::io::stdin();
        let mut buf = [0u8; 4096];
        let mut before = Before::default();
        let why = loop {
            // Waited for without the lock, which a reconnect needs. A
            // reconnect may drop what this saw before the lock is taken, so
            // the read under it asks again first.
            if !input_waits(&stdin) {
                break "input closed";
            }
            held_input();
            let why = relay_once(&stdin, &mut buf, &mut before, lock(&link).as_ref());
            if let Some(why) = why {
                break why;
            }
        };
        let _ = ended.send(Ended::Leave(why));
    })
    .context("a thread for the terminal's input")?;
    Ok(())
}

/// What the jar at `socket` says of itself, or why the wait for it ends. A jar
/// that doesn't answer while its lock says it runs is asked again for as long
/// as that takes: one parked for an upgrade, or stopped, answers nothing for a
/// while, and a client that took that for an end left its user at a shell
/// (#1925). The terminal says so after [`DESCRIBE_PATIENCE`], and `^\` leaves.
/// A jar whose lock is free, or gone, is gone. An answer that met a critical
/// kind this client doesn't know is the client rule's, and asks no more.
fn described(
    socket: &Path,
    ended: &mpsc::Receiver<Ended>,
) -> Result<Option<Vec<(String, String)>>, Cow<'static, str>> {
    let mut say_at = Some(Instant::now() + DESCRIBE_PATIENCE);
    loop {
        match crate::client::describe(socket) {
            Ok(fields) => return Ok(Some(fields)),
            Err(e) => {
                if let Some(met) = met_in(&e) {
                    return Err(met.to_string().into());
                }
                crate::pause::at("describe-unanswered");
            }
        }
        if crate::lock::state(socket) != crate::lock::LockState::Held {
            return Ok(None);
        }
        if let Some(why) = left_meanwhile(ended) {
            return Err(why);
        }
        if say_at.is_some_and(|at| Instant::now() >= at) {
            say_at = None;
            say_raw("the session isn't answering; waiting (^\\ leaves)");
        }
        std::thread::sleep(RECONNECT_RETRY);
    }
}

/// Why the relay ends, when a thread said so while no connection was in use.
/// The loss of a connection that is over is no reason; one that met a critical
/// kind the client doesn't know is, by the client rule.
fn left_meanwhile(ended: &mpsc::Receiver<Ended>) -> Option<Cow<'static, str>> {
    ended.try_iter().find_map(|end| match end {
        Ended::Leave(why) => Some(why.into()),
        Ended::Lost(_, met) => met.map(|met| met.to_string().into()),
    })
}

/// How often keys held for a test look for the file that lets them go.
#[cfg(debug_assertions)]
const HOLD_LOOK: Duration = Duration::from_millis(10);

/// In a debug build, keys from the terminal wait to be relayed until the
/// file `SPYC_ATTACH_HOLD_INPUT` names exists, so a test can hold them across
/// a reconnect (#1459); waiting, it makes that name with `-held` added, and
/// going on, with `-passed` (#1588). A release build reads no environment
/// for it.
#[cfg(debug_assertions)]
fn held_input() {
    if let Some(go) = crate::knobs::var_os("SPYC_ATTACH_HOLD_INPUT") {
        let mut held = go.clone();
        held.push("-held");
        let _ = std::fs::write(held, "");
        while std::fs::symlink_metadata(&go).is_err() {
            std::thread::sleep(HOLD_LOOK);
        }
        let mut passed = go;
        passed.push("-passed");
        let _ = std::fs::write(passed, "");
    }
}

#[cfg(not(debug_assertions))]
const fn held_input() {}

/// What the reads of the terminal's input before this one leave it to know.
#[derive(Default)]
struct Before {
    /// There was one, so this isn't the first.
    any: bool,
    /// The answer the last ended in the middle of, sent already.
    cut: Vec<u8>,
}

/// Read the terminal's input once and send its keys over `connected`, the
/// connection the read was made under; why input ends, when it does. With the
/// link's lock held, so it doesn't wait: nothing to read now, and it returns
/// for the next wait without it. Only the rest of an answer cut off behind a
/// `^\` is waited for here, [`ANSWER_REST`] at most each time, as keys held
/// beyond the lock could go out on the next connection.
fn relay_once(
    stdin: &std::io::Stdin,
    buf: &mut [u8],
    before: &mut Before,
    connected: Option<&Connected>,
) -> Option<&'static str> {
    if !input_within(stdin, Duration::ZERO) {
        return None;
    }
    // From the descriptor itself: std's buffer would keep keys a poll of it
    // can't see.
    let mut n = match rustix::io::read(stdin, &mut *buf) {
        Ok(0) => return Some("input closed"),
        Ok(n) => n,
        Err(rustix::io::Errno::INTR) => return None,
        Err(_) => return Some("input closed"),
    };
    let first = !std::mem::replace(&mut before.any, true);
    let detach = loop {
        match leaves(&before.cut, &buf[..n], first && n < buf.len()) {
            Leaves::At(at) => break Some(at),
            Leaves::No => break None,
            Leaves::WithTheRest => crate::pause::at("attach-answer-cut"),
        }
        // None came: what looked like an answer's start was typed.
        if n == buf.len() || !input_within(stdin, ANSWER_REST) {
            break None;
        }
        match rustix::io::read(stdin, &mut buf[n..]) {
            Ok(more @ 1..) => n += more,
            Err(rustix::io::Errno::INTR) => {}
            Ok(_) | Err(_) => break None,
        }
    };
    before.cut = cut_in(&before.cut, &buf[..n]);
    let mut keys = buf[..n].to_vec();
    if let Some(at) = detach {
        keys.remove(at);
    }
    if let Some(connected) = connected.filter(|_| !keys.is_empty()) {
        connected.typed.push(&connected.tx, &keys);
    }
    detach.map(|_| "detached")
}

/// Whether the terminal has input, or has gone, within `wait`.
fn input_within(stdin: &std::io::Stdin, wait: Duration) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let mut fds = [PollFd::new(stdin, PollFlags::IN)];
    Timespec::try_from(wait).is_ok_and(|wait| poll(&mut fds, Some(&wait)).is_ok_and(|n| n > 0))
}

/// Wait until the terminal has input, or has gone; whether it may be read.
fn input_waits(stdin: &std::io::Stdin) -> bool {
    use rustix::event::{PollFd, PollFlags, poll};
    loop {
        let mut fds = [PollFd::new(stdin, PollFlags::IN)];
        match poll(&mut fds, None) {
            Ok(_) => return true,
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => return false,
        }
    }
}

/// The window's changes, looked at every [`SIZE_POLL`]: its size, and whether
/// a `SIGWINCH` came, since a window back at its size has changed too
/// (`window.rs`). Called before the first size is read, so none is missed.
/// Between connections nothing is looked at, so the next one finds the change.
fn relay_size(link: &Link) -> anyhow::Result<()> {
    let link = Arc::clone(link);
    let changed = Arc::new(AtomicBool::new(false));
    // Refused, the size alone is looked at.
    let _ = signal_hook::flag::register(signal_hook::consts::SIGWINCH, Arc::clone(&changed));
    crate::threads::start("attach-size", move || {
        crate::hear_window_changes();
        loop {
            std::thread::sleep(SIZE_POLL);
            crate::pause::at("attach-size-look");
            if let Some(connected) = lock(&link).as_mut() {
                // Taken before the size is read: a change after it is found at
                // the next look.
                connected.look_at_window(changed.swap(false, Ordering::SeqCst));
            }
            crate::pause::at("attach-size-looked");
        }
    })
    .context("a thread for the terminal's size")?;
    Ok(())
}

/// A lost connection: attach again when the jar dropped this client for
/// silence (`owner_left` is `silent`), as when the computer slept with the
/// client stopped; else, or when it can't, why the relay ends. A client
/// that sends is heard inside the deadline, so each loss took the jar's
/// whole deadline of silence, and the reconnects can't spin. A connection
/// that meets a critical kind the client doesn't know ends it, naming the
/// kind (the client rule).
///
/// `tell` is called just before it connects, and only once the jar says that no
/// other terminal has attached since: the session looks for what it leaves as it
/// hears of the connection, and what another terminal left there must stand.
fn reconnect(
    socket: &Path,
    token: &[u8],
    ended: &mpsc::Receiver<Ended>,
    tell: impl FnOnce(),
) -> Result<Client, Cow<'static, str>> {
    let left = described(socket, ended)?.and_then(|fields| {
        fields
            .into_iter()
            .find(|(k, _)| k == OWNER_LEFT)
            .and_then(|(_, v)| OwnerLeft::from_word(&v))
    });
    match left {
        Some(OwnerLeft::Silent) => {}
        Some(OwnerLeft::Detached) => return Err("detached".into()),
        Some(OwnerLeft::Closed) | None => return Err("the connection closed".into()),
    }
    tell();
    // The jar names the reason before it releases the lease, so it may still
    // hold this client's for a moment.
    let until = Instant::now() + ATTACH_WAIT;
    loop {
        if let Some(why) = left_meanwhile(ended) {
            return Err(why);
        }
        let refused = match Client::connect(socket, Role::Owner, ATTACH_WAIT, token) {
            Ok((client, Msg::Welcome { .. })) => return Ok(client),
            Ok(_) => return Err("the connection closed".into()),
            Err(e) => match met_in(&e) {
                Some(met) => return Err(met.to_string().into()),
                None => e.downcast_ref::<Refusal>().map(|r| r.reason),
            },
        };
        match refused {
            Some(reason::OWNER_PRESENT) if Instant::now() < until => {
                std::thread::sleep(RECONNECT_RETRY);
            }
            Some(reason::OWNER_PRESENT) => return Err("another terminal attached".into()),
            _ => return Err("the connection closed".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Ended, UnknownKind, Unsent, left_meanwhile, said_unsent};
    use crate::proto::{Msg, encode};

    /// #2624: what ends the relay is heard in whatever order the threads said
    /// it, behind the loss of the connection that is being made again or not.
    #[test]
    fn an_end_told_between_connections_is_never_passed_over() {
        let met = UnknownKind { kind: 250 };
        for (told, why) in [
            (vec![], None),
            (vec![Ended::Lost(0, None)], None),
            (
                vec![Ended::Lost(0, None), Ended::Leave("detached")],
                Some("detached".to_string()),
            ),
            (vec![Ended::Lost(1, Some(met))], Some(met.to_string())),
        ] {
            let (tell, ended) = std::sync::mpsc::channel();
            for end in told {
                tell.send(end).unwrap();
            }
            assert_eq!(left_meanwhile(&ended).map(String::from), why);
        }
    }

    /// Output shown but not acknowledged as the session went, and a ping it
    /// never took, lose nothing: a detach says nothing of them. Typed input
    /// that never went is said, alone.
    #[test]
    fn only_what_is_lost_is_said_at_a_detach() {
        let kind = |msg: &Msg| encode(msg)[4];
        let ack = kind(&Msg::Ack { offset: 1 });
        let ping = kind(&Msg::Ping { n: 1 });
        let input = kind(&Msg::Input {
            bytes: b"x".to_vec(),
        });
        assert_eq!(said_unsent(Unsent(vec![])), None);
        assert_eq!(said_unsent(Unsent(vec![ack, ack, ping])), None);
        assert_eq!(
            said_unsent(Unsent(vec![ack, input, ack])),
            Some("the jar never took typed input".to_string())
        );
    }
}

#[cfg(test)]
mod shown_tests {
    //! What the client counts of a frame that the terminal has no room for yet.

    use std::io::Read as _;
    use std::time::Duration;

    use super::*;

    /// More than a pipe holds.
    const FRAME: usize = 1 << 20;

    /// One test at a time: what is told to a signal's handler is one for the process.
    static ONE: Mutex<()> = Mutex::new(());

    /// A frame on its way to a terminal that has taken some of it, and what shows it.
    struct Halfway {
        terminal: std::io::PipeReader,
        out: std::io::PipeWriter,
        entries: Shown,
        writer: std::thread::JoinHandle<std::io::Result<()>>,
    }

    impl Halfway {
        /// The frame is `first`, so much that the terminal must be read, then `last`.
        fn through(first: &str, last: &str) -> Self {
            let (mut terminal, out) = std::io::pipe().unwrap();
            let entries = Shown::default();
            // Another test's are told no more.
            Entries::default().tell();
            let mut frame = first.as_bytes().to_vec();
            frame.resize(FRAME, b'x');
            frame.extend_from_slice(last.as_bytes());
            let (to, shown) = (out.try_clone().unwrap(), Arc::clone(&entries));
            let writer = std::thread::spawn(move || show(to, &shown, &frame));
            // Room is made for a second piece, so the first was counted.
            let mut seen = vec![0; 2 * 65536];
            terminal.read_exact(&mut seen).unwrap();
            Self {
                terminal,
                out,
                entries,
                writer,
            }
        }
    }

    /// A signal may end the client before the rest of a frame is out: what the terminal
    /// took is on its stacks, and what it didn't isn't.
    #[test]
    fn what_the_terminal_took_of_a_frame_is_counted() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let mut half = Halfway::through("\x1b[>1u\x1b[22;0t", "\x1b[22;0t\x1b[22;0t");
        let told = left();
        assert_eq!((told.keyboard, told.title), (1, 1), "half way");
        drop(half.out);
        half.terminal.read_to_end(&mut Vec::new()).unwrap();
        half.writer.join().unwrap().unwrap();
        assert_eq!((left().keyboard, left().title), (1, 3), "all of it");
    }

    /// A client detaches at a terminal that takes nothing, on a descriptor that another
    /// program left non-blocking: a write there says so at once, and the frame under way
    /// keeps the client no longer than it takes to see that nothing is taken.
    #[test]
    fn a_detach_leaves_a_terminal_that_takes_nothing() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let (terminal, out) = std::io::pipe().unwrap();
        rustix::io::ioctl_fionbio(&out, true).unwrap();
        let entries = Shown::default();
        let (to, shown) = (out.try_clone().unwrap(), Arc::clone(&entries));
        let writer = std::thread::spawn(move || show(to, &shown, &vec![b'x'; FRAME]));
        crate::patience::until(
            "the terminal to be full",
            Duration::from_millis(1),
            || matches!((&out).write(b"x"), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
        );
        let resets = std::thread::spawn(move || reset(&out, &entries));
        crate::patience::until("the client to leave", Duration::from_millis(1), || {
            resets.is_finished()
        });
        assert!(writer.join().unwrap().is_err(), "the rest isn't shown");
        drop(terminal);
    }

    /// A client detaches as the terminal takes a frame: the reset comes after all of it,
    /// takes off what all of it left, and is the last the terminal is sent.
    #[test]
    fn the_reset_waits_for_the_frame_and_ends_it() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let mut half = Halfway::through("\x1b[22;0t", "\x1b[>1u");
        let (out, entries) = (half.out, Arc::clone(&half.entries));
        let resets = std::thread::spawn(move || {
            reset(&out, &entries);
            // Output that comes as the client leaves.
            let late = show(&out, &entries, b"late");
            assert!(late.is_err(), "shown after the reset");
        });
        // A reset that doesn't wait is in the pipe, or waits for room in it, by then.
        std::thread::sleep(Duration::from_millis(50));
        let mut seen = Vec::new();
        half.terminal.read_to_end(&mut seen).unwrap();
        let _ = half.writer.join().unwrap();
        let ends = seen.strip_suffix(RESET.as_bytes());
        let ends = ends.expect("the whole reset, last");
        assert!(
            ends.ends_with(b"x\x1b[>1u"),
            "the frame's end comes before it"
        );
        assert!(
            !ends[..ends.len() - 5].contains(&0x1b),
            "it is in the frame"
        );
        resets.join().unwrap();
    }
}
