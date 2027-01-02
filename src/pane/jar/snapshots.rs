//! A jarred pane's snapshots: when its parser takes one, and how it reaches
//! the jar.
//!
//! A snapshot follows a second of quiet, and every five seconds while output
//! flows, so a gap in a long stream restores from a recent one. Two at a time
//! across every pane: thirty at once held each parser's lock many times as
//! long. Each is stored in both forms, at the jar offset of the last byte it
//! reflects. The binary form carries the build and pin that made it, since
//! only those can decode it.
//!
//! A jar on another host is sent its snapshots over the link, ahead of what
//! the user types, so there one waits, too, until about as much was printed
//! as it would replace ([`Copies::wants`], #2834), and is sent only when the
//! link has shown that it carries that much well within the jar's lease, or a
//! while after it gave one up ([`carried`]).

mod carried;

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use spyc_jar::proto::{Msg, SNAPSHOT_BINARY, SNAPSHOT_VT, Snapshot};

use super::link::Link;
use crate::pane::engine::{Engine, TerminalScreen};
use crate::pane::{LOOK_AGAIN, PaneEngine};
use crate::remote::far_jar;

const QUIET: Duration = Duration::from_secs(1);
const WHILE_FLOWING: Duration = Duration::from_secs(5);
const AT_ONCE: usize = 2;
/// Queued bytes past which the jar isn't keeping up, and a snapshot waits.
const BACKLOG: usize = 4 << 20;
/// The scrollback a portable form is built with: a pane's own.
const SCROLLBACK_ROWS: usize = crate::pane::engine::HISTORY_ROWS;
/// The most a program on another host prints after its last snapshot before
/// the next is due, whatever that one held.
const FAR_BEHIND: u64 = 2 << 20;

/// The snapshot a jar holds.
#[derive(Clone, Copy, Default)]
struct Copied {
    offset: u64,
    /// The bytes of its forms, as they crossed; 0 for no snapshot.
    bytes: u64,
    /// The size the pane had, and has had since; `None` once it changed.
    size: Option<(u16, u16)>,
}

/// What decides when a jar on another host is sent its next snapshot.
#[derive(Default)]
pub(super) struct Copies {
    pub ring: Ring,
    /// The last snapshot taken, sent or passed over as its link too slow
    /// ([`carried`]): one passed over is due again as one sent is, as the
    /// link carries it no better.
    last: Mutex<Copied>,
    on_its_way: Mutex<OnItsWay>,
}

/// The ping behind this connection's snapshot on its way, if any, and
/// whether the connection has ended: none goes after that.
#[derive(Default)]
struct OnItsWay {
    ping: Option<u64>,
    ended: bool,
}

/// How much the jar's log keeps, by the start this spyc sent for it or by its
/// description; 0 until either is known.
#[derive(Clone, Default)]
pub(super) struct Ring(Arc<AtomicU64>);

impl Ring {
    /// The jar described itself.
    pub(super) fn described(&self, fields: &[(String, String)]) {
        let kept = fields
            .iter()
            .find(|(k, _)| k == "log")
            .and_then(|(_, log)| log.split(' ').nth(2)?.parse().ok());
        self.0.store(kept.unwrap_or(0), Ordering::Release);
    }
}

impl Copies {
    /// The tab was taken back from `chosen`, one of the jar's snapshots, all
    /// of which, `fetched`, crossed in `took` from a jar on host `far`.
    pub(super) fn taken_back(
        &self,
        chosen: Option<&Snapshot>,
        fetched: &[Snapshot],
        (far, took): (Option<&str>, Duration),
    ) {
        let bytes = fetched.iter().map(|s| s.blob.len() as u64).sum();
        if let Some(far) = far {
            carried::fetched(far, bytes, took);
        }
        if let Some(s) = chosen {
            self.sent(s.offset, bytes, (s.rows, s.cols));
        }
    }

    fn on_its_way(&self) -> std::sync::MutexGuard<'_, OnItsWay> {
        self.on_its_way
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Send `frames`, a snapshot of `bytes`, to a jar on host `far` when its
    /// link carries them, ahead of a ping whose answer says they arrived.
    /// The connection's end can't come between: it is told under the same
    /// lock. `false`: it waits for another on its way.
    fn send_far(
        &self,
        out: &spyc_jar::client::Outbox,
        far: &str,
        bytes: u64,
        frames: impl Iterator<Item = Msg>,
    ) -> bool {
        let mut on_its_way = self.on_its_way();
        if on_its_way.ended {
            return true;
        }
        let ping = match carried::send(far, bytes) {
            carried::Verdict::Send(ping) => ping,
            carried::Verdict::Busy => return false,
            carried::Verdict::TooSlow => return true,
        };
        let frames: Vec<Msg> = frames.chain([Msg::Ping { n: ping }]).collect();
        let sent = out.send_all(&frames).is_ok();
        if sent {
            on_its_way.ping = Some(ping);
        }
        drop(on_its_way);
        if !sent {
            carried::unanswered(far, ping, false);
        }
        true
    }

    /// The jar on host `far` answered ping `n`.
    pub(super) fn answered(&self, far: Option<&str>, n: u64) {
        if !carried::behind_a_snapshot(n) {
            return;
        }
        let mut on_its_way = self.on_its_way();
        if let Some(far) = far
            && on_its_way.ping == Some(n)
        {
            carried::answered(far, n);
            on_its_way.ping = None;
        }
    }

    /// The connection to a jar on host `far` ended; `lost`, not by this spyc.
    pub(super) fn ended(&self, far: Option<&str>, lost: bool) {
        let mut on_its_way = self.on_its_way();
        on_its_way.ended = true;
        if let (Some(far), Some(ping)) = (far, on_its_way.ping.take()) {
            carried::unanswered(far, ping, lost);
        }
    }

    /// A snapshot of `bytes` at `offset` and `size` was taken, or found in
    /// the jar at a take-back.
    fn sent(&self, offset: u64, bytes: u64, size: (u16, u16)) {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Copied {
            offset,
            bytes,
            size: Some(size),
        };
    }

    /// The pane changes size.
    pub(super) fn resized(&self) {
        (self.last.lock().unwrap_or_else(PoisonError::into_inner)).size = None;
    }

    /// Whether a snapshot at `offset`, a gap's bytes counted, is worth its
    /// way over the link: the jar keeps what was printed since the last one,
    /// which a take-back replays. One is, all the same, when the pane changed
    /// size since, even to the same `size` again, as a replay parses
    /// everything at one, and for a jar whose log is too short to hold
    /// [`FAR_BEHIND`] more.
    fn wants(&self, offset: u64, size: (u16, u16)) -> bool {
        let last = *self.last.lock().unwrap_or_else(PoisonError::into_inner);
        self.ring.0.load(Ordering::Acquire) < far_jar::RING
            || last.size != Some(size)
            || offset.saturating_sub(last.offset) >= last.bytes.min(FAR_BEHIND)
    }
}

impl super::Jarred {
    /// This spyc just started the jar on another host, whose log keeps what
    /// that start asked for ([`far_jar::RING`]).
    pub(super) fn just_started_far(self) -> Self {
        if let Some(sink) = &self.snapshots {
            (sink.0.copies.ring.0).store(far_jar::RING, Ordering::Release);
        }
        self
    }
}

/// Where a jarred pane's snapshots go.
#[derive(Clone)]
pub struct SnapshotSink(pub(super) Arc<Link>);

impl SnapshotSink {
    /// Store both forms of a snapshot of the first `parsed` bytes the pane
    /// was handed. `false`: not yet, as another is on its way to the same
    /// host.
    pub fn store(
        &self,
        parsed: u64,
        (rows, cols): (u16, u16),
        binary: &[u8],
        portable: Option<Vec<u8>>,
    ) -> bool {
        // SPYC-TRAP(jar-snapshot-offset): the jar's offset, not `parsed`, which
        // a gap and its resynchronizing byte set apart from it.
        let offset = self
            .0
            .offsets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .at(parsed);
        let forms = [
            (SNAPSHOT_BINARY, Some(stamp(binary))),
            (SNAPSHOT_VT, portable),
        ];
        let bytes = forms.iter().flat_map(|(_, b)| b).map(|b| b.len() as u64);
        let bytes = bytes.sum();
        let frames = forms.into_iter().filter_map(|(format, blob)| {
            Some(Msg::StoreSnapshot(Snapshot {
                format,
                offset,
                rows,
                cols,
                blob: blob?,
            }))
        });
        let taken = if let Some(far) = &self.0.far {
            (self.0.copies).send_far(&self.0.out, far, bytes, frames)
        } else {
            for frame in frames {
                let _ = self.0.out.send(&frame);
            }
            true
        };
        if taken {
            self.0.copies.sent(offset, bytes, (rows, cols));
        }
        taken
    }

    /// Whether a snapshot would wait now for another on its way to the same
    /// host: taking it can wait too.
    fn waits_for_another(&self) -> bool {
        (self.0.far.as_deref()).is_some_and(carried::busy)
    }

    /// Count `n` more bytes of the jar's output as read, by whatever holds the
    /// program: a pane, or a task that a tab may be made of later.
    pub fn count_read(&self, n: usize) {
        self.0
            .offsets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .count_read(n as u64);
    }

    /// How many bytes [`Self::count_read`] has counted.
    fn read(&self) -> u64 {
        self.0
            .offsets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .read()
    }

    /// Note, once the first `parsed` bytes reach the jar's head at take-back,
    /// whether the kitty keyboard flags are on there. The jar's offset they
    /// reach, once that is its head or past it.
    fn note_replay_end(&self, parsed: u64, parser: &Mutex<PaneEngine>) -> Option<u64> {
        let gate = &self.0.gate;
        let reached = self
            .0
            .offsets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .at(parsed);
        if reached < gate.live_from() {
            return None;
        }
        #[cfg(test)]
        self.0.replay_note.wait_while_held();
        let flags = parser
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .kitty_keyboard_flags();
        gate.replay_ended(flags != 0);
        Some(reached)
    }

    /// Hold the parser worker once its parsed bytes reach the jar's head,
    /// before it notes the replay's end, as a loaded machine may: the pane
    /// has shown those bytes by then. [`super::fake::Reading::go_on`] lets
    /// it note the end.
    #[cfg(test)]
    pub fn hold_replay_note(&self) -> super::fake::Reading {
        self.0.replay_note.set(true);
        self.0.replay_note.clone()
    }

    /// How much the jar's log keeps, as far as this knows; 0 for not at all.
    #[cfg(test)]
    pub fn log_keeps(&self) -> u64 {
        self.0.copies.ring.0.load(Ordering::Acquire)
    }

    /// Whether the pane has parsed up to the jar's head at take-back.
    pub fn replay_ended(&self) -> bool {
        self.0.gate.has_ended()
    }

    /// Whether the pane has parsed up to the jar's head at take-back and found
    /// the kitty keyboard flags off there.
    pub fn replay_ended_with_flags_off(&self) -> bool {
        self.0.gate.ended_with_flags_off()
    }

    /// Whether the first `parsed` bytes are due a snapshot, once their time
    /// has come: always in a jar here.
    pub(super) fn wants(&self, parsed: u64) -> bool {
        let link = &self.0;
        link.far.is_none() || {
            let mut offsets = link.offsets.lock().unwrap_or_else(PoisonError::into_inner);
            let offset = offsets.at(parsed);
            drop(offsets);
            link.copies.wants(offset, link.rows_cols())
        }
    }

    /// Whether the jar is behind on what was sent: a snapshot waits.
    fn backlogged(&self) -> bool {
        self.0.out.queued() > BACKLOG
    }
}

/// A parser worker's schedule of snapshots.
pub struct Snapshotter {
    sink: SnapshotSink,
    parsed: u64,
    taken: u64,
    last_taken: Instant,
    last_bytes: Instant,
    /// Whether the replay's end has been noted ([`SnapshotSink::note_replay_end`]).
    replay_noted: bool,
}

impl Snapshotter {
    /// The schedule of a pane whose engine holds what was read of the jar's
    /// output so far: a task's, for a tab made of one.
    pub fn new(sink: SnapshotSink) -> Self {
        let now = Instant::now();
        let read = sink.read();
        Self {
            sink,
            parsed: read,
            taken: read,
            last_taken: now,
            last_bytes: now,
            replay_noted: false,
        }
    }

    /// Whether the terminal's answers to what was parsed so far go to the
    /// program: none to a replayed tail's queries, decided by the jar offset
    /// the parser has reached.
    pub fn replies_pass(&self) -> bool {
        let link = &self.sink.0;
        let parsed_to = link
            .offsets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .at(self.parsed);
        link.gate.passes(parsed_to)
    }

    /// The process group the jar said was in front of the bytes parsed next.
    pub fn in_front(&self) -> Option<u32> {
        let group = (self.sink.0.offsets.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .front_at(self.parsed);
        (group != 0).then_some(group)
    }

    /// `n` more bytes were parsed.
    pub fn parsed(&mut self, n: usize) {
        self.parsed += n as u64;
        self.sink.count_read(n);
        self.last_bytes = Instant::now();
    }

    /// Note the replay's end once the parsed bytes reach it
    /// ([`SnapshotSink::note_replay_end`]). Where in the jar's output that
    /// is, when it was noted just now, for the worker to wake the loop: a pane
    /// holding what was typed for its jar's answer may send it now. At 0 the
    /// program has printed nothing.
    pub fn note_replay(&mut self, parser: &Mutex<PaneEngine>) -> Option<u64> {
        if self.replay_noted {
            return None;
        }
        let reached = self.sink.note_replay_end(self.parsed, parser);
        self.replay_noted = reached.is_some();
        reached
    }

    /// When this has something to do that no byte brings, looked at after a
    /// [`Self::tick`]: the replay's end unnoted, or a snapshot. `None` while
    /// all that was parsed is stored, or too little to send a far jar, or the
    /// program holds an update open.
    pub fn next_due(&self, settled: bool) -> Option<Instant> {
        let again = Instant::now() + LOOK_AGAIN;
        if !self.replay_noted {
            return Some(again);
        }
        if self.parsed == self.taken || !settled || !self.sink.wants(self.parsed) {
            return None;
        }
        let quiet = self.last_bytes.max(self.last_taken) + QUIET;
        let due = quiet.min(self.last_taken + WHILE_FLOWING);
        if self.sink.waits_for_another() {
            // Seconds, as long as a snapshot takes to cross.
            return Some(due.max(Instant::now() + QUIET));
        }
        // One due already had no turn, or its jar is behind.
        Some(if due <= Instant::now() { again } else { due })
    }

    /// Take a snapshot if one is due. `settled` is false while the program
    /// holds a synchronized update open: the screen is mid-frame.
    pub fn tick(&mut self, parser: &Mutex<PaneEngine>, settled: bool) {
        let since = self.last_taken.elapsed();
        let due = (self.last_bytes.elapsed() >= QUIET && since >= QUIET) || since >= WHILE_FLOWING;
        if self.parsed == self.taken || !settled || !due || self.sink.backlogged() {
            return;
        }
        if !self.sink.wants(self.parsed) || self.sink.waits_for_another() {
            return;
        }
        let Some(_turn) = Turn::take() else {
            return;
        };
        self.last_taken = Instant::now();
        let p = parser.lock().unwrap_or_else(PoisonError::into_inner);
        let size = p.screen().size();
        let binary = p.encode_snapshot();
        drop(p);
        let Some(binary) = binary else {
            return;
        };
        let portable = PaneEngine::portable_from_binary(&binary, SCROLLBACK_ROWS);
        if self.sink.store(self.parsed, size, &binary, portable) {
            self.taken = self.parsed;
        }
    }
}

/// One of the few snapshots that may be taken at once; `None` while they're
/// all in use, and the pane tries again on its next pass.
struct Turn;

static RUNNING: AtomicUsize = AtomicUsize::new(0);

impl Turn {
    fn take() -> Option<Self> {
        RUNNING
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < AT_ONCE).then_some(n + 1)
            })
            .ok()
            .map(|_| Self)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::AcqRel);
    }
}

/// A pane's engine at `rows` x `cols`, from an adopted jar's `snapshot`:
/// the binary form when this build made it, else the portable form's replay.
/// One that won't restore leaves the engine blank, and the replay fills it.
pub fn engine_from(snapshot: &Snapshot, (rows, cols): (u16, u16)) -> PaneEngine {
    let mut e = <PaneEngine as Engine>::new(rows, cols, SCROLLBACK_ROWS);
    let restored = match snapshot.format {
        SNAPSHOT_BINARY => unstamp(&snapshot.blob).is_some_and(|b| e.restore_snapshot(b)),
        SNAPSHOT_VT => {
            e.restore_portable(&snapshot.blob, snapshot.rows, snapshot.cols);
            true
        }
        _ => false,
    };
    if !restored {
        crate::spyc_debug!("jar snapshot (format {}) didn't restore", snapshot.format);
    }
    if e.screen().size() != (rows, cols) {
        e.screen_mut().set_size(rows, cols);
    }
    e
}

/// The snapshot an adoption starts from (`JAR_PROTOCOL.md` R17b). The newest
/// this build can use, binary before portable at one offset; one older than
/// the jar's oldest byte too, since past a gap it's still where the program's
/// modes and history come back from.
pub(super) fn choose(
    fetched: &[Snapshot],
    head: u64,
    decodes: impl Fn(&[u8]) -> bool,
) -> Option<&Snapshot> {
    fetched
        .iter()
        .filter(|s| s.offset <= head)
        .filter(|s| match s.format {
            SNAPSHOT_BINARY => decodes(&s.blob),
            SNAPSHOT_VT => true,
            _ => false,
        })
        .max_by_key(|s| (s.offset, s.format == SNAPSHOT_BINARY))
}

/// What made a binary snapshot: this spyc and the libghostty pin it links.
fn build() -> String {
    format!(
        "spyc {} {} ghostty {}",
        env!("CARGO_PKG_VERSION"),
        env!("SPYC_GIT_SHA"),
        spyc_vt_sys::pin::GHOSTTY_COMMIT
    )
}

pub(super) const STAMP_MAGIC: &[u8] = b"spyc-snapshot\0";

/// `blob` with the build that made it ahead of it.
pub(super) fn stamp(blob: &[u8]) -> Vec<u8> {
    let build = build();
    let len = u16::try_from(build.len()).expect("a build name fits in u16");
    [STAMP_MAGIC, &len.to_be_bytes(), build.as_bytes(), blob].concat()
}

/// The snapshot inside `stamped`, when this build made it.
pub(super) fn unstamp(stamped: &[u8]) -> Option<&[u8]> {
    let rest = stamped.strip_prefix(STAMP_MAGIC)?;
    let (len, rest) = rest.split_first_chunk::<2>()?;
    let (build, blob) = rest.split_at_checked(usize::from(u16::from_be_bytes(*len)))?;
    (build == self::build().as_bytes()).then_some(blob)
}

#[cfg(test)]
#[path = "far_copies_tests.rs"]
mod far_copies_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::jar::fake::{Heard, host_in_fake_jar};

    /// Tick `snapshotter` as if `past` was when its last snapshot was taken
    /// and its last bytes came.
    fn tick_since(past: Instant, snapshotter: &mut Snapshotter, parser: &Mutex<PaneEngine>) {
        (snapshotter.last_taken, snapshotter.last_bytes) = (past, past);
        snapshotter.tick(parser, true);
    }

    /// A tab made of a task starts from what the task kept, which may be none
    /// of the program's screen: it stores no snapshot of that over the one the
    /// jar has, but one once the program has printed more.
    #[test]
    fn a_tab_made_of_a_task_is_snapshotted_only_once_more_was_printed() {
        let (jar, host) = host_in_fake_jar(std::process::id());
        let sink = host.snapshot_sink().expect("a host around a jar has one");
        sink.count_read(5);
        let parser = Mutex::new(<PaneEngine as Engine>::new(24, 80, 100));
        let mut snapshotter = Snapshotter::new(sink);
        let past = (snapshotter.last_taken.checked_sub(WHILE_FLOWING))
            .expect("the machine has been up that long");
        tick_since(past, &mut snapshotter, &parser);
        snapshotter.parsed(3);
        // Two at a time across every pane: another test's may be under way.
        crate::patience::until("a snapshot past what the task read", QUIET / 100, || {
            tick_since(past, &mut snapshotter, &parser);
            snapshotter.taken == 8
        });
        let first = loop {
            match jar.heard_for("the snapshot") {
                Heard::Frame(Msg::StoreSnapshot(s)) => break s.offset,
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the connection closed"),
            }
        };
        assert_eq!(first, 8, "a snapshot of what the task kept");
        jar.vanish();
    }
}
