//! When this boot began, fixed for the whole boot (#1697). Linux gives a
//! process's start only in clock ticks after boot, and the boot's own time
//! (`/proc/stat`'s `btime`) as the wall clock less the time since boot, so a
//! step of the wall clock (an NTP correction, a VM its host paused and
//! resumed, a clock set by hand) moves `btime`, and every start counted from
//! it, by the step, though no process started again.
//!
//! So the first `btime` read in a boot is kept, in `<state>/boot/<boot_id>`,
//! and every spyc of that boot counts starts from it. The file is made once,
//! by a link that fails where another spyc's already is, and is never
//! replaced: one that can't be read leaves the boot's start unread. Its
//! making removes what earlier boots kept, by their start, so spycs of
//! several machines sharing one home don't remove each other's.
//!
//! Where nothing can be kept (no state directory, or one that can't be
//! written, or no boot id) there is no boot start, and every start reads as
//! unreadable: a live process of this user's is then held, never started
//! beside, and one gone still reads as gone. A start counted from `btime`
//! read now would agree with no other spyc's after a step.
//!
//! What this can't fix: a start is compared with a file's modification time
//! where `spyc attach` asks whether an older session's spyc predates its
//! install (`jar/attach.rs`'s `replaced_since`), and after a step the two
//! count from different clocks, so an upgrade can be asked for that wasn't
//! due. On macOS a process's start is its fork time, which no step moves, but
//! `kern.boottime` moves by the step: `left_of`'s boot check, for a program
//! already gone, can then read a forward step past the program's start as a
//! boot after it and count nothing it left.

use std::io::Write;
use std::path::Path;

/// This boot's start, in seconds since the epoch, as kept for it; `None`
/// while none can be kept or read. Only a start read is held for the process.
#[cfg(target_os = "linux")]
pub(super) fn epoch() -> Option<u64> {
    static KEPT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    if let Some(secs) = KEPT.get() {
        return Some(*secs);
    }
    let secs = from_kept()?;
    Some(*KEPT.get_or_init(|| secs))
}

/// This boot's start as kept under the state root, kept now when it isn't.
#[cfg(target_os = "linux")]
fn from_kept() -> Option<u64> {
    kept(&root()?.join("boot"), &boot_id()?, btime)
}

/// The state root; a unit test that pins none keeps its boot's start in a
/// directory of this user's own, as a spyc keeps it in the user's.
#[cfg(target_os = "linux")]
fn root() -> Option<std::path::PathBuf> {
    let root = crate::state::state_root();
    #[cfg(test)]
    let root = root.or_else(|| {
        let uid = rustix::process::getuid().as_raw();
        Some(std::env::temp_dir().join(format!("spyc-unit-test-state-{uid}")))
    });
    root
}

/// This boot's id, a UUID the kernel makes at boot; `None` for anything
/// else, which could name no file of its own.
#[cfg(target_os = "linux")]
fn boot_id() -> Option<String> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let id = id.trim();
    (!id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
        .then(|| id.to_string())
}

/// `/proc/stat`'s `btime`, as it reads now; a test's
/// [`CLOCK_STEP`](super::CLOCK_STEP) moves it.
#[cfg(target_os = "linux")]
fn btime() -> Option<u64> {
    let stat = std::fs::read_to_string("/proc/stat").ok()?;
    let secs: u64 = stat
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()?;
    #[cfg(test)]
    let secs = secs.checked_add_signed(super::CLOCK_STEP.get())?;
    Some(secs).filter(|secs| *secs != 0)
}

/// The start kept in `dir` for boot `id`, keeping `read`'s when there is
/// none: of two spycs, the one that kept its start first wins. `None` when
/// nothing can be kept there, or what is kept can't be read: a file there is
/// never replaced.
fn kept(dir: &Path, id: &str, read: impl Fn() -> Option<u64>) -> Option<u64> {
    let path = dir.join(id);
    match std::fs::read_to_string(&path) {
        Ok(text) => return secs_in(&text),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return None,
        Err(_) => {}
    }
    let secs = read()?;
    std::fs::create_dir_all(dir).ok()?;
    let mut draft = tempfile::NamedTempFile::new_in(dir).ok()?;
    draft.write_all(secs.to_string().as_bytes()).ok()?;
    // A link never replaces a file: another spyc's start, kept first, stays.
    if draft.persist_noclobber(&path).is_ok() {
        prune(dir, secs);
    }
    secs_in(&std::fs::read_to_string(&path).ok()?)
}

/// The start a kept file holds; 0 is none.
fn secs_in(text: &str) -> Option<u64> {
    text.trim().parse().ok().filter(|secs| *secs != 0)
}

/// Removes what earlier boots kept: each file in `dir` whose start is
/// earlier than this boot's, `secs`, by more than
/// [`START_SLACK_SECS`](super::START_SLACK_SECS). Another machine's boot, sharing the home, is
/// kept; so is a file that can't be read, and another spyc's draft, which
/// `tempfile` names with a leading `.`.
fn prune(dir: &Path, secs: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let earlier = std::fs::read_to_string(entry.path())
            .ok()
            .and_then(|text| secs_in(&text))
            .is_some_and(|kept| kept.saturating_add(super::START_SLACK_SECS) < secs);
        if earlier {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::kept;

    fn names(dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .expect("the dir reads")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// #1697: a second spyc of the boot, reading `btime` after a clock step
    /// moved it, counts from the start the first one kept.
    #[test]
    fn a_boots_start_is_kept_through_a_clock_step() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert_eq!(kept(dir.path(), "a", || Some(1_000)), Some(1_000));
        assert_eq!(kept(dir.path(), "a", || Some(31_143)), Some(1_000));
    }

    /// A new boot keeps its own start, and what an earlier boot kept goes;
    /// a boot no earlier, another machine's sharing the home, stays.
    #[test]
    fn a_new_boot_drops_only_what_earlier_boots_kept() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert_eq!(kept(dir.path(), "a", || Some(1_000)), Some(1_000));
        assert_eq!(kept(dir.path(), "b", || Some(5_000)), Some(5_000));
        assert_eq!(
            names(dir.path()),
            ["b"],
            "the earlier boot's start is still kept"
        );
        let slack = crate::proc_group::START_SLACK_SECS;
        assert_eq!(
            kept(dir.path(), "c", || Some(5_000 + slack)),
            Some(5_000 + slack)
        );
        assert_eq!(kept(dir.path(), "d", || Some(4_000)), Some(4_000));
        assert_eq!(
            names(dir.path()),
            ["b", "c", "d"],
            "a later or as early boot's went"
        );
    }

    /// A kept start that can't be read is never replaced: the boot's start
    /// stays unread, however often it is asked for.
    #[test]
    fn a_damaged_start_is_never_replaced() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().join("a");
        std::fs::write(&path, "not a time").expect("write");
        assert_eq!(kept(dir.path(), "a", || Some(7)), None);
        assert_eq!(kept(dir.path(), "a", || Some(9)), None);
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "not a time");
    }

    /// Where nothing can be kept, or nothing read, there is no start.
    #[test]
    fn nothing_is_kept_where_it_cant_be() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join("a file");
        std::fs::write(&file, "").expect("write");
        assert_eq!(kept(&file, "a", || Some(7)), None);
        assert_eq!(kept(dir.path(), "a", || None), None);
    }

    /// The boot's start is the one kept under the state root, kept there
    /// when it wasn't; a state root that can't be written keeps none, and
    /// no start is made up in its place.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_boots_start_is_kept_under_the_state_root() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let read = crate::state::with_state_root(dir.path(), super::from_kept);
        let id = super::boot_id().expect("premise: this boot has an id");
        let text = std::fs::read_to_string(dir.path().join("boot").join(id))
            .expect("the boot's start is kept under the state root");
        assert_eq!(read, super::secs_in(&text));
        let file = dir.path().join("a file");
        std::fs::write(&file, "").expect("write");
        assert_eq!(crate::state::with_state_root(&file, super::from_kept), None);
    }
}
