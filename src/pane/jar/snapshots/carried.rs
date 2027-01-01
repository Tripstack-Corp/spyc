//! What the link to each host has carried to its jars, which decides whether
//! a far tab's snapshot is sent at all (#2834).
//!
//! The jar lets its owner go once a frame takes longer than its lease to
//! arrive whole, or nothing arrives for that long (`OWNER_DEADLINE`). Every
//! tab on a host shares one ssh connection, so a snapshot larger than the
//! link carries within it loses every tab there its lease: their pings wait
//! behind it. So a snapshot goes only when the link has shown that it carries
//! that much within [`BUDGET`], and one at a time on a host.
//!
//! The measure is end to end: a ping goes just behind each snapshot, and the
//! time from its queuing to the jar's pong is the time it took. That counts
//! the round trip and whatever was queued either way too, so it reads long
//! and never short: a slow link's pong waits behind the jar's output, and
//! the time between the pongs of a ping ahead and one behind can then be
//! none at all. ssh and the kernel take a snapshot's bytes off the socket
//! long before they cross the link, so how fast the outbox empties says too
//! little. A snapshot whose pong never came, its connection lost, counts as
//! if it took the lease. A take-back's fetch of the jar's own snapshots, the
//! other way, is the measure of a host nothing was sent to yet; with neither,
//! [`FIRST`] bytes.
//!
//! A link given up on may be fast again, and nothing small enough to show it
//! may be due, as every tab there has a full scrollback. So once a snapshot
//! was lost, or took longer than [`BUDGET`], one goes after a while whatever
//! the measure says ([`Again`], #2860). The same goes for a link that nothing
//! has measured, as where every tab printed a lot from its start. On a link still too slow it can cost
//! the tabs there their lease, so each wait is longer than the one before.
//!
//! A snapshot not sent costs nothing now: the jar keeps what was printed
//! since the one it holds, and a take-back replays it.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use spyc_jar::limits::OWNER_DEADLINE;

use crate::pane::jar::front::FRONT_PINGS;

/// The longest a snapshot may take to cross, by the link's last measure: well
/// inside the jar's lease, as another tab's ping waits behind it.
pub(in crate::pane::jar) const BUDGET: Duration =
    Duration::from_secs(OWNER_DEADLINE.as_secs() * 2 / 5);

/// How long after a link gave a snapshot up one goes there again, measure or
/// none: the first time, how many times longer after each one given up since,
/// and the longest.
const AGAIN_AFTER: Duration = Duration::from_mins(10);
const AGAIN_LONGER: u32 = 4;
const AGAIN_AT_MOST: Duration = Duration::from_hours(6);

/// The bytes a host's link is trusted with before anything has measured it:
/// 2 s at 1 Mbit/s.
pub(in crate::pane::jar) const FIRST: u64 = 256 << 10;

/// The pings behind snapshots: apart from the reader's and the writer's
/// (counted up from 1), those that ask who is in front, the input's (from
/// `1 << 62`) and the restart's.
const COPY_PINGS: u64 = 1 << 60;
const _: () = assert!(COPY_PINGS << 1 <= FRONT_PINGS);

/// A measure: `bytes` arrived in `took`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Crossed {
    bytes: u64,
    took: Duration,
}

impl Crossed {
    /// Whether `bytes` more cross within [`BUDGET`] at this pace.
    fn carries(self, bytes: u64) -> bool {
        u128::from(bytes) * self.took.as_nanos() <= u128::from(self.bytes) * BUDGET.as_nanos()
    }
}

/// A snapshot on its way: the ping behind it, its bytes and when it was
/// queued.
struct Crossing {
    ping: u64,
    bytes: u64,
    queued: Instant,
}

/// A link that gave a snapshot up, by losing it or by taking longer than
/// [`BUDGET`], or that nothing has measured, and when one goes there whatever
/// the measure says.
#[derive(Clone, Copy)]
struct Again {
    /// The bytes of the largest given up, or passed over unmeasured: one as large that arrives in time
    /// shows the link carries them.
    bytes: u64,
    due: Instant,
    after: Duration,
}

#[derive(Default)]
struct Host {
    /// The last measure of the link up to the host's jars.
    sent: Option<Crossed>,
    /// A take-back's fetch, the other way.
    fetched: Option<Crossed>,
    crossing: Option<Crossing>,
    again: Option<Again>,
}

impl Host {
    /// A snapshot crossed as `c` says, or was lost.
    fn measured(&mut self, c: Crossed) {
        self.sent = Some(c);
        if c.took > BUDGET {
            let after = self.again.map_or(AGAIN_AFTER, |a| {
                a.after.saturating_mul(AGAIN_LONGER).min(AGAIN_AT_MOST)
            });
            self.again = Some(Again {
                bytes: self.again.map_or(c.bytes, |a| a.bytes.max(c.bytes)),
                due: Instant::now() + after,
                after,
            });
        } else if self.again.is_some_and(|a| c.bytes >= a.bytes) {
            self.again = None;
        }
    }

    /// A snapshot of `bytes` wasn't sent. With no measure of the link, one may
    /// never come: it is tried after a while, as one that gave a snapshot up.
    fn passed_over(&mut self, bytes: u64) {
        if self.sent.or(self.fetched).is_none() && self.again.is_none() {
            self.again = Some(Again {
                bytes,
                due: Instant::now() + AGAIN_AFTER,
                after: AGAIN_AFTER,
            });
        }
    }

    /// Whether `bytes` go now, none being on its way.
    fn takes(&self, bytes: u64) -> bool {
        let measure = self.sent.or(self.fetched);
        measure.map_or(bytes <= FIRST, |c| c.carries(bytes))
            || self.again.is_some_and(|a| a.due <= Instant::now())
    }
}

/// Whether a snapshot goes to a jar on a host now.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::pane::jar) enum Verdict {
    /// Ahead of ping `n`.
    Send(u64),
    /// Another is on its way to the host: two would each wait behind the
    /// other. One is sent when that one has arrived.
    Busy,
    /// The link hasn't shown that it carries that much in time, and isn't due
    /// to be tried again.
    TooSlow,
}

static HOSTS: Mutex<BTreeMap<String, Host>> = Mutex::new(BTreeMap::new());
static PINGS: AtomicU64 = AtomicU64::new(COPY_PINGS);

fn with<T>(host: &str, f: impl FnOnce(&mut Host) -> T) -> T {
    let mut hosts = HOSTS.lock().unwrap_or_else(PoisonError::into_inner);
    f(hosts.entry(host.to_owned()).or_default())
}

/// Whether a snapshot of `bytes` goes to a jar on `host` now; once it may, it
/// is on its way from then.
pub(in crate::pane::jar) fn send(host: &str, bytes: u64) -> Verdict {
    let verdict = with(host, |h| {
        if h.crossing.is_some() {
            Verdict::Busy
        } else if !h.takes(bytes) {
            h.passed_over(bytes);
            Verdict::TooSlow
        } else {
            let ping = PINGS.fetch_add(1, Ordering::Relaxed);
            h.crossing = Some(Crossing {
                ping,
                bytes,
                queued: Instant::now(),
            });
            Verdict::Send(ping)
        }
    });
    crate::spyc_debug!("snapshot of {bytes} bytes to {host}: {verdict:?}");
    verdict
}

/// Whether a snapshot is on its way to `host`.
pub(in crate::pane::jar) fn busy(host: &str) -> bool {
    with(host, |h| h.crossing.is_some())
}

/// Whether `n` is one of the pings [`send`] gave.
pub(in crate::pane::jar) const fn behind_a_snapshot(n: u64) -> bool {
    n >= COPY_PINGS && n < COPY_PINGS << 1
}

/// The jar on `host` answered ping `n`: the snapshot ahead of it arrived.
pub(in crate::pane::jar) fn answered(host: &str, n: u64) {
    with(host, |h| {
        let Some(c) = h.crossing.take_if(|c| c.ping == n) else {
            return;
        };
        let took = c.queued.elapsed();
        crate::spyc_debug!(
            "snapshot of {} bytes to {host} arrived in {took:?}",
            c.bytes
        );
        h.measured(Crossed {
            bytes: c.bytes,
            took,
        });
    });
}

/// The connection that sent ping `n` ended before its answer. `lost`: not by
/// this spyc's doing, so the snapshot ahead of it may be why, and the link is
/// taken to carry it no faster than in the jar's lease, until it is tried again
/// ([`Again`]).
pub(in crate::pane::jar) fn unanswered(host: &str, n: u64, lost: bool) {
    with(host, |h| {
        let unanswered = h.crossing.take_if(|c| c.ping == n);
        if let Some(c) = &unanswered {
            crate::spyc_debug!(
                "snapshot of {} bytes to {host} unanswered, lost {lost}",
                c.bytes
            );
        }
        if let Some(c) = unanswered
            && lost
        {
            h.measured(Crossed {
                bytes: c.bytes,
                took: c.queued.elapsed().max(OWNER_DEADLINE),
            });
        }
    });
}

/// A take-back fetched `bytes` of snapshots from a jar on `host` in `took`.
pub(in crate::pane::jar) fn fetched(host: &str, bytes: u64, took: Duration) {
    if bytes > 0 {
        crate::spyc_debug!("snapshots of {bytes} bytes from {host} fetched in {took:?}");
        with(host, |h| h.fetched = Some(Crossed { bytes, took }));
    }
}

/// As if the wait after the last snapshot `host`'s link gave up were over.
#[cfg(test)]
pub(in crate::pane::jar) fn a_while_later(host: &str) {
    with(host, |h| {
        if let Some(again) = &mut h.again {
            again.due = (again.due.checked_sub(again.after)).expect("up that long");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The measure of `host`'s link, as if `bytes` had taken `took`.
    fn measured(host: &str, bytes: u64, took: Duration) {
        with(host, |h| h.sent = Some(Crossed { bytes, took }));
    }

    /// A host whose link nothing measured takes [`FIRST`] bytes, one at a
    /// time; then what its last snapshot showed decides, whatever a fetch
    /// showed.
    #[test]
    fn a_hosts_last_snapshot_decides_what_it_is_sent() {
        let host = "carried-decides";
        assert_eq!(send(host, FIRST + 1), Verdict::TooSlow);
        let Verdict::Send(ping) = send(host, FIRST) else {
            panic!("no first snapshot of FIRST bytes");
        };
        assert!(busy(host));
        assert_eq!(send(host, 1), Verdict::Busy);
        answered(host, ping + 1);
        assert!(busy(host), "another ping's pong");
        answered(host, ping);
        assert!(!busy(host));
        fetched(host, 1, Duration::from_secs(60));
        measured(host, 1 << 20, BUDGET);
        assert!(matches!(send(host, 1 << 20), Verdict::Send(_)));
        with(host, |h| h.crossing = None);
        assert_eq!(send(host, (1 << 20) + 1), Verdict::TooSlow);
    }

    /// A snapshot whose connection was lost counts as taking the jar's lease;
    /// one whose connection this spyc ended counts for nothing.
    #[test]
    fn a_snapshot_never_answered_counts_only_when_its_connection_was_lost() {
        let host = "carried-lost";
        fetched(host, 100 << 20, Duration::from_secs(1));
        let Verdict::Send(ping) = send(host, 1 << 20) else {
            panic!("not as the fetch showed");
        };
        unanswered(host, ping, false);
        assert!(with(host, |h| h.sent.is_none() && h.crossing.is_none()));
        let Verdict::Send(ping) = send(host, 1 << 20) else {
            panic!("not as the fetch showed");
        };
        unanswered(host, ping, true);
        assert_eq!(send(host, 1 << 20), Verdict::TooSlow, "sent again");
        assert!(matches!(send(host, 400 << 10), Verdict::Send(_)));
    }

    /// The ping of the snapshot of `bytes` that goes to `host`.
    fn goes(host: &str, bytes: u64, what: &str) -> u64 {
        match send(host, bytes) {
            Verdict::Send(ping) => ping,
            other => panic!("{what}: {other:?}"),
        }
    }

    /// The snapshot of ping `n` on its way to `host`, as if queued `ago`.
    fn queued(host: &str, ago: Duration) {
        with(host, |h| {
            let c = h.crossing.as_mut().expect("one is on its way");
            c.queued = c.queued.checked_sub(ago).expect("up that long");
        });
    }

    /// A link that lost a large snapshot is sent one again after a while, and
    /// only one: lost too, it is waited for anew. One that arrives in time ends
    /// that (#2860).
    #[test]
    fn a_link_that_lost_a_snapshot_is_tried_once_after_each_wait() {
        let (host, large) = ("carried-tried", 2 << 20);
        fetched(host, 100 << 20, Duration::from_secs(1));
        let ping = goes(host, large, "as the fetch showed");
        unanswered(host, ping, true);
        for tried in 1..=3 {
            assert_eq!(send(host, large), Verdict::TooSlow, "before try {tried}");
            a_while_later(host);
            let ping = goes(host, large, "after a while");
            assert_eq!(send(host, 1), Verdict::Busy, "one at a time");
            unanswered(host, ping, true);
        }
        a_while_later(host);
        let ping = goes(host, large, "after a while");
        answered(host, ping);
        let ping = goes(host, large, "over a link that carried one");
        unanswered(host, ping, false);
        goes(host, large, "over a link that carried one");
    }

    /// Each wait after a loss is longer than the one before, up to the longest:
    /// a link that is slow for good costs its tabs few leases (#2860).
    #[test]
    fn each_wait_to_try_a_link_again_is_longer() {
        let mut link = Host::default();
        let lost = Crossed {
            bytes: 2 << 20,
            took: OWNER_DEADLINE,
        };
        let waits: Vec<u64> = (0..5)
            .map(|_| {
                link.measured(lost);
                let again = link.again.expect("it is tried again");
                assert!(!link.takes(lost.bytes), "at once");
                again.after.as_secs() / 60
            })
            .collect();
        assert_eq!(waits, [10, 40, 160, 360, 360]);
        link.measured(Crossed {
            took: Duration::from_secs(1),
            ..lost
        });
        link.measured(lost);
        assert_eq!(link.again.map(|a| a.after), Some(AGAIN_AFTER), "anew");
    }

    /// One that arrived, but too late to be sent again, is waited for as a
    /// lost one is. A small one that arrives meanwhile, slowly, doesn't end the
    /// wait (#2860).
    #[test]
    fn a_link_that_was_slow_once_is_tried_again_after_a_while() {
        let (host, large) = ("carried-late", 2 << 20);
        fetched(host, 100 << 20, Duration::from_secs(1));
        let ping = goes(host, large, "as the fetch showed");
        queued(host, BUDGET * 2);
        answered(host, ping);
        assert_eq!(send(host, large), Verdict::TooSlow);
        let ping = goes(host, 64 << 10, "a small one");
        queued(host, BUDGET / 2);
        answered(host, ping);
        assert_eq!(send(host, large), Verdict::TooSlow);
        a_while_later(host);
        goes(host, large, "after a while");
    }

    /// A large snapshot was lost, then a small one of another tab: the small
    /// one arriving, slowly, says nothing of the large, which still goes after
    /// a while (#2860).
    #[test]
    fn a_small_snapshot_lost_after_a_large_one_leaves_the_large_one_its_try() {
        let (host, large, small) = ("carried-both", 2 << 20, 64 << 10);
        fetched(host, 100 << 20, Duration::from_secs(1));
        let ping = goes(host, large, "as the fetch showed");
        unanswered(host, ping, true);
        let ping = goes(host, small, "as the lost one's pace allows");
        unanswered(host, ping, true);
        a_while_later(host);
        let ping = goes(host, small, "after a while");
        queued(host, BUDGET / 2);
        answered(host, ping);
        a_while_later(host);
        goes(host, large, "after a while");
    }

    /// Tabs that print a lot from their start never have a snapshot small
    /// enough to go unmeasured, so a large one goes after a while, once: lost,
    /// it is waited for as any other (#2860).
    #[test]
    fn a_link_nothing_has_measured_is_tried_after_a_while() {
        let (host, large) = ("carried-unmeasured", 2 << 20);
        assert_eq!(send(host, large), Verdict::TooSlow);
        assert_eq!(send(host, large), Verdict::TooSlow, "at once");
        a_while_later(host);
        let ping = goes(host, large, "after a while");
        unanswered(host, ping, true);
        assert_eq!(send(host, large), Verdict::TooSlow, "lost");
        a_while_later(host);
        let ping = goes(host, large, "after another while");
        answered(host, ping);
        goes(host, large, "over a link that carried one");
    }

    /// A link that only ever carried a small snapshot slowly is never tried
    /// with a large one: nothing was given up there, and it would lose every
    /// tab its lease.
    #[test]
    fn a_link_known_as_slow_by_a_small_snapshot_is_never_tried() {
        let host = "carried-slow";
        let ping = goes(host, 128 << 10, "the first");
        queued(host, BUDGET / 2);
        answered(host, ping);
        a_while_later(host);
        assert_eq!(send(host, 2 << 20), Verdict::TooSlow);
    }
}
