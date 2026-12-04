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
//! replaced. Making it removes boot files untouched for 90 days, and nothing
//! else, so another machine's sharing the home stays.
//!
//! A machine that can't keep the file (no state directory, one that can't be
//! written or read, no boot id) counts from `btime` read afresh, as spyc did
//! before: a clock step still moves its starts.
//!
//! What a step still moves elsewhere: `spyc attach` compares an older
//! session spyc's start with its binary's modification time
//! (`jar/attach.rs`'s `replaced_since`), which after a step count from
//! different clocks, so it can ask for an upgrade that wasn't due. On macOS a
//! process's start is its fork time, which no step moves, but
//! `kern.boottime` moves by the step: for a program already gone,
//! `left_of`'s boot check can read a step forward past the program's start
//! as a boot after it, and count nothing the program left.

use std::io::Write;
use std::path::Path;

/// How long a boot file goes untouched before a later boot removes it.
const STALE: std::time::Duration = std::time::Duration::from_secs(90 * 24 * 60 * 60);

/// This boot's start, in seconds since the epoch, as kept for it; `None`
/// where none can be kept. A start once kept is held for the process.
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
    kept(&root()?.join("boot"), &boot_id()?, || {
        Some(super::read_boot_time()).filter(|secs| *secs != 0)
    })
}

/// The state root; a unit test that pins none keeps its boot's start in a
/// temporary directory of the test process's own.
#[cfg(target_os = "linux")]
fn root() -> Option<std::path::PathBuf> {
    let root = crate::state::state_root();
    #[cfg(test)]
    let root = root.or_else(|| {
        static TEST_ROOT: std::sync::OnceLock<Option<tempfile::TempDir>> =
            std::sync::OnceLock::new();
        TEST_ROOT
            .get_or_init(|| tempfile::tempdir().ok())
            .as_ref()
            .map(|dir| dir.path().to_path_buf())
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
        prune(dir);
    }
    secs_in(&std::fs::read_to_string(&path).ok()?)
}

/// The start a kept file holds; 0 is none.
fn secs_in(text: &str) -> Option<u64> {
    text.trim().parse().ok().filter(|secs| *secs != 0)
}

/// Removes each boot file in `dir` untouched for [`STALE`]. Another spyc's
/// draft, which `tempfile` names with a leading `.`, is never one.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > STALE);
        if stale {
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

    /// A new boot removes only boot files long untouched: another machine's
    /// on a shared home stays, whatever its start.
    #[test]
    fn a_new_boot_removes_only_boot_files_long_untouched() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert_eq!(kept(dir.path(), "old", || Some(1_000)), Some(1_000));
        assert_eq!(kept(dir.path(), "other", || Some(1_000)), Some(1_000));
        let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
        std::fs::File::options()
            .write(true)
            .open(dir.path().join("old"))
            .and_then(|f| f.set_modified(long_ago))
            .expect("age the old boot's file");
        assert_eq!(kept(dir.path(), "new", || Some(5_000)), Some(5_000));
        assert_eq!(names(dir.path()), ["new", "other"]);
    }

    /// A kept start that can't be read is never replaced.
    #[test]
    fn a_damaged_start_is_never_replaced() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().join("a");
        std::fs::write(&path, "not a time").expect("write");
        assert_eq!(kept(dir.path(), "a", || Some(7)), None);
        assert_eq!(kept(dir.path(), "a", || Some(9)), None);
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "not a time");
    }

    /// Where nothing can be kept, or nothing read, there is no kept start.
    #[test]
    fn nothing_is_kept_where_it_cant_be() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join("a file");
        std::fs::write(&file, "").expect("write");
        assert_eq!(kept(&file, "a", || Some(7)), None);
        assert_eq!(kept(dir.path(), "a", || None), None);
    }

    /// The boot's start is the one kept under the state root, kept there
    /// when it wasn't; a state root that can't be written keeps none.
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
