//! The process table a spyc runs in (#1848): what a record says of where it
//! was saved, so a spyc sharing a home with another machine, or with a
//! container on the same kernel, never judges that one's processes by its
//! own. Linux names a table by its boot (`boot_id`) and its pid namespace
//! (the inode of `/proc/self/ns/pid`), and the machine by `/etc/machine-id`;
//! macOS names the boot by `kern.bootsessionuuid` and the machine by
//! `kern.bootuuid`, the UUID of its APFS volume group. The host is kept to
//! name it to a person, never to judge by, and is another machine's text:
//! it is read through the one cleaner, `spyc_jar::clean::shown` (#1868).
//!
//! [`judge`] is the one judgement: the same boot and pid namespace is this
//! table; another boot of this machine is gone, where both records are of the
//! machine's own pid namespace (a container's machine id is often its
//! image's); anything else is elsewhere.

use serde::{Deserialize, Deserializer, Serialize};

/// The inode of the pid namespace a Linux machine starts in
/// (`PROC_PID_INIT_INO`), the same on every machine.
pub const INITIAL_PID_NS: u64 = 0xEFFF_FFFC;

/// What names a process table, each part absent where it isn't read. Each is
/// read leniently: a record never fails to load for one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    /// The boot: Linux's `boot_id`, macOS's `kern.bootsessionuuid`.
    #[serde(
        rename = "process_boot",
        default,
        deserialize_with = "super::exact::lenient::boot_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub boot: Option<uuid::Uuid>,
    /// Its pid namespace's inode (Linux).
    #[serde(
        rename = "process_pid_ns",
        default,
        deserialize_with = "super::exact::lenient::count",
        skip_serializing_if = "Option::is_none"
    )]
    pub pid_ns: Option<u64>,
    /// The machine: Linux's machine id, macOS's `kern.bootuuid`.
    #[serde(
        rename = "process_place",
        default,
        deserialize_with = "lenient_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub place: Option<String>,
    /// The host's name, to show, as [`shown_host`] shows it.
    #[serde(
        rename = "process_host",
        default,
        deserialize_with = "lenient_host",
        skip_serializing_if = "Option::is_none"
    )]
    pub host: Option<String>,
}

/// The most characters of a record's text kept: a host name is at most
/// 255 bytes on every system spyc runs on, a machine id far fewer.
const TEXT_CHARS: usize = 255;

/// Text, its first [`TEXT_CHARS`] characters, else none.
fn lenient_text<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Option::<serde_json::Value>::deserialize(d)? {
        Some(serde_json::Value::String(text)) if !text.trim().is_empty() => {
            Some(text.chars().take(TEXT_CHARS).collect())
        }
        _ => None,
    })
}

/// A host name another machine's record gives, as spyc shows it: through
/// the one cleaner (#1868), cut at [`spyc_jar::clean::NAME_AT_MOST`]
/// columns. Shown again, it is unchanged.
pub fn shown_host(host: &str) -> String {
    spyc_jar::clean::shown(host, spyc_jar::clean::NAME_AT_MOST)
}

/// A host name another machine's record gives, read once through
/// [`shown_host`], so every place that names the host shows it cleaned.
fn lenient_host<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(lenient_text(d)?.map(|host| shown_host(&host)))
}

/// How a table whose host isn't known is named to a person.
const ANOTHER_MACHINE: &str = "another machine";

/// A held tab's host (`SavedTab::copy_of`), read so that whatever the field
/// holds still holds the tab: text is shown as [`shown_host`] shows it, and
/// blank text or another value is "another machine". Only its absence, or
/// `null`, holds nothing.
pub fn held_on<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Option::<serde_json::Value>::deserialize(d)? {
        None => None,
        Some(serde_json::Value::String(host)) if !host.trim().is_empty() => Some(shown_host(
            &host.chars().take(TEXT_CHARS).collect::<String>(),
        )),
        Some(_) => Some(ANOTHER_MACHINE.to_owned()),
    })
}

/// Where a record was saved, as this spyc can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whereabouts {
    /// On this process table.
    Here,
    /// On this machine, in a boot before this one: what it ran is gone.
    EarlierBoot,
    /// On another table, or one this spyc can't tell from it.
    Elsewhere,
}

impl Table {
    /// Whether it names a table: a record without a boot is an older spyc's,
    /// which didn't record where it ran.
    pub const fn recorded(&self) -> bool {
        self.boot.is_some()
    }

    /// How it is named to a person: its host, else "another machine".
    pub fn named(&self) -> String {
        self.host
            .clone()
            .unwrap_or_else(|| ANOTHER_MACHINE.to_owned())
    }
}

/// Where the table `saved` is, seen from `here`.
pub fn judge(saved: &Table, here: &Table) -> Whereabouts {
    let (Some(a), Some(b)) = (saved.boot, here.boot) else {
        return Whereabouts::Elsewhere;
    };
    if a == b {
        return if saved.pid_ns == here.pid_ns {
            Whereabouts::Here
        } else {
            Whereabouts::Elsewhere
        };
    }
    let the_machines_own = |t: &Table| t.pid_ns.is_none_or(|ns| ns == INITIAL_PID_NS);
    match (&saved.place, &here.place) {
        (Some(x), Some(y)) if x == y && the_machines_own(saved) && the_machines_own(here) => {
            Whereabouts::EarlierBoot
        }
        _ => Whereabouts::Elsewhere,
    }
}

/// This spyc's table, read once it reads whole: a read that finds no boot is
/// tried again at the next ask.
pub fn here() -> Table {
    static HERE: std::sync::OnceLock<Table> = std::sync::OnceLock::new();
    if let Some(held) = HERE.get() {
        return held.clone();
    }
    let read = read();
    if read.recorded() {
        let _ = HERE.set(read.clone());
    }
    read
}

/// [`here`], read now. On Linux a table without its pid namespace has no
/// boot either: the boot alone can't tell two containers on one kernel apart.
#[cfg(target_os = "linux")]
fn read() -> Table {
    use std::os::unix::fs::MetadataExt;
    let pid_ns = std::fs::metadata("/proc/self/ns/pid").ok().map(|m| m.ino());
    let place = ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .iter()
        .find_map(|path| {
            let text = std::fs::read_to_string(path).ok()?;
            Some(text.trim().to_owned()).filter(|t| !t.is_empty())
        });
    Table {
        boot: pid_ns.and(super::exact::this_boot()),
        pid_ns,
        place,
        host: host(),
    }
}

/// [`here`], read now.
#[cfg(target_os = "macos")]
fn read() -> Table {
    Table {
        boot: sysctl_text(c"kern.bootsessionuuid").and_then(|t| t.parse().ok()),
        pid_ns: None,
        place: sysctl_text(c"kern.bootuuid"),
        host: host(),
    }
}

/// [`here`]: no table is named here.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn read() -> Table {
    Table {
        host: host(),
        ..Table::default()
    }
}

/// The text of the string sysctl `name`, trimmed, else none.
#[cfg(target_os = "macos")]
fn sysctl_text(name: &std::ffi::CStr) -> Option<String> {
    let mut buf = [0u8; 64];
    let mut len = buf.len();
    // SAFETY: `name` is a NUL-terminated C string that outlives the call;
    // `buf` is writable for `len` bytes; `&raw mut len` points at a live,
    // initialized `usize` nothing else borrows during the call, which
    // sysctlbyname reads as the room in `buf` and sets to the bytes it wrote;
    // the new value is null with length 0, so nothing is set.
    let rc = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            buf.as_mut_ptr().cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    let text = buf.get(..len)?.split(|&b| b == 0).next()?;
    let text = std::str::from_utf8(text).ok()?.trim();
    Some(text.to_owned()).filter(|t| !t.is_empty())
}

/// The host's name (`uname`'s nodename), to show.
fn host() -> Option<String> {
    let name = rustix::system::uname();
    let name = name.nodename().to_string_lossy().trim().to_owned();
    Some(name).filter(|n| !n.is_empty())
}

#[cfg(test)]
mod tests {
    use super::{INITIAL_PID_NS, Table, Whereabouts, judge};

    fn table(boot: u128, pid_ns: Option<u64>, place: Option<&str>) -> Table {
        Table {
            boot: Some(uuid::Uuid::from_u128(boot)),
            pid_ns,
            place: place.map(String::from),
            host: None,
        }
    }

    /// Two containers on one kernel share its boot: their pid namespaces
    /// tell them apart.
    #[test]
    fn one_boot_is_one_table_only_in_one_pid_namespace() {
        let here = table(1, Some(7), None);
        assert_eq!(judge(&table(1, Some(7), None), &here), Whereabouts::Here);
        assert_eq!(
            judge(&table(1, Some(8), None), &here),
            Whereabouts::Elsewhere
        );
        assert_eq!(judge(&table(1, None, None), &here), Whereabouts::Elsewhere);
        assert_eq!(
            judge(&table(1, None, None), &table(1, None, None)),
            Whereabouts::Here
        );
    }

    /// Another boot is this machine's earlier one only by its machine id,
    /// and only where both are of the machine's own pid namespace: a
    /// container's machine id is often its image's.
    #[test]
    fn another_boot_is_gone_only_on_this_machine() {
        let host = table(2, Some(INITIAL_PID_NS), Some("m"));
        let earlier = table(1, Some(INITIAL_PID_NS), Some("m"));
        assert_eq!(judge(&earlier, &host), Whereabouts::EarlierBoot);
        assert_eq!(
            judge(&table(1, Some(INITIAL_PID_NS), Some("n")), &host),
            Whereabouts::Elsewhere
        );
        assert_eq!(
            judge(&table(1, Some(INITIAL_PID_NS), None), &host),
            Whereabouts::Elsewhere
        );
        let container = table(2, Some(9), Some("m"));
        assert_eq!(judge(&earlier, &container), Whereabouts::Elsewhere);
        assert_eq!(
            judge(&table(1, Some(9), Some("m")), &host),
            Whereabouts::Elsewhere
        );
        let mac = table(2, None, Some("p"));
        assert_eq!(
            judge(&table(1, None, Some("p")), &mac),
            Whereabouts::EarlierBoot
        );
    }

    /// A record without a boot, an older spyc's, is never this table's,
    /// and neither is any record while this spyc can't read its own boot.
    #[test]
    fn no_boot_is_elsewhere() {
        let here = table(1, Some(7), Some("m"));
        let older = Table::default();
        assert!(!older.recorded());
        assert_eq!(judge(&older, &here), Whereabouts::Elsewhere);
        assert_eq!(judge(&here, &Table::default()), Whereabouts::Elsewhere);
    }

    /// This spyc's own table reads whole where it runs, and is its own.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn this_table_reads_and_is_here() {
        let here = super::here();
        assert!(here.recorded(), "{here:?}");
        assert_eq!(judge(&here, &super::here()), Whereabouts::Here);
    }

    /// A held tab's mark holds it whatever it holds: a host is shown cleaned,
    /// blank text or another value names another machine, and only `null`
    /// holds nothing.
    #[test]
    fn a_held_tabs_mark_holds_it_whatever_it_holds() {
        #[derive(serde::Deserialize)]
        struct Tab {
            #[serde(default, deserialize_with = "super::held_on")]
            copy_of: Option<String>,
        }
        let read = |value: serde_json::Value| {
            serde_json::from_value::<Tab>(serde_json::json!({ "copy_of": value }))
                .expect("a mark never fails the record")
                .copy_of
        };
        assert_eq!(read(serde_json::json!("h")).as_deref(), Some("h"));
        assert_eq!(
            read(serde_json::json!("h\u{9b}2J")),
            Some(super::shown_host("h\u{9b}2J"))
        );
        for other in [
            serde_json::json!(""),
            serde_json::json!(" \t"),
            serde_json::json!(5),
            serde_json::json!(true),
            serde_json::json!({}),
        ] {
            assert_eq!(
                read(other.clone()).as_deref(),
                Some("another machine"),
                "{other}"
            );
        }
        assert_eq!(read(serde_json::Value::Null), None);
        let absent: Tab = serde_json::from_value(serde_json::json!({})).expect("no mark");
        assert_eq!(absent.copy_of, None);
    }

    /// A part of the wrong shape is none, and the record still loads.
    #[test]
    fn a_part_of_the_wrong_shape_is_none() {
        let read: Table = serde_json::from_value(serde_json::json!({
            "process_boot": 5, "process_pid_ns": "x", "process_place": 1, "process_host": "h"
        }))
        .unwrap();
        assert_eq!(
            read,
            Table {
                host: Some("h".into()),
                ..Table::default()
            }
        );
    }
}
