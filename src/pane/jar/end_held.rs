//! Ending the program a tab's jar holds before the tab starts again: a
//! restart (`^a R`) of a tab whose jar runs (#1344, #1792).
//!
//! The program is ended through the jar, over the tab's own connection while
//! it stands ([`OwnLink`]), or as the jar's owner with this spyc's token,
//! and the jar is seen to go before anything starts. A jar another spyc owns
//! is never ended from here. Every check that can refuse the restart runs
//! before the kill, and the jar must answer the connection the kill goes
//! over first: a kill sent to a jar that isn't reading stays queued, and the
//! jar carries it out when it runs again, whatever the restart decided.
//!
//! Once the kill is sent, no timer refuses the restart: it waits for the
//! program's exit, then for the jar to go, saying so on the tab's screen.
//! It pings the jar meanwhile, so a jar keeps a connection that has nothing
//! else to say. The tab closing ends the wait, and nothing starts: its close
//! says the kill was sent and the end wasn't seen, naming the jar. So does
//! the connection the kill went over closing before the exit came, while the
//! jar may still be there ([`ToldToEnd`]). One made with the token that
//! closes as its jar goes is looked at again: a jar whose program had
//! already ended takes its socket and lock away, then closes one it has just
//! welcomed (#1695).
//!
//! A jar that has gone with no exit seen, whether after the kill
//! ([`GoneUnseen`]) or before it ([`GoneFirst`]), leaves whether the program
//! outlived it to the caller, which looks for what the program left before
//! anything starts (#1582).

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use portable_pty::ExitStatus;
use spyc_jar::client::{Client, Refusal};
use spyc_jar::proto::{JarSignal, Msg, reason};

use super::Asks;
use super::link::{Link, Lost, RESTART_PING};
use super::place::{SocketState, socket_state};
use super::take::{Holder, LET_GO_POLL, NoToken, OwnedElsewhere, holder};
use super::watch::Watch;
use super::{END_HELD_WAIT, ENDING_POLL, JarProcess, PING_EVERY, Place, REBIND_WAIT, held, tokens};

/// Give the jar `process` names up to `wait` to go, where it runs with its
/// files let go of: one that ends, or was killed, frees its lock a moment
/// before its process has gone, and isn't one that can't be reached.
pub fn wait_to_go(socket: &Path, process: Option<JarProcess>, wait: Duration) {
    let runs = || {
        let runs = super::unreached(socket, process).is_some();
        #[cfg(test)]
        if runs && let Some(goes) = AS_IT_GOES.take() {
            goes();
        }
        runs
    };
    super::link::runs_on(runs, wait);
}

#[cfg(test)]
thread_local! {
    /// What a test has happen once, on this thread, after a look finds a jar
    /// that runs with its files let go of: its process ends, in a moment no
    /// test can hold.
    pub static AS_IT_GOES: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// A restart's kill went to the program, but its exit didn't come: the
/// connection the kill went over closed first, or the tab closed. Whether
/// the program ended, nothing saw, and nothing was started.
#[derive(Debug)]
pub struct ToldToEnd(pub PathBuf);

impl std::fmt::Display for ToldToEnd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "its program was told to end in its jar at {}, but its end wasn't seen; nothing was \
             started",
            self.0.display()
        )
    }
}

impl std::error::Error for ToldToEnd {}

/// A restart's kill went, and its jar has gone without the program's end
/// being seen, as a jar that panics takes its socket and lock file with it:
/// whether the program, or what it left, outlived the jar is for the caller
/// to look (#1792, #1582).
#[derive(Debug)]
pub struct GoneUnseen(pub PathBuf);

impl std::fmt::Display for GoneUnseen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "its program was told to end in its jar at {}, which has gone, and its end wasn't \
             seen",
            self.0.display()
        )
    }
}

impl std::error::Error for GoneUnseen {}

/// A restart's jar has gone before any kill went to its program, and no
/// exit came over the tab's own connection: whether the program, or what
/// it left, outlived the jar is for the caller to look (#1792, #1582).
#[derive(Debug)]
pub struct GoneFirst(pub PathBuf);

impl std::fmt::Display for GoneFirst {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "its jar at {} has gone, and its program's end wasn't seen",
            self.0.display()
        )
    }
}

impl std::error::Error for GoneFirst {}

/// One restart's end of the jar at `socket`: what it has done and said.
struct Ending<'a> {
    socket: &'a Path,
    process: Option<JarProcess>,
    watch: Option<&'a Watch>,
    /// When a check that can refuse the restart gives up.
    until: Instant,
    /// A kill has gone to the program.
    killed: bool,
    /// A kill went to the program before this restart, and its end wasn't
    /// seen: nothing this restart says claims the program runs (#1792).
    told: bool,
    said: Vec<&'static str>,
}

impl Ending<'_> {
    /// Refused once the tab has closed: a restart it no longer wants does
    /// nothing more.
    fn wanted(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.watch.is_none_or(Watch::wanted),
            "its tab closed, so nothing was started"
        );
        Ok(())
    }

    /// Refused, saying `why`, once the checks' time is up, while no kill
    /// has gone: once one has, no timer refuses, and the restart waits.
    fn due(&self, why: impl FnOnce() -> String) -> anyhow::Result<()> {
        anyhow::ensure!(self.killed || Instant::now() < self.until, "{}", why());
        Ok(())
    }

    /// The checks' time left; once a kill has gone, a connection's own wait.
    fn left(&self) -> Duration {
        if self.killed {
            return END_HELD_WAIT;
        }
        self.until.saturating_duration_since(Instant::now())
    }

    /// Say `line` on the tab's screen, once.
    fn say(&mut self, line: &'static str) {
        if !self.said.contains(&line) {
            if let Some(w) = self.watch {
                w.say(line);
            }
            self.said.push(line);
        }
    }

    /// The kill has gone: from now on, the restart waits for its program.
    fn told_to_end(&mut self) {
        self.killed = true;
        if let Some(w) = self.watch {
            w.told_to_end(self.socket);
        }
        self.say("Its program was told to end: waiting for it to end…");
    }

    /// See the jar go, its program's exit come: it ends once its exit is
    /// collected. No timer ends the wait; the tab closing does.
    fn see_jar_go(&mut self) -> anyhow::Result<()> {
        while held(Some(self.socket), self.process).is_some() {
            self.wanted()?;
            self.say("Its program has ended: waiting for its jar to go…");
            std::thread::sleep(ENDING_POLL);
        }
        Ok(())
    }
}

/// End the program the jar at `socket` holds, through the jar, and see the
/// jar go: what a restart of its tab does before it starts anything.
/// `process` is that jar as a process, when the tab's record names it: a jar
/// that runs but can't be reached leaves the restart undone, once its end, if
/// it is ending (its files go before its process does), has been waited out.
/// A jar whose socket has gone is waited for until it binds it again (#1638).
/// `own` is the tab's own connection to the jar, which ends the program while
/// it stands, as no other connection can. `watch` is the tab's stand-in: what
/// the restart says goes on its screen, and the restart ends, starting
/// nothing, once the tab has closed.
pub fn end_held(
    place: &Place,
    socket: &Path,
    process: Option<JarProcess>,
    own: Option<&OwnLink>,
    watch: Option<&Watch>,
) -> anyhow::Result<()> {
    let _asking = watch.map(Watch::reads_while_wanted);
    let mut ending = Ending {
        socket,
        process,
        watch,
        until: Instant::now() + END_HELD_WAIT,
        killed: false,
        told: watch.is_some_and(|w| w.told_to_end_at().is_some()),
        said: Vec::new(),
    };
    ending.say("Ending its program in its jar first…");
    match end_in(place, own, &mut ending) {
        // A kill went, and a whole frame written is acted on: whatever
        // stopped the restart since, all the tab says is that the program
        // was told to end and its end wasn't seen. The cause goes, since a
        // flash shows the whole chain. So for a kill an earlier restart sent.
        // A kind the jar sent that this spyc doesn't know is still named, as
        // the client rule has it (SPYC-TRAP `jar-client-rule`).
        Err(e)
            if (ending.killed || ending.told)
                && e.downcast_ref::<ToldToEnd>().is_none()
                && e.downcast_ref::<GoneUnseen>().is_none() =>
        {
            crate::spyc_debug!("restart at {} after its kill: {e:#}", socket.display());
            let told = anyhow::Error::from(ToldToEnd(socket.to_path_buf()));
            Err(match spyc_jar::client::met_in(&e) {
                Some(met) => told.context(format!(
                    "this tab's jar sent a message this spyc doesn't know (kind {}), so the \
                     restart let go of it",
                    met.kind
                )),
                None => told,
            })
        }
        Ok(()) => {
            super::start_mark::end_seen(place, socket);
            Ok(())
        }
        ended => ended,
    }
}

/// [`end_held`]'s looks at the jar, until it has gone or the restart is
/// refused.
fn end_in(place: &Place, own: Option<&OwnLink>, ending: &mut Ending<'_>) -> anyhow::Result<()> {
    let (socket, process) = (ending.socket, ending.process);
    let start = Instant::now();
    // Each connection closed unanswered: what the jar's program does, nobody
    // has seen.
    let mut unanswered = false;
    loop {
        ending.wanted()?;
        // The tab's own connection, while it stands, holds the program
        // whatever the jar's files say (#1825).
        let standing = own.filter(|o| o.exit().is_none());
        if held(Some(socket), process).is_none() && standing.is_none() {
            // Gone once a kill went, the program's exit unseen.
            if ending.killed || ending.told {
                return Err(GoneUnseen(socket.to_path_buf()).into());
            }
            // Gone before any kill went: its end was seen only where the
            // program's exit came over the tab's own connection.
            if own.and_then(OwnLink::exit).is_some_and(|s| !lost(&s)) {
                return Ok(());
            }
            return Err(GoneFirst(socket.to_path_buf()).into());
        }
        if let Some(jar) = super::unreached(socket, process) {
            // A jar ending takes its socket and lock file away before its
            // process exits: that end is waited out, as any jar's is, within
            // the restart's wait. One that outlasts it can't be reached.
            ending.due(|| {
                format!(
                    "its jar still runs (pid {}) but can't be reached at {}; nothing was started",
                    jar.pid,
                    socket.display()
                )
            })?;
            ending.say("Its jar runs without its socket and lock file: waiting for it to go…");
            std::thread::sleep(LET_GO_POLL);
            continue;
        }
        let own = standing;
        let token = match (own, tokens::load(place, socket)) {
            (Some(_), _) => None,
            (None, Some(token)) => Some(token),
            (None, None) => {
                // This spyc can't end it, but a jar already ending (its
                // program has ended) goes by itself: wait for that, not for
                // a token.
                if ending.left().is_zero() {
                    return Err(NoToken(socket.to_path_buf()).into());
                }
                std::thread::sleep(LET_GO_POLL);
                continue;
            }
        };
        // Nothing answers at a jar's path until its next socket check puts
        // the socket back: the wait runs on from now, within `REBIND_WAIT`.
        // The tab's own connection needs no path.
        if own.is_none() && socket.symlink_metadata().is_err() {
            ending.until = ending
                .until
                .max(Instant::now() + END_HELD_WAIT)
                .min(start + REBIND_WAIT);
            ending.due(|| {
                format!(
                    "its jar at {} still runs, but its socket has gone and the jar didn't put \
                     it back; nothing was started",
                    socket.display()
                )
            })?;
            ending.say("Its jar's socket has gone: waiting for the jar to put it back…");
            std::thread::sleep(LET_GO_POLL);
            continue;
        }
        ending.due(|| {
            format!(
                "{} in its jar at {}, so nothing was started",
                if unanswered {
                    "can't tell whether its program still runs: the jar closed each connection \
                     unanswered"
                } else {
                    "its program still runs"
                },
                socket.display()
            )
        })?;
        let Some(token) = token else {
            if let Some(own) = own
                && own.end(ending)?
            {
                return Ok(());
            }
            continue;
        };
        if end_as_owner(place, &token, ending, &mut unanswered)? {
            return Ok(());
        }
    }
}

/// One try at ending the program in the jar as its owner, with this spyc's
/// `token`: whether it ended and the jar went. False to look again,
/// `unanswered` set when the jar closed the connection before answering.
fn end_as_owner(
    place: &Place,
    token: &[u8],
    ending: &mut Ending<'_>,
    unanswered: &mut bool,
) -> anyhow::Result<bool> {
    let (socket, process) = (ending.socket, ending.process);
    match super::place::connect_owner(&place.tokens, socket, ending.left(), token) {
        Ok((client, _)) => {
            if end_through(client, ending)? {
                return Ok(true);
            }
            // The kill went, and the connection closed before the exit came
            // while the jar may still be there: the end wasn't seen. Only a
            // jar ending has taken its socket away first (#1695), and the
            // loop's head waits for it to go. One killed leaves its socket.
            if ending.killed && socket_state(socket) != SocketState::Missing {
                return Err(ToldToEnd(socket.to_path_buf()).into());
            }
            // Closed before the exit came: the loop's head looks again, a
            // poll on, so a jar that drops each owner isn't asked in a spin.
            *unanswered = true;
            std::thread::sleep(LET_GO_POLL);
        }
        Err(e) => match e.downcast_ref::<Refusal>() {
            Some(r) if r.reason == reason::OWNER_PRESENT => match holder(socket) {
                Some(Holder::Other(pid) | Holder::NoWord(pid)) => {
                    return Err(OwnedElsewhere(pid).into());
                }
                Some(Holder::Met(met)) => return Err(end_met(met.into())),
                _ => std::thread::sleep(LET_GO_POLL),
            },
            _ if spyc_jar::client::met_in(&e).is_some() => return Err(end_met(e)),
            // The jar went, or lost its socket, while this connected: the
            // loop's head tells which.
            _ if held(Some(socket), process).is_none() || socket.symlink_metadata().is_err() => {}
            // A jar that closed the connection unanswered may be ending,
            // its program's exit collected: the loop's head reads its lock
            // again while time is left. A refusal is final.
            None if closed_unanswered(&e) => {
                *unanswered = true;
                std::thread::sleep(LET_GO_POLL);
            }
            _ => {
                return Err(e.context(format!(
                    "end the program in the jar at {}; nothing was started",
                    socket.display()
                )));
            }
        },
    }
    Ok(false)
}

/// `e`, from a restart's end of its tab's program, said as the client rule's
/// when it met a critical kind spyc doesn't know (SPYC-TRAP
/// `jar-client-rule`): one try, and nothing started, since nobody saw the
/// program end.
fn end_met(e: anyhow::Error) -> anyhow::Error {
    match spyc_jar::client::met_in(&e) {
        Some(met) => e.context(format!(
            "this tab's jar sent a message this spyc doesn't know (kind {}), so the restart let \
             go of it: its program may still run in the jar, and nothing was started",
            met.kind
        )),
        None => e,
    }
}

/// Whether `e` is a connection the jar closed without answering, as a jar
/// does once it is ending.
pub(super) fn closed_unanswered(e: &anyhow::Error) -> bool {
    use std::io::ErrorKind;
    e.chain().any(|cause| {
        let io =
            cause.downcast_ref::<std::io::Error>().or_else(|| {
                match cause.downcast_ref::<spyc_jar::proto::ReadError>() {
                    Some(spyc_jar::proto::ReadError::Io(e)) => Some(e),
                    _ => None,
                }
            });
        io.is_some_and(|e| {
            matches!(
                e.kind(),
                ErrorKind::UnexpectedEof
                    | ErrorKind::ConnectionReset
                    | ErrorKind::BrokenPipe
                    | ErrorKind::NotConnected
            ) || peer_closing(e)
        })
    })
}

/// Whether `e` is XNU's `EPROTOTYPE`, which it gives a send to a Unix
/// socket whose peer is closing.
#[cfg(target_os = "macos")]
fn peer_closing(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(rustix::io::Errno::PROTOTYPE.raw_os_error())
}

#[cfg(not(target_os = "macos"))]
const fn peer_closing(_: &std::io::Error) -> bool {
    false
}

/// End the program of the jar `client` owns, and see the jar go. False when
/// the jar closed the connection before the program's exit came: a jar whose
/// exit the replaced tab acknowledged ends at once, and can welcome this
/// connection just before it does (#1695). The caller looks at it again;
/// nothing here concludes the program ended. While the connection stands,
/// the exit is waited for however long it takes.
fn end_through(mut client: Client, ending: &mut Ending<'_>) -> anyhow::Result<bool> {
    let closed = |e: anyhow::Error| {
        if closed_unanswered(&e) {
            Ok(false)
        } else {
            Err(e)
        }
    };
    ending.wanted()?;
    if let Err(e) = client.send(&Msg::Signal {
        signal: JarSignal::Kill as i32,
    }) {
        return closed(e.into());
    }
    ending.told_to_end();
    // From the newest byte: only the exit matters now.
    // SPYC-TRAP(new-owner-caught-up): the ack, which the jar takes as its
    // newest byte, has it read on to that exit.
    for msg in [
        Msg::Replay { from: u64::MAX },
        Msg::Ack { offset: u64::MAX },
    ] {
        if let Err(e) = client.send(&msg) {
            return closed(e.into());
        }
    }
    // The jar lets an owner silent past its deadline go, closing the
    // connection: one waiting on the exit is heard from as the tab's is.
    let mut sent = Instant::now();
    loop {
        ending.wanted()?;
        if sent.elapsed() >= PING_EVERY {
            if let Err(e) = client.send(&Msg::Ping { n: 0 }) {
                return closed(e.into());
            }
            sent = Instant::now();
        }
        match client.recv(LET_GO_POLL) {
            Ok(Some(Msg::Exited { .. })) => break,
            Ok(Some(Msg::Output { offset, bytes })) => {
                let _ = client.send(&Msg::Ack {
                    offset: offset + bytes.len() as u64,
                });
            }
            Ok(Some(_) | None) => {}
            Err(e) => return closed(e).map_err(end_met),
        }
    }
    // A jar already gone needs no ack: the wait below sees it went.
    let _ = client.send(&Msg::AckExit);
    ending.see_jar_go()?;
    Ok(true)
}

/// A live tab's own connection to the jar its restart ends, handed to the
/// restart (#1792). The jar welcomes no other owner while it stands, so the
/// program is ended over it, and only once every check that can refuse the
/// restart has passed and the jar has answered over it: a kill sent before
/// then stays queued for a jar that isn't reading, which carries it out
/// when it runs again, whatever the restart then decided. Once handed over,
/// the tab's pane signals nothing through it, and dropped, it ends the
/// connection as a crash would: a restart that refused leaves the program
/// running in its jar.
pub struct OwnLink {
    link: Arc<Link>,
    handed: bool,
    /// What asks the program to end: here only a shell itself in front is asked
    /// before the kill.
    asks: Asks,
    /// The program is stopped: a shell that is asked goes on behind that.
    stopped: bool,
}

impl OwnLink {
    /// The connection `signals` is, while no exit or loss has come over it.
    pub fn of(signals: &super::Signals, asks: Asks, stopped: bool) -> Option<Self> {
        let own = Self {
            link: Arc::clone(&signals.0),
            handed: false,
            asks,
            stopped,
        };
        own.exit().is_none().then_some(own)
    }

    /// Hand it to the restart: the tab's pane signals nothing through it from
    /// now on.
    pub fn hand_over(&mut self) {
        self.link.handed.store(true, Ordering::Release);
        self.handed = true;
    }

    /// The jar at its other end, as the kernel recorded it when it
    /// connected, while that process runs.
    pub fn jar_process(&self) -> Option<super::JarProcess> {
        let pid = self.link.out.peer_pid().ok().filter(|pid| *pid != 0)?;
        super::process_of(pid)
    }

    /// What came over it to end it: the program's exit, or the loss of the
    /// connection.
    pub(super) fn exit(&self) -> Option<ExitStatus> {
        self.link
            .exit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether the program's exit came over it, waited for at most `wait`; not
    /// the connection's loss, which says nothing of the program.
    pub fn saw_exit(&self, wait: Duration) -> bool {
        self.exit_within(wait, false).is_some_and(|s| !lost(&s))
    }

    /// The program's exit or the connection's loss, waited for at most
    /// `wait`, and with `answer` only until the jar answers the restart's
    /// ping.
    fn exit_within(&self, wait: Duration, answer: bool) -> Option<ExitStatus> {
        self.link
            .exited
            .wait_timeout_while(
                self.link
                    .exit
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
                wait,
                |e| e.is_none() && !(answer && self.link.answered.load(Ordering::Acquire)),
            )
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .clone()
    }

    /// Whether the jar answers a ping over it before the restart's checks
    /// give up. False when the program's exit, or the connection's loss, came
    /// first.
    fn answers(&self, ending: &Ending<'_>) -> anyhow::Result<bool> {
        self.link.answered.store(false, Ordering::Release);
        if self.link.out.send(&Msg::Ping { n: RESTART_PING }).is_err() {
            return Ok(false);
        }
        loop {
            ending.wanted()?;
            if self.exit_within(ENDING_POLL, true).is_some() {
                return Ok(false);
            }
            if self.link.answered.load(Ordering::Acquire) {
                return Ok(true);
            }
            ending.due(|| {
                format!(
                    "its jar at {} didn't answer, so nothing was sent to its program and \
                     nothing was started",
                    ending.socket.display()
                )
            })?;
        }
    }

    /// End the program over it, and see the jar go. False when the exit or
    /// the connection's loss came before the jar answered: nothing was sent,
    /// and the caller looks again. Once the kill has gone, the exit is waited
    /// for however long it takes; a connection lost first is [`ToldToEnd`].
    fn end(&self, ending: &mut Ending<'_>) -> anyhow::Result<bool> {
        if !self.answers(ending)? {
            return Ok(false);
        }
        let hangs_up = self.asks.hang_up() && self.link.itself_in_front(HUNG_UP_WAIT) == Some(true);
        crate::pause::at("restart.before-kill");
        // A tab closed, or a spyc ended as a crash, since the jar answered.
        ending.wanted()?;
        // SPYC-TRAP(restart-refuses-before-kill): every check that can
        // refuse the restart is behind it, and the jar has just answered on
        // this connection; only now does the hangup or the kill go.
        let hung_up = if hangs_up {
            let asks = self.asks.given_to(Some(true), self.stopped);
            if self.link.signal_each(&asks).is_err() {
                return Ok(false);
            }
            ending.told_to_end();
            // Nothing leaves this before the kill has gone to a shell that is
            // still there. None goes to one whose exit is in. Its jar refuses
            // one that crosses the exit (SPYC-TRAP
            // `jar-hangup-leaves-the-rest`), but a 3.0 jar on Linux gives it
            // to what the shell left on its terminal, a disowned job's too.
            self.exit_within(HUNG_UP_WAIT, false)
        } else {
            None
        };
        let status = match hung_up {
            Some(status) => status,
            None => match self.killed(ending)? {
                Some(status) => status,
                None => return Ok(false),
            },
        };
        if lost(&status) {
            return Err(ToldToEnd(ending.socket.to_path_buf()).into());
        }
        ending.see_jar_go()?;
        Ok(true)
    }

    /// Kill the program, and wait for its exit or the connection's loss.
    /// `None` when the kill couldn't be sent.
    fn killed(&self, ending: &mut Ending<'_>) -> anyhow::Result<Option<ExitStatus>> {
        if self.link.signal(JarSignal::Kill).is_err() {
            return Ok(None);
        }
        ending.told_to_end();
        #[cfg(test)]
        stop_once_told(ending.socket);
        loop {
            ending.wanted()?;
            if let Some(status) = self.exit_within(ENDING_POLL, false) {
                return Ok(Some(status));
            }
        }
    }
}

/// How long a restart gives a shell it hung up on to end before it kills it,
/// as a close does, and its jar to say first whether the shell is in front. A
/// test's machine may be loaded.
const HUNG_UP_WAIT: Duration = Duration::from_millis(if cfg!(test) { 20_000 } else { 250 });

/// A test's fault: the restart's worker ending the jar at a socket listed
/// here stops once its kill has gone, as a panic stops it.
#[cfg(test)]
pub static STOPS_ONCE_TOLD: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Stop here, as a panic does, where a test listed `socket` (once).
#[cfg(test)]
fn stop_once_told(socket: &Path) {
    let mut at = STOPS_ONCE_TOLD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(i) = at.iter().position(|s| s == socket) {
        at.remove(i);
        drop(at);
        panic!("a test's fault: the restart's worker stops once its kill went");
    }
}

/// Whether `status` is a connection's loss, not the program's exit.
fn lost(status: &ExitStatus) -> bool {
    Lost::ALL.iter().any(|l| status.signal() == Some(l.label()))
}

impl Drop for OwnLink {
    fn drop(&mut self) {
        if self.handed {
            self.link.out.abort();
        }
    }
}

impl super::Signals {
    /// Whether the tab's restart holds this connection ([`OwnLink`]).
    pub fn handed_over(&self) -> bool {
        self.0.handed.load(Ordering::Acquire)
    }
}
