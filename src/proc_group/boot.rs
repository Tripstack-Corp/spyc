//! When this boot began, fixed for the whole boot (#1697). Linux gives a
//! process's start only in clock ticks after boot, and the boot's own time
//! (`/proc/stat`'s `btime`) as the wall clock less the time since boot, so a
//! step of the wall clock, forward or back (NTP correcting a VM its host
//! paused, a clock set by hand), moves `btime`, and every start counted from
//! it, by the step, though no process started again. A suspend moves
//! neither: both clocks count it.
//!
//! So the first `btime` read in a boot is kept, in `<state>/boot/<boot_id>`,
//! and every spyc of that boot counts starts from it. The file is made
//! exclusively (`tempfile`'s `persist_noclobber`, a link or a rename that
//! never replaces): the first spyc to make it wins, and no file there is
//! ever replaced. Making it removes boot files untouched for 90 days, and
//! nothing else, so another machine's on a shared home stays; each spyc
//! touches its boot's file as it first reads it, so a boot a spyc started in
//! lately is never swept. The one way back to a moved start: a file that
//! goes mid-boot anyway (a cleaner, or a peer's sweep on a shared home when
//! no spyc has started in this boot for 90 days) is made again by the next
//! spyc from `btime` as it reads then, while spycs already running hold the
//! old start, so after a step the two disagree.
//!
//! Where it can't be kept or read (no state directory, one that can't be
//! written, a file that holds no start, no boot id), there is no boot start
//! and every Linux start reads as unreadable: a gone process still reads as
//! gone, its `/proc` entry being read first, and a live one of this user's
//! is held, never judged by a `btime` that a step could have moved. Said once
//! on stderr (`:stderr`).
//!
//! What a step still moves: a start saved by an older spyc, which counted
//! from `btime` as it read then, until that boot ends; `spyc attach`'s
//! `replaced_since`, which compares a start with a file's modification
//! time; and, on macOS, `kern.boottime`, so `left_of`'s boot check for a
//! program already gone can read a step forward past its start as a boot
//! after it.

use std::io::Write;
use std::path::Path;

/// How long a boot file goes untouched before a later boot removes it.
const STALE: std::time::Duration = std::time::Duration::from_hours(90 * 24);

/// This boot's start, in seconds since the epoch, as kept for it; `None`
/// where none can be kept or read, said once on stderr. A start once kept
/// is held for the process.
#[cfg(target_os = "linux")]
pub(super) fn epoch() -> Option<u64> {
    static KEPT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    #[cfg(test)]
    if super::KEEP_FAILS.get() {
        return None;
    }
    if let Some(secs) = KEPT.get() {
        return Some(*secs);
    }
    match from_kept() {
        Ok(secs) => Some(*KEPT.get_or_init(|| secs)),
        Err(why) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                eprintln!(
                    "spyc: can't keep this boot's start{why}; jar and session checks hold rather than guess"
                );
            });
            None
        }
    }
}

/// This boot's start as kept under the state root, kept now when it isn't;
/// why not, as ` at <path>: <cause>`, when it can't be.
#[cfg(target_os = "linux")]
fn from_kept() -> Result<u64, String> {
    let dir = root()
        .ok_or_else(|| ": no state directory".to_string())?
        .join("boot");
    let id = boot_id().ok_or_else(|| format!(" at {}: no boot id", dir.display()))?;
    let path = dir.join(&id);
    kept(&dir, &id, || {
        Some(super::read_boot_time()).filter(|secs| *secs != 0)
    })
    .map_err(|e| format!(" at {}: {e:#}", path.display()))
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
pub(super) fn boot_id() -> Option<String> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let id = id.trim();
    (!id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
        .then(|| id.to_string())
}

/// The start kept in `dir` for boot `id`, keeping `read`'s when there is
/// none: of two spycs, the one that kept its start first wins. An error when
/// nothing can be kept there, or what is kept can't be read: a file there is
/// never replaced.
fn kept(dir: &Path, id: &str, read: impl Fn() -> Option<u64>) -> anyhow::Result<u64> {
    use anyhow::Context;
    let path = dir.join(id);
    match crate::state::private::open_read(&path) {
        Ok(mut file) => {
            use std::io::Read as _;
            let mut text = String::new();
            file.read_to_string(&mut text).context("reading it")?;
            // Touched as it is read, through the handle it was read by, so a
            // boot a spyc started in lately is never swept as untouched.
            let _ = file.set_modified(std::time::SystemTime::now());
            return secs_in(&text);
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(e).context("reading it");
        }
        Err(_) => {}
    }
    let secs = read().context("the boot time can't be read")?;
    crate::state::private::make_dir(dir).context("making its directory")?;
    let mut draft = tempfile::NamedTempFile::new_in(dir).context("making a draft")?;
    draft
        .write_all(secs.to_string().as_bytes())
        .context("writing a draft")?;
    // Never replaces a file: another spyc's start, kept first, stays.
    if draft.persist_noclobber(&path).is_ok() {
        prune(dir);
    }
    secs_in(&crate::state::private::read_to_string(&path).context("reading it")?)
}

/// The start a kept file holds; 0 is none.
fn secs_in(text: &str) -> anyhow::Result<u64> {
    text.trim()
        .parse()
        .ok()
        .filter(|secs| *secs != 0)
        .ok_or_else(|| anyhow::anyhow!("it holds no start"))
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
    use super::kept as keep;

    fn kept(dir: &std::path::Path, id: &str, read: impl Fn() -> Option<u64>) -> Option<u64> {
        keep(dir, id, read).ok()
    }

    fn names(dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .expect("the dir reads")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// A boot record this user didn't make is never read: the start it holds
    /// decides which processes count as spyc's.
    #[test]
    fn a_boot_record_not_this_users_is_never_read() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert_eq!(kept(dir.path(), "a", || Some(1_000)), Some(1_000));
        let other = rustix::process::getuid().as_raw() + 1;
        let theirs = crate::state::private::as_uid(other, || kept(dir.path(), "a", || Some(2_000)));
        assert_eq!(theirs, None, "another user's boot record was read");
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

    /// A boot's file is touched as it is read, so a boot a spyc started in
    /// lately is never swept as untouched.
    #[test]
    fn a_boots_file_is_touched_as_it_is_read() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert_eq!(kept(dir.path(), "a", || Some(1_000)), Some(1_000));
        let path = dir.path().join("a");
        let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_modified(long_ago))
            .expect("age the boot's file");
        assert_eq!(kept(dir.path(), "a", || Some(9)), Some(1_000));
        let modified = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .expect("its modification time");
        assert!(modified > long_ago, "a boot's file read wasn't touched");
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
        assert_eq!(read.ok(), super::secs_in(&text).ok());
        let file = dir.path().join("a file");
        std::fs::write(&file, "").expect("write");
        let why =
            crate::state::with_state_root(&file, super::from_kept).expect_err("kept in a file");
        assert!(
            why.contains(&file.display().to_string()),
            "the path isn't said: {why}"
        );
    }
}
