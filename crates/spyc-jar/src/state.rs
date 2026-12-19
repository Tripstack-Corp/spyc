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
    /// How far a live owner may fall behind before the program waits (R11).
    pub window: u64,
    /// How long an owner may stay silent before its lease lapses (R21).
    pub deadline: Duration,
    /// How long an ended program's jar waits for an owner to collect the exit.
    pub linger_after_exit: Duration,
    /// R32a: how long the program runs on with no owner before the jar ends
    /// it, as a closed terminal would; `None` waits for an owner however long.
    pub linger: Option<Duration>,
    /// R31: this jar's instance, random at its start and kept across
    /// upgrades, and when it started, in seconds since the epoch.
    pub instance: u64,
    pub created: u64,
    /// Decision M: hold the program until the first owner's `hello` is
    /// accepted, and end the jar, having started nothing, if none comes
    /// within this. Not carried by an upgrade, which can't come before the
    /// program has started.
    pub start_on_owner: Option<Duration>,
    /// The program's environment over the jar's own, as its start carried it
    /// (`--env`, #2182): a jar started through ssh has sshd's login
    /// environment, not its starter's. Not carried by an upgrade, which
    /// can't come before the program has started.
    pub env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}

impl Config {
    /// R12b: whether the program waits, with no owner and the log full,
    /// rather than lose its oldest output. A jar that keeps its exit until
    /// read, a `!` capture's, keeps every byte before it too, so the choice
    /// needs nothing an upgrade doesn't already carry.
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
    /// event per byte (review finding B7). The joined event takes the next
    /// sequence number, so a writer whose cursor is past it as it was still
    /// sends what joined it, from its offset.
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
    /// The latest snapshot of each format (R17a): the binary one for the same
    /// build, the portable one for an upgrade across a pin bump.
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
    /// R26: what a `hello` must present for any role but `Lookup`. Its
    /// starter hands it over on standard input.
    pub token: Vec<u8>,
    /// R18: the owner's key/value store.
    pub info: Vec<(String, String)>,
}

/// The most pairs an owner keeps (S5, #1723, the owner's ruling): pairs
/// can't be removed, and with no limit an owner could grow a handover's
/// blob past what any new image reads.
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
/// front when the flags in force went on (review G8h), absent when none are
/// on or the jar hasn't seen them change.
pub const KITTY_OWNER: &str = "kitty_owner";

/// Why a jar's owner left, as [`OWNER_LEFT`] says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerLeft {
    /// The program asked the jar to end its client (`Msg::Detach`).
    Detached,
    /// It sent nothing for the jar's deadline (R21), and the jar closed it.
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
    /// S5: 256 pairs and 1 MiB of them at most, a pair the owner has still
    /// changeable, the jar's own pairs not counted and not the owner's to set.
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

    /// Round 4: a jar already past a bound (pairs an older jar kept, carried
    /// across an upgrade) still lets the owner change a pair, so long as the
    /// change adds nothing to the measure past its bound.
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

    /// S5: 32 MiB of snapshots at most, of any formats, one of a format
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

    /// Review finding B7 (issue #1443): a program that prints a byte at a
    /// time costs its jar a small multiple of the ring's cap, not the
    /// fifty-odd times that one event per byte costs.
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
}
