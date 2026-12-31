//! The owner's end of a pane's jar, as `portable-pty`'s traits: [`JarMaster`]
//! and [`JarChild`] stand in for the PTY master and the child, so `PtyHost`
//! drives a jarred program as it drives a local one.
//!
//! One reader thread takes the jar's frames. Output goes to `PtyHost`'s reader
//! through a bounded channel, whose backpressure paces the program, and is
//! acknowledged once handed over ([`Acks`]). Everything spyc sends goes through the
//! connection's [`Outbox`], whose own thread does the writing and the pings.
//! The foreground process group and the exit arrive as frames and are kept, so
//! no call here waits on the jar.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, mpsc};
use std::time::{Duration, Instant};

use anyhow::Context;
use portable_pty::{Child, ChildKiller, ExitStatus, MasterPty, PtySize};
use spyc_jar::client::{Outbox, Receiver, UnknownKind};
use spyc_jar::proto::reason::UPGRADE_FAILED;
use spyc_jar::proto::{JarSignal, Msg};
use spyc_jar::record::Said;

use super::offsets::Offsets;
use super::place::{SocketState, state_after_end};
use super::repaint::Repaint;
use super::watch::{Starting, Watch};

mod acks;
mod gone;
mod input;
mod silence;
mod undelivered;

use gone::{GoneChild, GoneMaster, NoteReader};
use input::JarWriter;

pub(super) use acks::Acks;
pub(super) use input::Answers;
pub(super) use undelivered::Undelivered;
pub use undelivered::bytes_of;

/// What every half of one jarred pane shares.
pub(super) struct Link {
    pub out: Outbox,
    /// The program's process here; 0 for one on another host.
    pub pid: u32,
    /// The process group the program leads, by its own host's number: only to be
    /// compared with `fg`.
    pub leads: u32,
    /// The jar's process, learned as the connection was made; `None` when
    /// the socket or the process table couldn't say.
    pub jar: Option<super::JarProcess>,
    /// The host of a jar on another one (#2182).
    pub far: Option<String>,
    /// Its program ended before this spyc had the jar: its tab says so.
    pub ended_away: bool,
    /// The foreground process group the jar last reported; 0 unknown.
    pub fg: AtomicU32,
    pub exit: Mutex<Option<ExitStatus>>,
    pub exited: Condvar,
    /// Which jar offset each byte handed to the pane came from.
    pub offsets: Mutex<Offsets>,
    /// When the terminal's replies may reach the program again.
    pub gate: ReplayGate,
    /// The PTY's size as the pane has it: a repaint's size a row off is
    /// never kept here.
    pub size: Mutex<PtySize>,
    /// What this connection last told the jar it holds, by key.
    pub told: Mutex<Vec<(String, String)>>,
    /// The jar's answer to the upgrade this connection asked for.
    pub upgrade: Mutex<Option<super::UpgradeAnswer>>,
    pub upgrade_answered: Condvar,
    /// Upgrades asked over this connection the jar hasn't answered yet: a
    /// refusal that an upgrade failed answers one of them before any input
    /// frame (#2073). Another client's upgrade counts as an answer too, so
    /// it can be 0 while the tab's own request waits (#2123).
    pub upgrades_unanswered: AtomicU32,
    /// What the jar refused of this connection's requests, for the user to
    /// hear: input it couldn't take, said as a full input queue is.
    pub notes: Mutex<Vec<String>>,
    /// Wakes whoever says the notes, once a pane is around the link.
    pub notice: Mutex<Option<crate::pane::PaneWake>>,
    /// The jar has answered nothing for a while after a ping (`silence`): its
    /// tab says so until its next frame. The connection stands.
    pub silent: AtomicBool,
    /// `silent` changed since the tab last looked.
    pub silence_changed: AtomicBool,
    /// The deadline the connection's close was last handed.
    #[cfg(test)]
    pub closed_until: Mutex<Option<std::time::Instant>>,
    /// Holds the parser worker once its parsed bytes reach the jar's head,
    /// before it notes the replay's end ([`super::SnapshotSink::hold_replay_note`]).
    #[cfg(test)]
    pub replay_note: super::fake::Reading,
    /// Holds the reader once it has read the connection's end, before it tells
    /// anyone ([`super::Signals::hold_end_note`]).
    #[cfg(test)]
    pub end_note: super::fake::Reading,
    /// The critical kind the jar sent that spyc doesn't know, once the client
    /// rule closed this connection on it: the tab's fact, which keeps it from
    /// being taken back on spyc's own (SPYC-TRAP `jar-client-rule`).
    pub met: OnceLock<UnknownKind>,
    /// The tab's restart holds this connection (`end_held::OwnLink`): the
    /// pane signals nothing through it, and output the pane is gone for is
    /// read and dropped, so the program's exit still comes.
    pub handed: AtomicBool,
    /// The host is being ended (`PtyHost::shutdown`) and takes no more
    /// output: what still comes is read and dropped, so the program's exit is
    /// reached, acknowledged and told.
    pub untaken: AtomicBool,
    /// spyc ended this connection itself, its jar and program to run on
    /// (`Signals::sever`).
    pub severed: AtomicBool,
    /// The connection to a far jar ended, spyc not having ended it: its tab is
    /// taken back (`remote::back`).
    pub lost: AtomicBool,
    /// The jar answered the restart's ping ([`RESTART_PING`]) over it.
    pub answered: AtomicBool,
    /// Who waits for the jar to describe itself over it.
    pub described: super::kitty_owner::Described,
    /// When a far jar is next sent a snapshot.
    pub copies: super::snapshots::Copies,
    /// How far the jar has been told that its output is read.
    pub acks: Acks,
    /// Its answers to who is in front of the terminal.
    pub front: super::front::Front,
    /// The jar's answers to the input sent over it (#2073).
    pub input: input::Answers,
    /// What a far jar never answered for, its connection failed.
    pub undelivered: Undelivered,
}

impl Link {
    /// The PTY's size as the pane has it.
    pub(super) fn rows_cols(&self) -> (u16, u16) {
        let size = self.size.lock().unwrap_or_else(PoisonError::into_inner);
        (size.rows, size.cols)
    }

    /// Give the program `rows` x `cols` without keeping it as the pane's
    /// size: a repaint's size a row off.
    fn resize_pty(&self, rows: u16, cols: u16) {
        let _ = self.out.send(&Msg::Resize {
            rows,
            cols,
            px_w: 0,
            px_h: 0,
        });
    }

    /// Give the program the pane's own size again, which a resize meanwhile
    /// may have changed.
    fn resize_pty_back(&self) {
        let size = *self.size.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = self.out.send(&Msg::Resize {
            rows: size.rows,
            cols: size.cols,
            px_w: size.pixel_width,
            px_h: size.pixel_height,
        });
    }
}

/// `JAR_PROTOCOL.md` R15a: a replayed tail makes the engine see the program's
/// old queries again, and the program must never get a second answer to a
/// question it asked before the crash. The parser asks the gate with the jar
/// offset it has parsed to when it has answers to send (#1432): an answer to
/// bytes up to the jar's head at the takeover is the replay's, and dropped;
/// the first to bytes past it opens the gate for good. No clock: the parser's
/// own count decides.
pub(super) struct ReplayGate {
    /// The jar's head when this spyc took over: the bytes before it are
    /// replay. `None`: nothing to replay.
    live_from: Option<u64>,
    open: AtomicBool,
    /// Whether the kitty keyboard flags were on once the pane had parsed up
    /// to the head: `None` until it has.
    ended_with_flags: Mutex<Option<bool>>,
}

impl ReplayGate {
    /// A gate with nothing to replay.
    pub(super) const fn open() -> Self {
        Self {
            live_from: None,
            open: AtomicBool::new(true),
            ended_with_flags: Mutex::new(None),
        }
    }

    /// A gate closed to answers to the bytes before `head`.
    pub(super) const fn until(head: u64) -> Self {
        Self {
            live_from: Some(head),
            open: AtomicBool::new(false),
            ended_with_flags: Mutex::new(None),
        }
    }

    /// The jar's head when this spyc took over; 0 with nothing to replay.
    pub(super) fn live_from(&self) -> u64 {
        self.live_from.unwrap_or(0)
    }

    /// Where in a frame of the jar's bytes `offset..end` the replay ends: the
    /// count of its bytes before the head, or 0 when the frame doesn't
    /// span it.
    pub(super) fn cut_in(&self, offset: u64, end: u64) -> usize {
        match self.live_from {
            Some(head) if offset < head && head < end => {
                usize::try_from(head - offset).expect("a frame's length fits in usize")
            }
            _ => 0,
        }
    }

    /// Whether answers the parser made having parsed the jar's bytes up to
    /// `parsed_to` go to the program: those past the replay do, and every
    /// answer after them.
    pub(super) fn passes(&self, parsed_to: u64) -> bool {
        if self.open.load(Ordering::Acquire) {
            return true;
        }
        let live = self.live_from.is_none_or(|head| parsed_to > head);
        if live {
            self.open.store(true, Ordering::Release);
        }
        live
    }

    /// The pane has parsed up to the head, the flags `on` there or not.
    pub(super) fn replay_ended(&self, on: bool) {
        self.ended_with_flags
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(on);
    }

    /// Whether the pane has parsed up to the head.
    pub(super) fn has_ended(&self) -> bool {
        self.ended_with_flags
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Whether the pane has parsed up to the head and found the flags off
    /// there.
    pub(super) fn ended_with_flags_off(&self) -> bool {
        *self
            .ended_with_flags
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            == Some(false)
    }
}

impl Link {
    /// Keep the jar's answer to an upgrade, and wake its waiter. The
    /// connection's end answers only an upgrade not answered yet.
    pub(super) fn answer_upgrade(&self, answer: super::UpgradeAnswer) {
        use super::UpgradeAnswer::{Ended, Lost};
        let mut kept = self.upgrade.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.is_none() || !matches!(answer, Lost | Ended) {
            *kept = Some(answer);
        }
        drop(kept);
        self.upgrade_answered.notify_all();
    }

    /// The jar's answer to an upgrade asked over this connection.
    fn answer_asked_upgrade(&self, answer: super::UpgradeAnswer) {
        self.upgrade_waited();
        self.answer_upgrade(answer);
    }

    /// Whether an upgrade asked over this connection waited for an answer,
    /// which it now has.
    fn upgrade_waited(&self) -> bool {
        self.upgrades_unanswered
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
            .is_ok()
    }

    /// A refusal the jar sent: an upgrade's answers its waiter, one between
    /// the input's pongs answers that frame, and one nobody waits on is
    /// still said, never dropped. Its text came off the socket, so only what
    /// a client shows of it goes on.
    ///
    /// The jar refuses an `Input` frame in the order of the connection's
    /// frames: while its inbox is full (`INVALID`), or once this
    /// connection's lease has gone (`ROLE_NOT_PERMITTED`). Its upgrade
    /// thread sends an upgrade's refusal whenever the upgrade ends, out of
    /// that order, so it can fall between an input frame's pongs; its reason
    /// says whose it is. Busy and rejected are an upgrade's alone (version
    /// 1's reasons 5 and 6), so they never answer a frame, whatever the
    /// count of upgrades says: an upgrade another client asked for lowers it
    /// too (#2123). The one jar that refuses input with an upgrade's reason
    /// is one held after a failed upgrade, which refuses every frame with
    /// `UPGRADE_FAILED`; it tells each connection so first, unasked, and
    /// that answers the upgrade asked over it. So `UPGRADE_FAILED` answers
    /// an upgrade while one waits, and only then the frame.
    fn heard_refusal(&self, reason: u16, why: &str) {
        let why = spyc_jar::clean::shown(why, spyc_jar::client::SHOWN_AT_MOST);
        let Some(answer) = super::UpgradeAnswer::refused(reason, why.clone()) else {
            if !self.input.refusal(reason, &why) {
                self.refused(&why);
            }
            return;
        };
        let waited = self.upgrade_waited();
        let may_be_inputs = !waited && reason == UPGRADE_FAILED;
        if !(may_be_inputs && self.input.refusal(reason, &why)) {
            self.answer_upgrade(answer);
        }
    }

    /// Keep what the jar refused, `why`, as a note for the user, and wake
    /// whoever says it. The note is the jar's text, whatever it says: a
    /// client acts on a refusal's reason, never its text (version 1's rule).
    fn refused(&self, why: &str) {
        self.say(format!("its jar refused a request: {why}"));
    }

    /// Keep `note` for the user, and wake whoever says it.
    fn say(&self, note: String) {
        let mut notes = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        if notes.last() != Some(&note) {
            notes.push(note);
        }
        drop(notes);
        self.wake();
    }

    /// Whether the jar is answering, as its tab says; a change wakes the tab.
    fn set_silent(&self, silent: bool) {
        if self.silent.swap(silent, Ordering::AcqRel) != silent {
            self.silence_changed.store(true, Ordering::Release);
            self.wake();
        }
    }

    /// Wake whoever says what this link has to say, if anyone yet.
    fn wake(&self) {
        let notice = self
            .notice
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(wake) = notice {
            wake();
        }
    }

    /// Whether the connection has its exit: the program's, or its own end.
    pub(super) fn has_ended(&self) -> bool {
        let exit = self.exit.lock().unwrap_or_else(PoisonError::into_inner);
        exit.is_some()
    }

    /// Whether the program's own exit is in: a connection's end is none.
    pub(super) fn program_ended(&self) -> bool {
        let exit = self.exit.lock().unwrap_or_else(PoisonError::into_inner);
        exit.as_ref()
            .is_some_and(|s| Lost::ALL.iter().all(|l| s.signal() != Some(l.label())))
    }

    fn set_exit(&self, status: ExitStatus) {
        self.exit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(status);
        self.exited.notify_all();
        self.input.end();
    }

    pub(super) fn signal(&self, signal: JarSignal) -> io::Result<()> {
        self.signal_each(&[signal])
    }

    /// Have the jar signal its program with each of `signals`, in one write.
    pub(super) fn signal_each(&self, signals: &[JarSignal]) -> io::Result<()> {
        // The outbox may take one for a moment after the connection ended.
        if self.has_ended() && !self.program_ended() {
            return Err(io::Error::other("the connection to its jar has ended"));
        }
        let frame = |signal: &JarSignal| Msg::Signal {
            signal: *signal as i32,
        };
        self.out
            .send_all(&signals.iter().map(frame).collect::<Vec<_>>())
    }
}

/// The ping a restart sends before its kill, which the jar answers in
/// order: this reader's own count up from 1, so never reach it.
pub(super) const RESTART_PING: u64 = u64::MAX;

/// Cancel (`CAN`): the byte that returns a VT parser to its ground state from
/// inside any sequence, handed to the pane before the first byte after a gap,
/// which may begin inside one.
pub(super) const RESYNC: u8 = 0x18;

/// How long [`JarChild::wait`] waits for the exit of a program it was told
/// to kill: a jar that never reports one can't hold spyc's shutdown.
pub(super) const EXIT_WAIT: Duration = Duration::from_secs(2);

/// Run the reader thread for the connection `rx`, handing output to `bytes`.
pub(super) fn read_frames(
    mut rx: Receiver,
    link: &Link,
    bytes: &mpsc::SyncSender<Vec<u8>>,
    socket: &std::path::Path,
    repaint_hold: Duration,
) {
    let mut repaint = Repaint::new(repaint_hold);
    let began = Instant::now();
    let mut silence = silence::Silence::since(began.elapsed());
    let mut pings = 0u64;
    let pane_gone = |sent: Result<(), mpsc::SendError<Vec<u8>>>| {
        sent.is_err()
            && !link.handed.load(Ordering::Acquire)
            && !link.untaken.load(Ordering::Acquire)
    };
    loop {
        let now = Instant::now();
        if repaint.ran_out(now) {
            link.acks.ack_the_rest(&link.out);
            link.resize_pty_back();
        }
        let since = now.duration_since(began);
        link.acks.ack_if_due(since, &link.out);
        if silence.ping_due(since) {
            pings += 1;
            let _ = link.out.send(&Msg::Ping { n: pings });
        }
        if silence.overdue(since) {
            link.set_silent(true);
        }
        let until_due = silence.until_due(since);
        let wait = repaint
            .left(now)
            .map_or(until_due, |left| left.min(until_due));
        let got = rx.recv(wait);
        if matches!(got, Ok(Some(_))) {
            silence.spoke(began.elapsed());
            link.set_silent(false);
        }
        match got {
            Ok(Some(Msg::Output { offset, bytes: b })) => {
                let end = offset + b.len() as u64;
                let jumped = {
                    let mut offsets = link.offsets.lock().unwrap_or_else(PoisonError::into_inner);
                    offsets.front_is(link.fg.load(Ordering::Relaxed));
                    offsets.hand(offset, b.len() as u64)
                };
                if jumped && pane_gone(bytes.send(vec![RESYNC])) {
                    break;
                }
                if jumped {
                    after_gap(link, &mut repaint, end);
                }
                // The replay's end and live output can come in one frame (the
                // jar coalesces them); split there, so the parser never
                // answers a replayed query and a live one from one chunk.
                let cut = link.gate.cut_in(offset, end);
                let (replayed, live) = b.split_at(cut);
                if !replayed.is_empty() && pane_gone(bytes.send(replayed.to_vec())) {
                    break;
                }
                if !live.is_empty() && pane_gone(bytes.send(live.to_vec())) {
                    break;
                }
                (link.acks).read_through(end, began.elapsed(), &link.out);
            }
            Ok(Some(Msg::Exited { code, signaled })) => {
                let status = exit_told(code, signaled, socket, bytes);
                if link.ended_away {
                    let _ = bytes.send(vec![RESYNC]);
                    let _ = bytes.send(ENDED_AWAY.into());
                }
                // Before the exit is told: a quit closes the connection once
                // it has it, and an ack sent after that is refused, so a jar
                // that keeps its exit until it is read would stay for good.
                link.acks.ack_the_rest(&link.out);
                let _ = link.out.send(&Msg::AckExit);
                link.set_exit(status);
                break;
            }
            Ok(Some(Msg::Foreground { pgid })) => link.fg.store(pgid, Ordering::Release),
            Ok(Some(Msg::Resized { offset, rows, cols })) => {
                repaint.applied((rows, cols), offset, Instant::now());
            }
            Ok(Some(Msg::Upgraded { build })) => {
                // Off the socket too, and shown when it isn't the build asked for.
                let build = spyc_jar::clean::shown(&build, spyc_jar::client::SHOWN_AT_MOST);
                link.answer_asked_upgrade(super::UpgradeAnswer::Upgraded(build));
            }
            Ok(Some(Msg::Refused { reason, why })) => link.heard_refusal(reason, &why),
            Ok(Some(Msg::Pong { n })) => link.heard_pong(n),
            Ok(Some(Msg::Description { fields })) => link.described.description_came(fields),
            Ok(_) => {}
            Err(e) => {
                connection_lost(&e, link, bytes, socket);
                link.answer_upgrade(super::UpgradeAnswer::Lost);
                break;
            }
        }
    }
    (link.copies).ended(link.far.as_deref(), link.lost.load(Ordering::Acquire));
    // Every way out above has an exit, but one that ended the loop without
    // one still mustn't leave a `wait` hanging.
    link.set_exit(ExitStatus::with_signal(Lost::Gone.label()));
    link.described.no_answer_comes();
    link.answer_upgrade(super::UpgradeAnswer::Ended);
}

/// How long a jar whose files have gone with its connection is looked at
/// for its process to go too: one that ends closes both a moment before.
pub(super) const GOING_WAIT: Duration = Duration::from_secs(1);

/// Whether a jar, whose connection has ended and whose socket and lock file
/// have gone, runs on, as `runs` says of its process each look: one that is ending is
/// still there a moment after its connections close. Whether it runs is never
/// the wait's to say: one that goes later is found gone by the take-back
/// (#2060).
pub(super) fn runs_on(runs: impl Fn() -> bool, wait: Duration) -> bool {
    let until = Instant::now() + wait;
    while runs() {
        if Instant::now() >= until {
            return true;
        }
        std::thread::sleep(super::ENDING_POLL);
    }
    false
}

/// The connection lost with `e`: the exit labels the tab `detached` while
/// the jar runs, its files gone or not (someone who empties its directory
/// takes them from a running jar, #2060), `jar lost` once it's gone, and
/// the tab says why. Under the
/// client rule (SPYC-TRAP `jar-client-rule`) a critical kind spyc doesn't
/// know is kept on the link, the tab's fact, which keeps it from being taken
/// back on spyc's own, and named on the tab's screen. The rule has closed the
/// connection: the jar's lease goes as at any close, once its reader reaches
/// the end of what this spyc sent.
fn connection_lost(
    e: &anyhow::Error,
    link: &Link,
    bytes: &mpsc::SyncSender<Vec<u8>>,
    socket: &std::path::Path,
) {
    #[cfg(test)]
    link.end_note.wait_while_held();
    // SPYC-TRAP(remote-gone-on-evidence): the end of a connection to another
    // host's jar says nothing of that jar, nor does the forward it came over.
    let lost = if link.far.is_some() {
        Lost::Held
    } else {
        match state_after_end(socket) {
            SocketState::Live | SocketState::Unknown => Lost::Held,
            SocketState::Missing
                if (link.jar).is_some_and(|jar| runs_on(|| super::runs(jar), GOING_WAIT)) =>
            {
                Lost::Held
            }
            SocketState::Stale | SocketState::Missing => Lost::Gone,
        }
    };
    crate::spyc_debug!("jar {}: {} after {e:#}", socket.display(), lost.label());
    if let Some(met) = spyc_jar::client::met_in(e) {
        let _ = link.met.set(met);
        let note = format!("\n{}\n", met_screen(met));
        let _ = bytes.send(vec![RESYNC]);
        let _ = bytes.send(super::as_screen(&note).into_bytes());
    } else if link.far.is_some() && !link.severed.load(Ordering::Acquire) {
        link.lost.store(true, Ordering::Release);
    }
    if lost == Lost::Gone {
        show_record(socket, bytes);
    }
    link.set_exit(ExitStatus::with_signal(lost.label()));
}

/// The screen of a tab whose jar sent a critical kind spyc doesn't know
/// (SPYC-TRAP `jar-client-rule`), on the tab's own connection or a
/// take-back's: the tab let go of the jar, whose program runs on.
pub(super) fn met_screen(met: spyc_jar::client::UnknownKind) -> String {
    format!(
        "[spyc: this tab's jar sent a message this spyc doesn't know (kind {}), so the tab let go \
         of it. Its program runs on in the jar. A newer spyc can take it back: :upgrade. ^a R \
         ends the program and starts it again; ^a x closes the tab and leaves the program \
         running.]",
        met.kind
    )
}

/// Output that jumped past bytes the jar dropped, handed over up to `end`:
/// a repaint starts, or one awaiting the jar's word holds from now. The
/// jar's word counts from `end`, or from its head when this spyc took over,
/// so a word replayed from before doesn't (#1497).
fn after_gap(link: &Link, repaint: &mut Repaint, end: u64) {
    match repaint.start(link.rows_cols(), end.max(link.gate.live_from())) {
        Some((rows, cols)) => link.resize_pty(rows, cols),
        None => repaint.gap(Instant::now()),
    }
}

/// What a tab says in place of an exit when its jar couldn't learn how its
/// program ended (#1792).
pub const EXIT_UNKNOWN: &str = "exit unknown";

/// The line under what a program last showed that ended before the restore
/// that took its jar back, which starts it no more (#2788).
const ENDED_AWAY: &str =
    "\x1b[0m\r\n[spyc: this ended while no spyc was here. ^a R runs it again]\r\n";

/// The exit a jar tells as `code`, a signal's number where `signaled`.
fn exit_told(
    code: i32,
    signaled: bool,
    socket: &std::path::Path,
    bytes: &mpsc::SyncSender<Vec<u8>>,
) -> ExitStatus {
    if signaled {
        ExitStatus::with_signal(&format!("signal {code}"))
    } else if let Ok(code) = u32::try_from(code) {
        ExitStatus::with_exit_code(code)
    } else {
        // The code a jar keeps when it couldn't learn how its program ended:
        // its record says why.
        show_record(socket, bytes);
        ExitStatus::with_signal(EXIT_UNKNOWN)
    }
}

/// The note on the record the jar at `socket` left, put on its tab's screen
/// ([`record_note`]); nothing when it left none.
fn show_record(socket: &std::path::Path, bytes: &mpsc::SyncSender<Vec<u8>>) {
    if let Some((note, record, text)) = record_note(socket) {
        let _ = bytes.send(vec![RESYNC]);
        // Marked shown once the tab has it to show, and as read.
        if bytes.send(super::as_screen(&note).into_bytes()).is_ok() {
            super::place::record_shown_as(&record, &text);
        }
    }
}

/// The note of [`record_note`], for a tab to open on: [`note_was_shown`] once it has.
pub fn note_of_record(socket: &std::path::Path) -> Option<String> {
    Some(record_note(socket)?.0)
}

/// The record the jar at `socket` left, if any, has been shown.
pub fn note_was_shown(socket: &std::path::Path) {
    super::place::record_shown_at(&spyc_jar::record::path(socket));
}

/// What a tab whose jar is gone says of the record the jar left (#1427):
/// where it is and its last failure, or, with none, that the jar went
/// after its program ended and how, or, with neither, its last line, which
/// decides nothing (#1792). Lines are read by their marker
/// (`spyc_jar::record::read`), and what the note quotes of one goes on the
/// tab's screen as a client shows a refusal's text (`client::shown`). With
/// the record's path and the text the note was made from; `None` when the
/// jar left none, as one that ended well doesn't.
fn record_note(socket: &std::path::Path) -> Option<(String, std::path::PathBuf, Vec<u8>)> {
    let record = spyc_jar::record::path(socket);
    let text = std::fs::read(&record).ok()?;
    let shown = String::from_utf8_lossy(&text);
    let at = record.display();
    let note = match spyc_jar::record::said(&shown) {
        Said::Failed(failure) => {
            let failure = quoted(failure);
            format!("\n[spyc: this tab's jar failed; its record is {at}{failure}]\n")
        }
        Said::ProgramEnded(end) => {
            let end = quoted(end);
            format!(
                "\n[spyc: this tab's jar was lost after its program ended{end}; its record is {at}]\n"
            )
        }
        // Nothing in it spyc knows: its last words, shown, deciding nothing.
        Said::Unknown(Some(last)) => {
            let last = quoted(last);
            format!("\n[spyc: this tab's jar went; its record is {at}{last}]\n")
        }
        Said::Unknown(None) => format!("\n[spyc: this tab's jar went; its record is {at}]\n"),
    };
    Some((note, record, text))
}

/// `text`, a record's line, quoted after `: ` as a client shows a refusal's
/// text (`client::shown`), or nothing when that leaves it blank.
fn quoted(text: &str) -> String {
    let shown = spyc_jar::client::shown(text);
    if shown.trim().is_empty() {
        String::new()
    } else {
        format!(": {shown}")
    }
}

/// What a starting tab says of its last jar's record, set aside at `aside`
/// (#1427), as the record reads (#1792): that the jar failed only when a
/// line says so, how its program ended when one says that, and otherwise
/// no more than its last words.
pub(super) fn aside_note(aside: &std::path::Path) -> String {
    let text = std::fs::read(aside).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let at = aside.display();
    match spyc_jar::record::said(&text) {
        Said::Failed(_) => format!("This tab's last jar failed; its record is now {at}."),
        Said::ProgramEnded(end) => format!(
            "This tab's last jar went after its program ended{}; its record is now {at}.",
            quoted(end)
        ),
        Said::Unknown(Some(last)) => {
            format!(
                "This tab's last jar left a record, now {at}{}",
                quoted(last)
            )
        }
        Said::Unknown(None) => format!("This tab's last jar left a record, now {at}."),
    }
}

/// Why a pane has no program to drive and no exit from one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lost {
    /// The jar still runs, and this owner's connection to it is over: the jar
    /// ended the lease, or spyc closed the connection under the client rule
    /// and the lease goes once the jar has read to its end.
    Held,
    /// The jar is gone, its program's end unseen.
    Gone,
    /// The jar never started the program: it couldn't run, or didn't answer.
    Unstarted,
    /// A take-back found no jar where its record says, and nothing there
    /// shows the jar ended: its socket and lock file are gone, as a logout's
    /// cleanup leaves a jar that runs on. Its program may still run.
    Unreached,
}

impl Lost {
    pub const ALL: [Self; 4] = [Self::Held, Self::Gone, Self::Unstarted, Self::Unreached];

    /// What the pane's exit status carries, and its tab shows.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Held => "detached",
            Self::Gone => "jar lost",
            Self::Unstarted => "not started",
            Self::Unreached => "jar unreachable",
        }
    }
}

/// The program's output, as `PtyHost`'s reader reads it.
pub(super) struct JarReader {
    pub rx: mpsc::Receiver<Vec<u8>>,
    pub buf: Vec<u8>,
    pub pos: usize,
}

impl Read for JarReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.buf.len() {
            match self.rx.recv() {
                Ok(b) => {
                    self.buf = b;
                    self.pos = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// The terminal's answers to the program's queries, as `Reply` frames.
pub(super) struct JarReplies(pub Arc<Link>);

impl Write for JarReplies {
    /// The parser has already asked the gate (`Snapshotter::replies_pass`).
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.out.send(&Msg::Reply {
            bytes: buf.to_vec(),
        })?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) struct JarMaster {
    pub link: Arc<Link>,
    pub reader: Mutex<Option<JarReader>>,
}

impl MasterPty for JarMaster {
    /// A program that has ended has no terminal to size, and its jar goes: the
    /// size is kept and nothing sent, or a quit would say the jar never took
    /// it (#2206).
    fn resize(&self, size: PtySize) -> anyhow::Result<()> {
        if self.link.rows_cols() != (size.rows, size.cols) {
            self.link.copies.resized();
        }
        *self
            .link
            .size
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = size;
        let ended = self
            .link
            .exit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some();
        if ended {
            return Ok(());
        }
        self.link.out.send(&Msg::Resize {
            rows: size.rows,
            cols: size.cols,
            px_w: size.pixel_width,
            px_h: size.pixel_height,
        })?;
        Ok(())
    }
    fn get_size(&self) -> anyhow::Result<PtySize> {
        Ok(*self
            .link
            .size
            .lock()
            .unwrap_or_else(PoisonError::into_inner))
    }
    fn try_clone_reader(&self) -> anyhow::Result<Box<dyn Read + Send>> {
        let reader = self
            .reader
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        Ok(Box::new(reader.context("a jar's output has one reader")?))
    }
    fn take_writer(&self) -> anyhow::Result<Box<dyn Write + Send>> {
        Ok(Box::new(JarWriter(Arc::clone(&self.link))))
    }
    fn process_group_leader(&self) -> Option<libc::pid_t> {
        match self.link.fg.load(Ordering::Relaxed) {
            0 => None,
            pgid => libc::pid_t::try_from(pgid).ok(),
        }
    }
    fn as_raw_fd(&self) -> Option<std::os::fd::RawFd> {
        None
    }
    fn tty_name(&self) -> Option<PathBuf> {
        None
    }
}

/// The program in the jar. Its pid is the jar's report, for reading what the
/// process is doing; every signal goes through the jar, since the pid may be
/// another process's by then.
pub(super) struct JarChild(pub Arc<Link>);

impl std::fmt::Debug for JarChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "JarChild({})", self.0.pid)
    }
}

impl ChildKiller for JarChild {
    fn kill(&mut self) -> io::Result<()> {
        self.0.signal(JarSignal::Kill)
    }
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(JarKiller(Arc::clone(&self.0)))
    }
}

impl Child for JarChild {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        Ok(self
            .0
            .exit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone())
    }
    /// The exit, or `TimedOut` once [`EXIT_WAIT`] passes without one.
    fn wait(&mut self) -> io::Result<ExitStatus> {
        let status = self
            .0
            .exited
            .wait_timeout_while(
                self.0.exit.lock().unwrap_or_else(PoisonError::into_inner),
                EXIT_WAIT,
                |s| s.is_none(),
            )
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .clone();
        status.ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "the jar reported no exit"))
    }
    fn process_id(&self) -> Option<u32> {
        // A program on another host has no pid here.
        (self.0.pid != 0).then_some(self.0.pid)
    }
}

struct JarKiller(Arc<Link>);

impl std::fmt::Debug for JarKiller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "JarKiller({})", self.0.pid)
    }
}

impl ChildKiller for JarKiller {
    fn kill(&mut self) -> io::Result<()> {
        self.0.signal(JarSignal::Kill)
    }
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Self(Arc::clone(&self.0)))
    }
}

/// A detached tab's stand-ins: its jar runs on without this spyc, so here
/// there is no output, no input and no program, only `why` on its screen
/// and the exit that labels the tab `detached`.
pub(super) fn detached(socket: &std::path::Path, why: &str, size: (u16, u16)) -> super::Jarred {
    stand_in(
        super::as_screen(why).as_bytes(),
        Some(socket),
        Some(Lost::Held.label()),
        size,
    )
    .0
}

/// Stand-ins for a tab with no program here: its screen shows `note`, and
/// what's typed goes nowhere. With `ended`, the tab ends at once, labelled
/// by it; without, it stays open until spyc replaces it, and the [`Watch`]
/// adds lines to its screen meanwhile.
pub(super) fn stand_in(
    note: &[u8],
    socket: Option<&std::path::Path>,
    ended: Option<&'static str>,
    (rows, cols): (u16, u16),
) -> (super::Jarred, Watch) {
    let (open, held) = mpsc::channel();
    let tab = Arc::new(Starting::default());
    let watch = Watch {
        notes: open.clone(),
        tab: Arc::downgrade(&tab),
    };
    let jarred = super::Jarred {
        master: Box::new(GoneMaster {
            size: Mutex::new(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            }),
            note: Mutex::new(Some(NoteReader {
                note: note.to_vec(),
                pos: 0,
                held: ended.is_none().then_some(held),
            })),
            _open: open,
        }),
        child: Box::new(GoneChild {
            ended,
            tab: Some(tab),
        }),
        start: ended.is_none().then(|| watch.clone().unsaid()),
        replies: Box::new(io::sink()),
        signals: None,
        snapshots: None,
        socket: socket.map(std::path::Path::to_path_buf),
        tokens: None,
        adoption: None,
        process: None,
        unreached: false,
        program: None,
    };
    (jarred, watch)
}

#[cfg(test)]
mod tests {
    use super::super::test_dir::TestDir;
    use std::time::Duration;

    /// #2060: a jar whose files went with its connection, its process there
    /// for a look or two more, has gone; one still there when the wait is out
    /// runs on.
    #[test]
    fn a_jar_that_goes_a_moment_after_its_files_has_gone_and_one_that_stays_runs_on() {
        let looks = std::cell::Cell::new(0);
        let going = || {
            looks.set(looks.get() + 1);
            looks.get() < 3
        };
        assert!(!super::runs_on(going, Duration::from_secs(600)));
        assert_eq!(looks.get(), 3, "it was looked at until it went");
        assert!(super::runs_on(|| true, Duration::ZERO));
    }

    /// #1792: a jar lost after its program ended didn't fail: the tab says
    /// how its program ended, where the record's last line says it.
    #[test]
    fn a_jar_lost_after_its_program_ended_says_how_it_ended_not_that_it_failed() {
        let dir = TestDir::new("jln");
        let socket = dir.path().join("j.sock");
        let record = spyc_jar::record::path(&socket);
        std::fs::write(
            &record,
            "1 spyc-jar 3.0.0 pid 7 program-end: its program, pid 8, exited with code 0\n",
        )
        .unwrap();
        let (note, ..) = super::record_note(&socket).expect("a note");
        assert!(!note.contains("failed"), "{note}");
        assert!(
            note.contains("after its program ended") && note.contains("exited with code 0"),
            "{note}"
        );
        std::fs::write(
            &record,
            "1 spyc-jar 3.0.0 pid 7 failure: thread jar-input panicked\n",
        )
        .unwrap();
        let (note, ..) = super::record_note(&socket).expect("a note");
        assert!(note.contains("this tab's jar failed"), "{note}");
    }

    /// #1792: a line is read by its marker, never its wording, and a line
    /// spyc doesn't know, a later jar's marker or none, which no release
    /// wrote, is shown and decides nothing.
    #[test]
    fn a_records_lines_are_read_by_their_marker_and_an_unknown_one_decides_nothing() {
        let dir = TestDir::new("jlk");
        let socket = dir.path().join("j.sock");
        let record = spyc_jar::record::path(&socket);
        let note_for = |text: &str| {
            std::fs::write(&record, text).unwrap();
            super::record_note(&socket).expect("a note").0
        };
        let end = "1 spyc-jar 3.0.0 pid 7 program-end: its program, pid 8, exited with code 0\n";
        for (unknown, says) in [
            (
                "2 spyc-jar 3.1.0 pid 7 something-new: what a later jar says\n",
                "what a later jar says",
            ),
            (
                "2 spyc-jar 3.0.0 pid 7: what an unmarked line says\n",
                "what an unmarked line says",
            ),
        ] {
            // Alone: shown, and neither a failure nor a program's end.
            let note = note_for(unknown);
            assert!(note.contains(says), "{note}");
            assert!(
                !note.contains("failed") && !note.contains("after its program ended"),
                "{note}"
            );
            // After a program's end, it changes nothing.
            let note = note_for(&format!("{end}{unknown}"));
            assert!(
                note.contains("after its program ended") && note.contains("exited with code 0"),
                "{note}"
            );
        }
        // A failure is one by its marker, whatever its wording.
        let failed =
            "1 spyc-jar 3.0.0 pid 7 failure: didn't start: its program, pid 8, can't run\n";
        let note = note_for(failed);
        assert!(
            note.contains("this tab's jar failed") && note.contains("can't run"),
            "{note}"
        );
    }

    /// #1792: records a jar wrote, a panicked jar's and a held jar's, read as
    /// their markers say: each says the jar failed, the held one's
    /// program-end after its failure deciding nothing, and the tab quotes the
    /// failure's text without its header. The fixtures stand in for
    /// 3.0.0-rc.1's records: once rc.1 is built, records an rc.1 jar writes
    /// replace them (`tests/fixtures/jar-record.md`).
    #[test]
    fn a_record_a_jar_wrote_reads_by_its_markers() {
        const PANICKED: &str = include_str!("../../../tests/fixtures/jar-record-panicked.txt");
        const HELD: &str = include_str!("../../../tests/fixtures/jar-record-held.txt");
        assert!(
            HELD.contains(" program-end: "),
            "premise: the held jar's record says how its program ended"
        );
        let dir = TestDir::new("jlr");
        let socket = dir.path().join("j.sock");
        let record = spyc_jar::record::path(&socket);
        let at = format!("its record is {}: ", record.display());
        for (text, failure) in [
            (PANICKED, "ended with code 101: thread jar-input panicked"),
            (
                HELD,
                "the upgrade's new image holds its program: a decoding fault, as asked",
            ),
        ] {
            std::fs::write(&record, text).unwrap();
            let (note, ..) = super::record_note(&socket).expect("a note");
            assert!(note.contains("this tab's jar failed"), "{note}");
            assert_eq!(
                note.split_once(&at).map(|(_, quoted)| quoted),
                Some(&*format!("{failure}]\n")),
                "the tab doesn't quote the failure's text alone"
            );
        }
    }

    /// #1792: a jar that refused an upgrade, its panic or a step it gave up
    /// waiting on written down as notes, and was lost later doesn't read as
    /// failed. The notes decide nothing, and a program-end after them still
    /// says how the program ended.
    #[test]
    fn a_jar_that_refused_an_upgrade_and_was_lost_later_doesnt_read_failed() {
        let dir = TestDir::new("jln");
        let socket = dir.path().join("j.sock");
        let record = spyc_jar::record::path(&socket);
        let note_for = |text: &str| {
            std::fs::write(&record, text).unwrap();
            super::record_note(&socket).expect("a note").0
        };
        let panicked = "1 spyc-jar 3.0.0 pid 7 note: thread jar-upgrade panicked at crates/spyc-jar/src/upgrade.rs:208:5:\n\
            1 spyc-jar 3.0.0 pid 7 note: a panic at upgrade-rang, as asked; the upgrade is refused and the jar runs on\n";
        let waited = "2 spyc-jar 3.0.0 pid 7 note: an upgrade gave up waiting on the copy of /x/spyc-jar (a file system that hangs?); it goes on on a thread of its own, and every upgrade is busy until it ends\n\
            3 spyc-jar 3.0.0 pid 7 note: the copy of /x/spyc-jar, which an upgrade gave up waiting on, has finished; upgrades may run again\n";
        let end = "4 spyc-jar 3.0.0 pid 7 program-end: its program, pid 8, exited with code 0\n";
        for notes in [panicked, waited] {
            // Lost with nothing more said: it neither failed nor ended.
            let note = note_for(notes);
            assert!(
                !note.contains("failed") && !note.contains("after its program ended"),
                "{note}"
            );
            // Lost after its program ended: as its program-end says.
            let note = note_for(&format!("{notes}{end}"));
            assert!(
                note.contains("after its program ended: its program, pid 8, exited with code 0")
                    && !note.contains("failed"),
                "{note}"
            );
        }
    }

    /// #1792: a reader meeting a note decides nothing from it, and never
    /// shows it as why the jar ended or failed. After a failure, the record
    /// says the jar failed and quotes the failure; after a program's end, how
    /// the program ended.
    #[test]
    fn a_note_a_reader_meets_decides_nothing() {
        let dir = TestDir::new("jlo");
        let socket = dir.path().join("j.sock");
        let record = spyc_jar::record::path(&socket);
        let note_for = |text: &str| {
            std::fs::write(&record, text).unwrap();
            super::record_note(&socket).expect("a note").0
        };
        let noted = "9 spyc-jar 3.0.0 pid 7 note: an upgrade gave up waiting on the start of /x/spyc-jar validate-handover (a file system that hangs?)\n";
        let end =
            "1 spyc-jar 3.0.0 pid 7 program-end: its program, pid 8, was ended by signal 15\n";
        let note = note_for(&format!("{end}{noted}"));
        assert!(
            note.contains("after its program ended: its program, pid 8, was ended by signal 15")
                && !note.contains("gave up waiting"),
            "{note}"
        );
        let failure =
            "1 spyc-jar 3.0.0 pid 7 failure: ended with code 101: thread jar-input panicked\n";
        let note = note_for(&format!("{failure}{noted}"));
        assert!(
            note.contains("this tab's jar failed")
                && note.contains("thread jar-input panicked")
                && !note.contains("gave up waiting"),
            "{note}"
        );
    }

    /// #1792: as a tab's next jar starts, a record set aside that holds only
    /// notes, or lines spyc doesn't know, is said to be a record the last jar
    /// left, never a failure.
    #[test]
    fn a_set_aside_record_of_notes_or_unknown_lines_doesnt_read_failed() {
        let dir = TestDir::new("jla");
        let aside = dir.path().join("j.sock.1.log");
        // A note, a later jar's kind, and an unmarked line.
        for text in [
            "1 spyc-jar 3.0.0 pid 7 note: an upgrade gave up waiting on a copy\n",
            "2 spyc-jar 3.1.0 pid 7 something-new: what a later jar says\n",
            "a line with no marker\n",
        ] {
            std::fs::write(&aside, text).unwrap();
            let note = super::aside_note(&aside);
            assert!(
                !note.contains("failed") && note.contains("left a record"),
                "{text:?}: {note}"
            );
        }
    }

    /// #1792: a line is read as a kind only when its whole header is one a
    /// jar writes (its time in seconds, `spyc-jar`, a version, `pid` and a
    /// number, then the marker). Bytes before it, an escape sequence among
    /// them, or a near miss of the marker make a line spyc doesn't know,
    /// which decides nothing.
    #[test]
    fn a_line_whose_header_isnt_a_jars_decides_nothing() {
        let dir = TestDir::new("jlh");
        let socket = dir.path().join("j.sock");
        let record = spyc_jar::record::path(&socket);
        let end = "1 spyc-jar 3.0.0 pid 7 program-end: its program, pid 8, exited with code 0\n";
        for garbled in [
            "\x1b[2J1 spyc-jar 3.0.0 pid 7 failure: x",
            " 1 spyc-jar 3.0.0 pid 7 failure: x",
            "one spyc-jar 3.0.0 pid 7 failure: x",
            "1 spyc-jar 3.0.0 pid seven failure: x",
            "1 spyc-jar  pid 7 failure: x",
            "1 spyc-jar 3.0.0 pid 7 Failure: x",
            "1 spyc-jar 3.0.0 pid 7 failure : x",
            "1 spyc-jar 3.0.0 pid 7 failure\u{0}: x",
            "1 spyc-jar 3.0.0 pid 7 failure:x",
        ] {
            std::fs::write(&record, format!("{end}{garbled}\n")).unwrap();
            let (note, ..) = super::record_note(&socket).expect("a note");
            assert!(
                !note.contains("failed") && note.contains("after its program ended"),
                "{garbled:?} decided: {note:?}"
            );
        }
    }

    /// #1792: a record that says the jar failed, a held jar's or a panic's,
    /// then that its program ended, is a failure's: the tab quotes the
    /// failure, not the program's end.
    #[test]
    fn a_jar_that_failed_before_its_program_ended_says_it_failed() {
        let dir = TestDir::new("jlf");
        let socket = dir.path().join("j.sock");
        let record = spyc_jar::record::path(&socket);
        for failure in [
            "the upgrade's new image holds its program: a decoding error",
            "thread jar-input panicked",
        ] {
            std::fs::write(
                &record,
                format!(
                    "1 spyc-jar 3.0.0 pid 7 failure: {failure}\n2 spyc-jar 3.0.0 pid 7 program-end: its program, pid 8, exited with code 0\n"
                ),
            )
            .unwrap();
            let (note, ..) = super::record_note(&socket).expect("a note");
            assert!(
                note.contains("this tab's jar failed") && note.contains(failure),
                "{note}"
            );
            assert!(!note.contains("after its program ended"), "{note}");
        }
    }

    /// #1792: a failure or a program's end with no text still says what the
    /// record holds, and quotes nothing rather than an empty quote.
    #[test]
    fn a_marked_line_with_no_text_quotes_nothing() {
        let dir = TestDir::new("jle");
        let socket = dir.path().join("j.sock");
        let record = spyc_jar::record::path(&socket);
        std::fs::write(&record, "1 spyc-jar 3.0.0 pid 7 failure: \n").unwrap();
        let (note, ..) = super::record_note(&socket).expect("a note");
        assert!(
            note.contains("this tab's jar failed") && !note.contains(": ]"),
            "{note:?}"
        );
        let end = "1 spyc-jar 3.0.0 pid 7 program-end: \n";
        std::fs::write(&record, end).unwrap();
        let (note, ..) = super::record_note(&socket).expect("a note");
        assert!(
            note.contains("after its program ended") && !note.contains("ended: ;"),
            "{note:?}"
        );
        let aside = dir.path().join("j.sock.1.log");
        std::fs::write(&aside, end).unwrap();
        let note = super::aside_note(&aside);
        assert!(
            note.contains("after its program ended") && !note.contains("ended: ;"),
            "{note:?}"
        );
    }

    /// #1792: a record ending in a blank line, as a hand that added to it can
    /// leave, still quotes its last line with something in it, never nothing.
    #[test]
    fn a_record_ending_in_a_blank_line_quotes_its_last_words() {
        let dir = TestDir::new("jlb");
        let socket = dir.path().join("j.sock");
        let record = spyc_jar::record::path(&socket);
        for blank in ["\n", "\n\n", " \n", "\t\n"] {
            std::fs::write(
                &record,
                format!("2 spyc-jar 3.1.0 pid 7 something-new: what a later jar says\n{blank}"),
            )
            .unwrap();
            let (note, ..) = super::record_note(&socket).expect("a note");
            assert!(
                note.contains("what a later jar says"),
                "{blank:?}: {note:?}"
            );
        }
    }

    /// #1792: a failure or a program's end noted with a blank line after it,
    /// as a note that ends in a line break is written, still quotes the line
    /// with something in it, never nothing.
    #[test]
    fn a_marked_line_followed_by_a_blank_one_of_its_kind_is_still_quoted() {
        let dir = TestDir::new("jlm");
        let socket = dir.path().join("j.sock");
        let record = spyc_jar::record::path(&socket);
        for (marker, said) in [
            ("failure", "the reason it failed"),
            ("program-end", "its program, pid 8, exited with code 0"),
        ] {
            std::fs::write(
                &record,
                format!(
                    "1 spyc-jar 3.0.0 pid 7 {marker}: {said}\n1 spyc-jar 3.0.0 pid 7 {marker}: \n"
                ),
            )
            .unwrap();
            let (note, ..) = super::record_note(&socket).expect("a note");
            assert!(note.contains(said), "{marker}: {note:?}");
        }
    }

    /// #1792: what a record quotes, a failure's text, a program's end or a
    /// line spyc doesn't know, goes on the tab's screen, so it is shown as a
    /// client shows a refusal's text (#1779): no escape sequence, no control
    /// character, nothing that reorders the text, and bounded.
    #[test]
    fn a_records_quoted_text_reaches_the_tab_clean_and_bounded() {
        let dir = TestDir::new("jlq");
        let socket = dir.path().join("j.sock");
        let record = spyc_jar::record::path(&socket);
        let most = spyc_jar::client::SHOWN_AT_MOST;
        let hostile = "seen\x1b]0;a title\x07\x1b[2J\rfaked\u{202E}words\x08";
        let long = "y".repeat(4 * most);
        for marker in ["failure", "program-end", "something-new"] {
            for text in [hostile, &long] {
                std::fs::write(
                    &record,
                    format!("1 spyc-jar 3.0.0 pid 7 {marker}: {text}\n"),
                )
                .unwrap();
                let (note, ..) = super::record_note(&socket).expect("a note");
                let body = note.trim_matches('\n');
                assert!(
                    !body.chars().any(|c| c.is_control() || c == '\u{202E}'),
                    "{marker}: the tab is sent {note:?}"
                );
                let bound = most + record.display().to_string().chars().count() + 100;
                assert!(
                    body.chars().count() <= bound,
                    "{marker}: {} characters",
                    body.chars().count()
                );
            }
            std::fs::write(
                &record,
                format!("1 spyc-jar 3.0.0 pid 7 {marker}: {hostile}\n"),
            )
            .unwrap();
            let (note, ..) = super::record_note(&socket).expect("a note");
            assert!(
                ["seen", "a title", "faked", "words"]
                    .iter()
                    .all(|w| note.contains(w)),
                "{marker}: what can be seen is kept: {note:?}"
            );
        }
    }
}
