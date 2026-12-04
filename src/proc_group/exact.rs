//! A process's exact identity, as the kernel keeps it (#1708): what tells a
//! saved process from a later one with its pid where seconds can't. Linux
//! names a process by its boot (`/proc/sys/kernel/random/boot_id`) and its
//! `starttime` in clock ticks after boot; macOS by its stored start
//! (`pbi_start_tvsec` and `pbi_start_tvusec`), in microseconds. No clock
//! step moves either. A record carries them as optional fields beside its
//! seconds, each named for its unit, so a record of another platform's
//! (a shared home) is never compared in the wrong one; a record without them
//! (3.0's) is judged by its seconds within [`super::START_SLACK_SECS`], for
//! good. macOS has no boot id here: `kern.bootsessionuuid` needs an
//! `unsafe` sysctl.

use serde::{Deserialize, Serialize};

/// A process's exact start, each field absent where it isn't read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Exact {
    /// The boot it runs in (Linux).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_id: Option<uuid::Uuid>,
    /// Its `starttime`, in clock ticks after that boot (Linux).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_ticks: Option<u64>,
    /// Its stored start, in microseconds since the epoch (macOS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_us: Option<u64>,
}

impl Exact {
    /// No exact start: a record judged by its seconds.
    pub const NONE: Self = Self {
        boot_id: None,
        start_ticks: None,
        start_us: None,
    };

    /// Whether it says nothing of a process (its boot aside, which every
    /// process of the boot shares).
    pub const fn is_unread(&self) -> bool {
        self.start_ticks.is_none() && self.start_us.is_none()
    }
}

/// Whether the process saved as `saved` is the one read as `now`, as far
/// as their exact starts say: `Some(false)` when their boots differ or
/// their exact starts do, `Some(true)` when an exact start is the same,
/// `None` when they share none to compare (the seconds decide).
pub fn same(saved: Exact, now: Exact) -> Option<bool> {
    if let (Some(a), Some(b)) = (saved.boot_id, now.boot_id) {
        if a != b {
            return Some(false);
        }
        if let (Some(x), Some(y)) = (saved.start_ticks, now.start_ticks) {
            return Some(x == y);
        }
    }
    if let (Some(x), Some(y)) = (saved.start_us, now.start_us) {
        return Some(x == y);
    }
    None
}

/// Whether the boots of `saved` and `now` are known and differ.
pub fn other_boot(saved: Exact, now: Exact) -> Option<bool> {
    Some(saved.boot_id? != now.boot_id?)
}

/// How a process of a program's session or group started relative to the
/// program, as far as exact starts say: `Some(true)` when no earlier,
/// `None` when they share none to compare. Ticks of one boot order exactly;
/// macOS's microseconds are the wall clock at each fork, so a step back
/// between them is allowed for within the slack.
pub fn no_earlier(program: Exact, member: Exact) -> Option<bool> {
    if let (Some(a), Some(b)) = (program.boot_id, member.boot_id)
        && a == b
        && let (Some(p), Some(m)) = (program.start_ticks, member.start_ticks)
    {
        return Some(m >= p);
    }
    let slack_us = super::START_SLACK_SECS * 1_000_000;
    let (p, m) = (program.start_us?, member.start_us?);
    Some(m.saturating_add(slack_us) >= p)
}

/// This boot's id, read once; `None` when unreadable.
#[cfg(target_os = "linux")]
pub fn this_boot() -> Option<uuid::Uuid> {
    static ID: std::sync::OnceLock<Option<uuid::Uuid>> = std::sync::OnceLock::new();
    *ID.get_or_init(|| super::boot::boot_id().and_then(|id| id.parse().ok()))
}

/// No boot id here: macOS's needs an `unsafe` sysctl.
#[cfg(not(target_os = "linux"))]
pub const fn this_boot() -> Option<uuid::Uuid> {
    None
}
