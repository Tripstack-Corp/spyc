//! When this boot began, fixed for the whole boot (#1697). Linux gives a
//! process's start only in clock ticks after boot, and the boot's own time
//! (`/proc/stat`'s `btime`) as the wall clock less the time since boot, so a
//! step of the wall clock (an NTP correction, a VM its host paused and
//! resumed, a clock set by hand) moves `btime`, and every start counted from
//! it, by the step, though no process started again.
//!
//! So the first `btime` read in a boot is kept, in `<state>/boot/<boot_id>`,
//! and every spyc of that boot counts starts from it. The file is made once,
//! by a link that fails where another spyc's already is, and its making
//! removes what earlier boots kept. Where nothing can be kept, a process
//! counts from its own first read, so its reads still agree with each other.

use std::io::Write;
use std::path::Path;

/// This boot's start, in seconds since the epoch: the one kept for it, else
/// this process's first read; `None` while neither can be read.
#[cfg(target_os = "linux")]
pub(super) fn epoch() -> Option<u64> {
    static KEPT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    if let Some(secs) = KEPT.get() {
        return Some(*secs);
    }
    let dir = crate::state::state_root().map(|root| root.join("boot"));
    let secs = boot_id()
        .and_then(|id| kept(dir.as_deref()?, &id, btime))
        .or_else(btime)?;
    Some(*KEPT.get_or_init(|| secs))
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

/// The start kept in `dir` for boot `id`, keeping `read`'s when none is:
/// of two spycs, the one that kept its start first wins. `None` when
/// nothing can be kept there.
fn kept(dir: &Path, id: &str, read: impl Fn() -> Option<u64>) -> Option<u64> {
    let path = dir.join(id);
    if let Some(secs) = read_kept(&path) {
        return Some(secs);
    }
    let secs = read()?;
    std::fs::create_dir_all(dir).ok()?;
    let mut draft = tempfile::NamedTempFile::new_in(dir).ok()?;
    draft.write_all(secs.to_string().as_bytes()).ok()?;
    // A link never replaces a file: another spyc's start, kept first, stays.
    // One that can't be read, which no spyc made, is replaced.
    let made = match draft.persist_noclobber(&path) {
        Ok(_) => true,
        Err(clobber) if read_kept(&path).is_none() => clobber.file.persist(&path).is_ok(),
        Err(_) => false,
    };
    if made {
        prune(dir, id);
    }
    read_kept(&path)
}

/// The start kept at `path`; 0 is none.
fn read_kept(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path)
        .ok()?
        .trim()
        .parse()
        .ok()
        .filter(|secs| *secs != 0)
}

/// Removes what earlier boots kept: each file in `dir` but boot `id`'s.
/// Another spyc's draft is never one: `tempfile` names its drafts with a
/// leading `.`.
fn prune(dir: &Path, id: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name != id && !name.starts_with('.') {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::kept;

    /// #1697: a second spyc of the boot, reading `btime` after a clock step
    /// moved it, counts from the start the first one kept.
    #[test]
    fn a_boots_start_is_kept_through_a_clock_step() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert_eq!(kept(dir.path(), "a", || Some(1_000)), Some(1_000));
        assert_eq!(kept(dir.path(), "a", || Some(31_143)), Some(1_000));
    }

    /// A new boot keeps its own start, and what the earlier boot kept goes.
    #[test]
    fn a_new_boot_keeps_its_own_start_and_drops_the_earlier_boots() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert_eq!(kept(dir.path(), "a", || Some(1_000)), Some(1_000));
        assert_eq!(kept(dir.path(), "b", || Some(5_000)), Some(5_000));
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .expect("the dir reads")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["b"], "the earlier boot's start is still kept");
    }

    /// A kept start that can't be read is replaced, and the start that
    /// replaces it is kept from then on.
    #[test]
    fn a_damaged_start_is_replaced_once() {
        let dir = tempfile::tempdir().expect("a temp dir");
        std::fs::write(dir.path().join("a"), "not a time").expect("write");
        assert_eq!(kept(dir.path(), "a", || Some(7)), Some(7));
        assert_eq!(kept(dir.path(), "a", || Some(9)), Some(7));
    }

    /// Where nothing can be kept, or nothing read, there is no kept start:
    /// the caller counts from its own read.
    #[test]
    fn nothing_is_kept_where_it_cant_be() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join("a file");
        std::fs::write(&file, "").expect("write");
        assert_eq!(kept(&file, "a", || Some(7)), None);
        assert_eq!(kept(dir.path(), "a", || None), None);
    }
}
