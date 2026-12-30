//! What a jar is, apart from its threads and descriptors.
//!
//! Its configuration, the event log of what its program printed and how big
//! its terminal was, the lease and the exit, and each connection's place in
//! the log. A [`Handover`](crate::handover::Handover) carries all of it across
//! `exec`.
//!
//! The log never parses a byte. Offsets number the bytes the program printed;
//! sequence numbers order the events, so a resize at an offset already sent is
//! still sent once.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::proto::{Role, Snapshot};

/// How a jar was started, kept across upgrades.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub socket: PathBuf,
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub rows: u16,
    pub cols: u16,
    /// Bytes of output the log holds at most.
    pub ring_cap: usize,
    /// How far a live owner may fall behind before the program waits.
    pub window: u64,
    /// How long an owner may stay silent before its lease lapses.
    pub deadline: Duration,
    /// How long an ended program's jar waits for an owner to collect the exit.
    pub linger_after_exit: Duration,
    /// How long the program runs on with no owner before the jar ends it, as a
    /// closed terminal would; `None` waits for an owner however long.
    pub linger: Option<Duration>,
    /// This jar's instance, random at its start and kept across upgrades, and
    /// when it started, in seconds since the epoch.
    pub instance: u64,
    pub created: u64,
    /// Hold the program until the first owner's `hello` is accepted, and end
    /// the jar, having started nothing, if none comes within this
    /// (`JAR_PROTOCOL.md`, decision M). Not carried by an upgrade, which can't
    /// come before the program has started.
    pub start_on_owner: Option<Duration>,
    /// The program's environment over the jar's own, as its start carried it
    /// (`--env`, #2182): a jar started through ssh has sshd's login
    /// environment, not its starter's. Not carried by an upgrade, which
    /// can't come before the program has started.
    pub env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}

impl Config {
    /// Whether the program waits, with no owner and the log full, rather than
    /// lose its oldest output. A jar that keeps its exit until read, a `!`
    /// capture's, keeps every byte before it too, so the choice needs nothing
    /// an upgrade doesn't already carry.
    pub fn blocks_when_full(&self) -> bool {
        self.linger_after_exit == crate::cli::UNTIL_READ
    }
}

/// One entry in the log, at the offset of the next byte after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Out(u64, Vec<u8>),
    Resized(u64, u16, u16),
}

impl Event {
    pub(crate) const fn offset(&self) -> u64 {
        match self {
            Self::Out(o, _) | Self::Resized(o, _, _) => *o,
        }
    }
}

/// The event log: every event at or after `base`, numbered by sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Log {
    pub events: VecDeque<(u64, Event)>,
    pub next_seq: u64,
    /// Offset of the next byte the program prints.
    pub head: u64,
    /// Offset of the oldest byte still held; earlier ones are gone.
    pub base: u64,
    /// Bytes of output the events hold.
    pub held: usize,
    pub cap: usize,
}

/// The most bytes output small enough to join the event before it holds:
/// a PTY read at most (`jar::PTY_READ`).
const JOINED: usize = 8192;

impl Log {
    /// Add `event` at the head. Output read in small pieces joins the output
    /// event before it, up to [`JOINED`] bytes, so a program that prints a
    /// byte at a time costs its log a small multiple of its cap rather than an
    /// event per byte. The joined event takes the next sequence number, so a
    /// writer whose cursor is past it as it was still sends what joined it,
    /// from its offset.
    pub(crate) fn push(&mut self, event: Event) {
        if let Event::Out(at, bytes) = &event {
            self.head += bytes.len() as u64;
            self.held += bytes.len();
            if let Some((seq, Event::Out(o, last))) = self.events.back_mut()
                && *o + last.len() as u64 == *at
                && last.len() + bytes.len() <= JOINED
            {
                last.extend_from_slice(bytes);
                *seq = self.next_seq;
                self.next_seq += 1;
                self.trim(0);
                return;
            }
        }
        self.events.push_back((self.next_seq, event));
        self.next_seq += 1;
        self.trim(0);
    }

    /// Drop the oldest output before `read`, which the owner has, until `n`
    /// bytes more fit: whole events, then, of the event that `read` is inside,
    /// the part before it.
    // SPYC-TRAP(jar-drops-only-the-read-part): [`Self::trim`] drops whole
    // events, so where output joined an event after the owner acknowledged it,
    // its unread end would go with its read start.
    pub(crate) fn make_room(&mut self, n: usize, read: u64) {
        while self.held + n > self.cap {
            match self.events.front_mut() {
                Some((_, Event::Out(o, b))) if *o + b.len() as u64 > read => {
                    let had = usize::try_from(read.saturating_sub(*o)).unwrap_or(0);
                    if had > 0 {
                        b.drain(..had);
                        *o = read;
                        self.held -= had;
                        self.base = read;
                    }
                    return;
                }
                Some((_, Event::Resized(o, ..))) if *o >= read => return,
                None => return,
                Some(_) => {}
            }
            if let Some((_, Event::Out(o, b))) = self.events.pop_front() {
                self.held -= b.len();
                self.base = o + b.len() as u64;
            }
        }
    }

    /// Drop events wholly below `keep_from`, then the oldest until the log
    /// fits its cap.
    pub(crate) fn trim(&mut self, keep_from: u64) {
        while let Some((_, front)) = self.events.front() {
            // An output is wholly before `keep_from` once it ends at or before
            // it; a resize only when it happened strictly before it, since one
            // at `keep_from` lays out every byte from there on.
            let below = match front {
                Event::Out(o, b) => o + b.len() as u64 <= keep_from,
                Event::Resized(o, ..) => *o < keep_from,
            };
            if !below && self.held <= self.cap {
                break;
            }
            if let Some((_, Event::Out(o, b))) = self.events.pop_front() {
                self.held -= b.len();
                self.base = o + b.len() as u64;
            }
        }
        if self.events.is_empty() {
            self.base = self.head;
        }
    }

    /// The first sequence number to send to a client replaying from `from`.
    pub(crate) fn seq_for(&self, from: u64) -> u64 {
        self.events
            .iter()
            .find(|(_, e)| match e {
                Event::Out(o, b) => o + b.len() as u64 > from,
                Event::Resized(o, ..) => *o >= from,
            })
            .map_or(self.next_seq, |(seq, _)| *seq)
    }
}

/// The jar's mutable state, under its one lock.
#[derive(Clone, Debug)]
pub struct State {
    pub log: Log,
    /// The connection that holds the lease.
    pub owner: Option<u64>,
    /// The owner has parsed everything before this offset.
    pub acked: u64,
    /// The latest snapshot of each format: the binary one for the same build,
    /// the portable one for an upgrade across a pin bump.
    pub snapshots: Vec<Snapshot>,
    /// The program's exit: its code, and whether a signal ended it.
    pub exit: Option<(i32, bool)>,
    pub exit_acked: bool,
    /// The owner's connection the exit was sent to, until another owner
    /// takes the lease: an ack from it is taken once its lease has gone, as
    /// its writer can let the lease go on a failed write before its reader
    /// reads the ack (#1602), or a detach let it go after the exit was
    /// written. Set as the writer takes the exit to write, before it writes
    /// it, and only while that connection holds the lease (#1939). Not in a
    /// handover's blob: of the owners' connections, an upgrade carries only
    /// the live one, whose `exit_sent` gives it back (`prepare`).
    pub exit_sent_to: Option<u64>,
    pub pty_eof: bool,
    pub rows: u16,
    pub cols: u16,
    pub next_conn: u64,
    pub ownerless_since: Option<Instant>,
    /// The PTY's foreground process group, 0 until read.
    pub fg: u32,
    /// Whether an owner has connected since the jar started: until one has,
    /// a finite linger waits longer.
    pub had_owner: bool,
    /// What a `hello` must present for any role but `Lookup`. Its starter hands
    /// it over on standard input.
    pub token: Vec<u8>,
    /// The owner's key/value store.
    pub info: Vec<(String, String)>,
}

/// The most pairs an owner keeps (#1723): pairs can't be removed, and with no
/// limit an owner could grow a handover's blob past what any new image reads.
pub const MAX_PAIRS: usize = 256;
/// The most bytes of keys and values an owner's pairs hold.
pub const MAX_PAIR_BYTES: usize = 1 << 20;
/// The most bytes of snapshots a jar keeps, of any formats: room for two
/// at a frame's largest, the binary one and the portable one. The jar never
/// reads a snapshot, so it keeps any format.
pub const MAX_SNAPSHOT_BYTES: usize = 2 * crate::proto::MAX_FRAME;

/// Whether the owner may set `key` to `value` among `info`.
///
/// The pairs it would have then count against [`MAX_PAIRS`] and
/// [`MAX_PAIR_BYTES`]. The jar's own pairs ([`OWNER_LEFT`], [`KITTY_OWNER`])
/// aren't counted, and only the jar sets them: the owner's set of either is
/// refused. A set past a bound is refused only if it adds to what is past it.
pub fn pair_fits(info: &[(String, String)], key: &str, value: &str) -> Result<(), &'static str> {
    let owners = |k: &str| k != OWNER_LEFT && k != KITTY_OWNER;
    if !owners(key) {
        return Err("a pair only the jar sets");
    }
    let (others, other_bytes, had) =
        info.iter()
            .filter(|(k, _)| owners(k))
            .fold((0, 0, None), |(n, b, had), (k, v)| {
                if k == key {
                    (n, b, Some(k.len() + v.len()))
                } else {
                    (n + 1, b + k.len() + v.len(), had)
                }
            });
    let (n, bytes) = (others + 1, other_bytes + key.len() + value.len());
    // A jar already past a bound, its pairs carried from an older jar, still
    // takes a change that adds nothing to what is past it.
    let (n_before, bytes_before) =
        had.map_or((others, other_bytes), |b| (others + 1, other_bytes + b));
    if n > MAX_PAIRS && n > n_before {
        Err("more pairs than a jar keeps (256)")
    } else if bytes > MAX_PAIR_BYTES && bytes > bytes_before {
        Err("more bytes of pairs than a jar keeps (1 MiB)")
    } else {
        Ok(())
    }
}

/// Whether the jar may keep `new` among `snapshots`, replacing one of its
/// format, against [`MAX_SNAPSHOT_BYTES`].
pub fn snapshot_fits(snapshots: &[Snapshot], new: &Snapshot) -> Result<(), &'static str> {
    let others: usize = snapshots
        .iter()
        .filter(|s| s.format != new.format)
        .map(|s| s.blob.len())
        .sum();
    if others + new.blob.len() > MAX_SNAPSHOT_BYTES {
        Err("more bytes of snapshots than a jar keeps (32 MiB)")
    } else {
        Ok(())
    }
}

/// The key of the pair a jar sets among the owner's (`State::info`) as its
/// owner leaves, saying why: a client that sees its connection close asks,
/// and an owner that connects clears it.
pub const OWNER_LEFT: &str = "owner_left";

/// The key of the pair naming who turned the kitty keyboard flags on.
///
/// The jar keeps it among the owner's (`State::info`): the process group in
/// front when the flags in force went on (#1448), absent when none are on or
/// the jar hasn't seen them change.
pub const KITTY_OWNER: &str = "kitty_owner";

/// Why a jar's owner left, as [`OWNER_LEFT`] says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerLeft {
    /// The program asked the jar to end its client (`Msg::Detach`).
    Detached,
    /// It sent nothing for the jar's deadline, and the jar closed it.
    Silent,
    /// Its connection closed, or sent what the jar couldn't read.
    Closed,
}

impl OwnerLeft {
    /// The value of the [`OWNER_LEFT`] pair.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Detached => "detached",
            Self::Silent => "silent",
            Self::Closed => "closed",
        }
    }

    /// The reason an [`OWNER_LEFT`] value names; `None` for one this
    /// version doesn't know.
    pub fn from_word(word: &str) -> Option<Self> {
        [Self::Detached, Self::Silent, Self::Closed]
            .into_iter()
            .find(|w| w.word() == word)
    }
}

/// What a connection is, apart from its socket: enough to resume it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnState {
    pub id: u64,
    pub role: Role,
    /// Where its writer is in the log, as a sequence number and an offset;
    /// `None` until its first `Replay`.
    pub cursor: Option<(u64, u64)>,
    pub exit_sent: bool,
    pub fg_sent: u32,
}

#[cfg(test)]
mod tests {
    /// An owner keeps 256 pairs and 1 MiB of them at most, a pair the owner has
    /// still changeable, the jar's own pairs not counted and not the owner's to
    /// set.
    #[test]
    fn the_owners_pairs_are_bounded_and_the_jars_own_are_not_counted() {
        use super::{KITTY_OWNER, MAX_PAIR_BYTES, MAX_PAIRS, OWNER_LEFT, pair_fits};
        let mut info: Vec<(String, String)> = (0..MAX_PAIRS)
            .map(|i| (format!("k{i}"), "v".to_string()))
            .collect();
        info.push((OWNER_LEFT.into(), "closed".into()));
        assert!(pair_fits(&info, "one-more", "v").is_err());
        assert!(pair_fits(&info, "k0", "changed").is_ok());
        assert!(pair_fits(&info, KITTY_OWNER, "5").is_err());
        assert!(pair_fits(&[], OWNER_LEFT, "closed").is_err());
        let big = "x".repeat(MAX_PAIR_BYTES);
        assert!(pair_fits(&[], "k", &big).is_err());
        assert!(pair_fits(&[], "k", &big[1..]).is_ok());
    }

    /// A jar already past a bound (pairs an older jar kept, carried across an
    /// upgrade) still lets the owner change a pair, so long as the change adds
    /// nothing to the measure past its bound.
    #[test]
    fn a_change_that_adds_nothing_goes_through_past_a_bound() {
        use super::{MAX_PAIR_BYTES, MAX_PAIRS, pair_fits};
        let many: Vec<(String, String)> = (0..MAX_PAIRS + 10)
            .map(|i| (format!("k{i}"), "v".to_string()))
            .collect();
        assert!(
            pair_fits(&many, "k0", "w").is_ok(),
            "a changed pair adds no pair"
        );
        assert!(pair_fits(&many, "new", "v").is_err(), "a new pair adds one");
        let big: Vec<(String, String)> = vec![
            ("a".into(), "x".repeat(MAX_PAIR_BYTES)),
            ("b".into(), "vv".into()),
        ];
        assert!(
            pair_fits(&big, "b", "v").is_ok(),
            "a smaller value adds no bytes"
        );
        assert!(
            pair_fits(&big, "b", "ww").is_ok(),
            "a value of the same size adds no bytes"
        );
        assert!(
            pair_fits(&big, "b", "vvv").is_err(),
            "a larger one adds bytes"
        );
    }

    /// A jar keeps 32 MiB of snapshots at most, of any formats, one of a format
    /// the jar has replaceable.
    #[test]
    fn the_snapshots_kept_are_bounded_by_their_bytes() {
        use super::{MAX_SNAPSHOT_BYTES, Snapshot, snapshot_fits};
        let snap = |format: u16, len: usize| Snapshot {
            format,
            offset: 0,
            rows: 1,
            cols: 1,
            blob: vec![0; len],
        };
        let full = [
            snap(1, MAX_SNAPSHOT_BYTES / 2),
            snap(2, MAX_SNAPSHOT_BYTES / 2),
        ];
        assert!(snapshot_fits(&full, &snap(9, 1)).is_err());
        assert!(snapshot_fits(&full, &snap(2, MAX_SNAPSHOT_BYTES / 2)).is_ok());
    }

    use super::*;

    /// What the log costs in memory beyond its bytes: a slot in the deque
    /// and a heap block (at least 32 bytes) for each event, and each event's
    /// buffer at its capacity.
    fn cost(log: &Log) -> usize {
        log.events
            .iter()
            .map(|(_, e)| {
                std::mem::size_of::<(u64, Event)>()
                    + 32
                    + match e {
                        Event::Out(_, b) => b.capacity(),
                        Event::Resized(..) => 0,
                    }
            })
            .sum()
    }

    /// A program that prints a byte at a time costs its jar a small multiple of
    /// the ring's cap, not the fifty-odd times that one event per byte costs
    /// (#1443).
    #[test]
    fn a_log_fed_a_byte_at_a_time_costs_a_small_multiple_of_its_cap() {
        let cap = 256 << 10;
        let mut log = Log {
            events: VecDeque::new(),
            next_seq: 0,
            head: 0,
            base: 0,
            held: 0,
            cap,
        };
        for _ in 0..2 * cap {
            let at = log.head;
            log.push(Event::Out(at, vec![b'x']));
        }
        assert_eq!(log.held, cap, "the ring holds its cap");
        assert!(
            cost(&log) <= 3 * cap,
            "{} events cost {} bytes for {} held",
            log.events.len(),
            cost(&log),
            log.held
        );
    }

    /// Output pushed as a jar that waits pushes it, acknowledged at any byte,
    /// against a plain copy of all of it: every byte and every resize from the
    /// acknowledged one on is still there for the next owner, in its place, the
    /// log is within its cap, starts no later than one that drops whole events
    /// alone, and moves at most one event's bytes for each acknowledgement.
    #[test]
    fn a_log_that_waits_keeps_every_unread_byte() {
        const CAP: usize = 40 << 10;
        const READ: usize = crate::jar::PTY_READ;
        let empty = || Log {
            events: VecDeque::new(),
            next_seq: 0,
            head: 0,
            base: 0,
            held: 0,
            cap: CAP,
        };
        // Any numbers do, the same each run.
        let mut seed = 1510_u64;
        let mut any = move |below: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            usize::try_from(seed >> 33).unwrap() % below
        };
        let mut cut_inside = 0;
        for _ in 0..60 {
            let (mut log, mut whole_events) = (empty(), empty());
            let (mut all, mut sizes) = (Vec::<u8>::new(), Vec::<u64>::new());
            let (mut acked, mut moved, mut acks) = (0_u64, 0, 0);
            let most = [1, 200, READ][any(3)];
            for _ in 0..1500 {
                let unread = usize::try_from(log.head - acked).unwrap();
                match any(20) {
                    0 => {
                        acked += any(unread + 1) as u64;
                        acks += 1;
                    }
                    1 => {
                        sizes.push(log.head);
                        for log in [&mut log, &mut whole_events] {
                            log.push(Event::Resized(log.head, 24, 80));
                        }
                    }
                    // The program waits (`pump_pty`).
                    _ if unread + READ > CAP => {}
                    _ => {
                        let n = 1 + any(most);
                        let bytes: Vec<u8> = (0..n).map(|_| any(256) as u8).collect();
                        all.extend(&bytes);
                        let inside = !log.events.iter().any(|(_, e)| e.offset() == acked);
                        log.make_room(n, acked);
                        // Cut there: an event starts at the acknowledged byte
                        // that none did.
                        if let Some((_, Event::Out(o, b))) = log.events.front()
                            && inside
                            && *o == acked
                        {
                            moved += b.len();
                            cut_inside += 1;
                        }
                        for log in [&mut log, &mut whole_events] {
                            log.push(Event::Out(log.head, bytes.clone()));
                        }
                    }
                }
                assert!(log.held <= CAP, "{} held", log.held);
                assert!(log.base <= acked, "{} past {acked}", log.base);
                assert!(log.base <= whole_events.base);
                assert!(moved <= acks * READ, "{moved} moved for {acks} acks");
                let mut at = log.base;
                let mut kept = Vec::new();
                for (_, e) in &log.events {
                    assert_eq!(e.offset(), at, "the events tile the log");
                    match e {
                        Event::Out(o, b) => {
                            let o = usize::try_from(*o).unwrap();
                            assert!(all[o..].starts_with(b), "its own bytes");
                            at += b.len() as u64;
                        }
                        Event::Resized(o, ..) => kept.push(*o),
                    }
                }
                assert_eq!((at, log.head), (log.head, all.len() as u64));
                assert_eq!(log.held as u64, log.head - log.base);
                let unseen = |of: &[u64]| -> Vec<u64> {
                    of.iter().copied().filter(|o| *o >= acked).collect()
                };
                assert_eq!(unseen(&kept), unseen(&sizes), "each size still to lay out");
            }
        }
        assert!(cut_inside > 100, "premise: {cut_inside} cuts in an event");
    }

    /// Room is made only of what was read, and of no more of it than is needed
    /// but for the event its end is inside: from that byte on every byte stays,
    /// and a resize at it.
    #[test]
    fn room_is_made_only_of_what_was_read() {
        // Bytes wanted, the byte read to; the log's first byte and its events.
        for (n, read, base, left) in [
            (0, 18, 10, 3),
            (1, 0, 10, 3),
            (1, 10, 10, 3),
            (1, 11, 11, 3),
            (1, 13, 13, 3),
            (1, 14, 14, 2),
            (8, 14, 14, 2),
            (1, 15, 14, 2),
            (5, 15, 15, 1),
            (8, 17, 17, 1),
            (8, 18, 18, 0),
            (8, u64::MAX, 18, 0),
        ] {
            let mut log = Log {
                events: VecDeque::from([
                    (3, Event::Out(10, b"abcd".to_vec())),
                    (4, Event::Resized(14, 30, 90)),
                    (5, Event::Out(14, b"efgh".to_vec())),
                ]),
                next_seq: 6,
                head: 18,
                base: 10,
                held: 8,
                cap: 8,
            };
            log.make_room(n, read);
            let case = format!("room for {n}, read to {read}");
            assert_eq!((log.base, log.events.len()), (base, left), "{case}");
            let mut kept = Vec::<u8>::new();
            for (_, e) in &log.events {
                assert_eq!(e.offset(), base + kept.len() as u64, "{case}");
                if let Event::Out(_, b) = e {
                    kept.extend(b);
                }
            }
            let from = usize::try_from(base - 10).unwrap();
            assert_eq!(kept, b"abcdefgh"[from..], "{case}");
            assert_eq!(log.held, kept.len(), "{case}");
        }
    }

    /// A jar that waits fills its 4 MiB, by reads as a Linux terminal hands
    /// them over, with the owner's place inside the first event: that event's end
    /// is moved once, and nothing after it.
    #[test]
    fn filling_the_log_moves_the_bytes_of_one_event_once() {
        const CAP: usize = 4 << 20;
        const READ: usize = 4095;
        let mut log = Log {
            events: VecDeque::new(),
            next_seq: 0,
            head: 0,
            base: 0,
            held: 0,
            cap: CAP,
        };
        log.push(Event::Out(0, vec![b'a'; JOINED]));
        let read = JOINED as u64 - 1;
        let mut bases = Vec::new();
        while log.head - read + JOINED as u64 <= CAP as u64 {
            log.make_room(READ, read);
            log.push(Event::Out(log.head, vec![b'b'; READ]));
            bases.push(log.base);
        }
        bases.dedup();
        assert_eq!(bases, [0, read], "one cut");
        assert_eq!(log.held as u64, log.head - read);
    }
}
