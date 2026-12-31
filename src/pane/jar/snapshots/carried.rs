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

#[derive(Default)]
struct Host {
    /// The last measure of the link up to the host's jars.
    sent: Option<Crossed>,
    /// A take-back's fetch, the other way.
    fetched: Option<Crossed>,
    crossing: Option<Crossing>,
}

/// Whether a snapshot goes to a jar on a host now.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::pane::jar) enum Verdict {
    /// Ahead of ping `n`.
    Send(u64),
    /// Another is on its way to the host: two would each wait behind the
    /// other. One is sent when that one has arrived.
    Busy,
    /// The link hasn't shown that it carries that much in time.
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
        let measure = h.sent.or(h.fetched);
        if h.crossing.is_some() {
            Verdict::Busy
        } else if !measure.map_or(bytes <= FIRST, |c| c.carries(bytes)) {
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
        h.sent = Some(Crossed {
            bytes: c.bytes,
            took,
        });
    });
}

/// The connection that sent ping `n` ended before its answer. `lost`: not by
/// this spyc's doing, so the snapshot ahead of it may be why, and the link is
/// taken to carry it no faster than in the jar's lease.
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
            h.sent = Some(Crossed {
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
}
