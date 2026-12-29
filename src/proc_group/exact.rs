//! A process's exact identity, as the kernel keeps it (#1708): what tells a
//! saved process from a later one with its pid where seconds can't. Linux
//! names a process by its boot (`/proc/sys/kernel/random/boot_id`) and its
//! `starttime` in clock ticks after boot; macOS by its stored start
//! (`pbi_start_tvsec` and `pbi_start_tvusec`), in microseconds. No clock
//! step moves either. A record carries them as optional fields beside its
//! seconds, each named for its unit, so a record of another platform's
//! (a shared home) is never compared in the wrong one; a record without them
//! (3.0's) is judged by its seconds within [`super::START_SLACK_SECS`], for
//! good. A macOS start carries no boot id: the boot a record names there is
//! its process table's (`super::table`).

use serde::{Deserialize, Serialize};

/// A process's exact start, each field absent where it isn't read. Each is
/// read leniently ([`lenient`]): a record never fails to load for one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Exact {
    /// The boot it runs in (Linux).
    #[serde(
        default,
        deserialize_with = "lenient::boot_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub boot_id: Option<uuid::Uuid>,
    /// Its `starttime`, in clock ticks after that boot (Linux).
    #[serde(
        default,
        deserialize_with = "lenient::count",
        skip_serializing_if = "Option::is_none"
    )]
    pub start_ticks: Option<u64>,
    /// Its stored start, in microseconds since the epoch (macOS).
    #[serde(
        default,
        deserialize_with = "lenient::count",
        skip_serializing_if = "Option::is_none"
    )]
    pub start_us: Option<u64>,
}

/// The exact fields read leniently (#1438's rule: a session is never lost to
/// one field). A value of the wrong shape (a boot id that isn't a UUID, a
/// count that isn't a whole number) is none, said once on stderr; a count of
/// 0 is none, as a start in seconds of 0 is.
pub mod lenient {
    use serde::{Deserialize, Deserializer};
    use serde_json::Value;

    /// A boot id: a UUID's text, else none.
    pub fn boot_id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<uuid::Uuid>, D::Error> {
        Ok(match Option::<Value>::deserialize(d)? {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if let Ok(id) = text.parse() => Some(id),
            Some(other) => ignored("boot id", &other),
        })
    }

    /// A count of ticks or microseconds: a whole number above 0, else none.
    pub fn count<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
        Ok(match Option::<Value>::deserialize(d)? {
            None | Some(Value::Null) => None,
            Some(Value::Number(n)) if let Some(count) = n.as_u64() => {
                Some(count).filter(|c| *c != 0)
            }
            Some(other) => ignored("start", &other),
        })
    }

    /// None, for a saved exact field of the wrong shape, said once.
    fn ignored<T>(what: &str, value: &Value) -> Option<T> {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            crate::stderr_capture::say(format_args!(
                "spyc: a saved process's exact {what} reads {value}, which is none: it is judged by its seconds"
            ));
        });
        None
    }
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
        self.ticks().is_none() && self.us().is_none()
    }

    /// Whether it says all a read here can: a start, and on Linux the boot's
    /// id too, so one held for the process never lacks either.
    pub const fn is_whole(&self) -> bool {
        !self.is_unread() && (self.boot_id.is_some() || !cfg!(target_os = "linux"))
    }

    /// Its ticks, 0 being none.
    const fn ticks(&self) -> Option<u64> {
        match self.start_ticks {
            Some(0) | None => None,
            some => some,
        }
    }

    /// Its microseconds, 0 being none.
    const fn us(&self) -> Option<u64> {
        match self.start_us {
            Some(0) | None => None,
            some => some,
        }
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
        if let (Some(x), Some(y)) = (saved.ticks(), now.ticks()) {
            return Some(x == y);
        }
    }
    if let (Some(x), Some(y)) = (saved.us(), now.us()) {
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
        && let (Some(p), Some(m)) = (program.ticks(), member.ticks())
    {
        return Some(m >= p);
    }
    let slack_us = super::START_SLACK_SECS * 1_000_000;
    let (p, m) = (program.us()?, member.us()?);
    Some(m.saturating_add(slack_us) >= p)
}

/// This boot's id, read once it reads ([`this_boot_from`]).
#[cfg(target_os = "linux")]
pub fn this_boot() -> Option<uuid::Uuid> {
    static ID: std::sync::OnceLock<Option<uuid::Uuid>> = std::sync::OnceLock::new();
    this_boot_from(&ID, super::boot::boot_id)
}

/// [`this_boot`], held in `cell` and read by `read`: a read that fails
/// is read again at the next ask ([`held_once_read`]).
#[cfg(any(target_os = "linux", test))]
pub fn this_boot_from(
    cell: &std::sync::OnceLock<Option<uuid::Uuid>>,
    read: impl FnOnce() -> Option<String>,
) -> Option<uuid::Uuid> {
    held_once_read(cell, || read()?.parse().ok())
}

/// What `cell` holds, else `read`'s value, held there once there is one: a
/// read that fails is tried again at the next ask, so a passing failure (of
/// the boot id's read, say) never leaves this spyc without it, and a record
/// saved later gains it.
/// A cell that held a failed read as none, `*cell.get_or_init(read)`, would
/// keep this spyc without it for good.
pub fn held_once_read<T: Copy>(
    cell: &std::sync::OnceLock<Option<T>>,
    read: impl FnOnce() -> Option<T>,
) -> Option<T> {
    // Only a value read is ever put in the cell.
    if let Some(held) = cell.get() {
        return *held;
    }
    let value = read()?;
    *cell.get_or_init(|| Some(value))
}

/// No boot id in a start here: macOS's is its table's (`super::table`).
#[cfg(not(target_os = "linux"))]
pub const fn this_boot() -> Option<uuid::Uuid> {
    None
}
