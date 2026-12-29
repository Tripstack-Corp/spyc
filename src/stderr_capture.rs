//! While the TUI owns the screen, spyc's stderr (fd 2) points at a per-run log
//! file instead of the terminal. Whatever writes there — a library's warning,
//! macOS's malloc notice from a child between `fork` and `exec`, a helper
//! spawned with an inherited stderr — lands in the `:stderr` log rather than
//! over the frame.
//!
//! A file, not a pipe: a write never blocks however far behind the reader is,
//! what a crash prints on its way down is still on disk afterwards, and a child
//! that outlives spyc never writes into a closed pipe. [`crate::terminal`] hands
//! the real stderr back whenever spyc hands over the terminal.

use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use rustix::fs::OFlags;

/// The run's log, and the stderr spyc started with.
struct Redirect {
    path: PathBuf,
    log: OwnedFd,
    original: OwnedFd,
    /// The log's length when this run opened it.
    begun: u64,
}

static REDIRECT: OnceLock<Redirect> = OnceLock::new();

/// How long a finished run's log is kept.
const KEEP: Duration = Duration::from_hours(168);

/// Where the logs live: `<state_root>/stderr`, one `<pid>.log` per run.
/// `:upgrade` in place keeps the pid, so the new image appends to the old
/// one's log rather than emptying it.
fn dir() -> Option<PathBuf> {
    crate::state::state_root().map(|root| root.join("stderr"))
}

/// The variable `:upgrade` sets on the image it `exec`s in place, to that
/// image's pid, which the `exec` keeps. Not an argument: a build older than
/// this one exits on an argument it doesn't know, which would end the session
/// it was to take on, and ignores a variable.
pub const UPGRADED_IN_PLACE: &str = "SPYC_UPGRADED_IN_PLACE";

/// Whether this image is the one `:upgrade` `exec`'d in place: the variable
/// names its own pid. A program spyc starts inherits the variable under
/// another pid, so is none.
pub fn upgraded_in_place() -> bool {
    names_pid(
        std::env::var_os(UPGRADED_IN_PLACE).as_deref(),
        std::process::id(),
    )
}

fn names_pid(value: Option<&std::ffi::OsStr>, pid: u32) -> bool {
    value
        .and_then(std::ffi::OsStr::to_str)
        .and_then(|v| v.parse::<u32>().ok())
        == Some(pid)
}

/// Point fd 2 at this run's log. Its path; `None` when there is no state
/// directory or the log can't be opened, and stderr stays the terminal.
/// `upgraded`: this image is the one `:upgrade` `exec`'d in place
/// ([`upgraded_in_place`]), which writes on after the earlier image's lines;
/// any other start empties a log a run long gone left under the same pid.
pub fn start(upgraded: bool) -> Option<PathBuf> {
    start_in(&dir()?, upgraded).ok()
}

fn start_in(dir: &Path, upgraded: bool) -> io::Result<PathBuf> {
    if let Some(redirect) = REDIRECT.get() {
        return Ok(redirect.path.clone());
    }
    let (path, log) = open_log(dir, upgraded)?;
    let begun = rustix::fs::fstat(&log).map_or(0, |st| u64::try_from(st.st_size).unwrap_or(0));
    let original = io::stderr().as_fd().try_clone_to_owned()?;
    rustix::stdio::dup2_stderr(&log)?;
    Ok(REDIRECT
        .get_or_init(|| Redirect {
            path,
            log,
            original,
            begun,
        })
        .path
        .clone())
}

/// Open this run's log in `dir`, `<pid>.log`, emptied unless `upgraded`:
/// through [`crate::state::private`], so `0600` in a `0700` directory, never
/// through a link, and only a file of this user's.
fn open_log(dir: &Path, upgraded: bool) -> io::Result<(PathBuf, OwnedFd)> {
    let path = dir.join(format!("{}.log", std::process::id()));
    let fresh = if upgraded {
        OFlags::empty()
    } else {
        OFlags::TRUNC
    };
    let log = crate::state::private::open_file(&path, OFlags::APPEND | fresh)?;
    Ok((path, log.into()))
}

/// Where in the log at `path` this run began: the earlier image's lines
/// come before it after `:upgrade`. `None` for a file this run's stderr
/// isn't pointed at.
pub fn begun_at(path: &Path) -> Option<u64> {
    REDIRECT
        .get()
        .filter(|redirect| redirect.path == path)
        .map(|redirect| redirect.begun)
}

/// Hand fd 2 back to the stderr spyc started with, for a child taking the
/// terminal over, a panic's message, or what spyc prints as it quits.
pub fn release() {
    if let Some(redirect) = REDIRECT.get() {
        // Best-effort: a failed dup2 leaves stderr where it was, and there is
        // nowhere left to report it.
        let _ = rustix::stdio::dup2_stderr(&redirect.original);
    }
}

/// Point fd 2 back at the log once spyc has the terminal again.
pub fn reclaim() {
    if let Some(redirect) = REDIRECT.get() {
        let _ = rustix::stdio::dup2_stderr(&redirect.log);
    }
}

/// At a clean exit: hand stderr back and drop the log if nothing was written
/// to it. The path of one that holds something, for spyc to point at.
pub fn finish() -> Option<PathBuf> {
    let redirect = REDIRECT.get()?;
    release();
    kept(&redirect.path, &redirect.log)
}

/// Say `line` on standard error as spyc leaves. It is dropped once the
/// terminal has gone: `eprintln!` panics then, and a quit or a `^d` would end
/// as a crash (#2529).
pub fn say(line: impl std::fmt::Display) {
    use io::Write as _;
    let _ = writeln!(io::stderr(), "{line}");
}

/// Once the terminal is lost (#2243), for the rest of the run: fd 2 to this
/// run's log for good and fd 1 to `/dev/null`, fd 2 too with no log. A
/// closed terminal fails every write, and a print that fails panics, so
/// nothing spyc writes as it ends may reach it. The log is kept when
/// anything lands in it, and pruned as a crashed run's is.
pub fn without_terminal() {
    let null = rustix::fs::open(
        "/dev/null",
        OFlags::WRONLY | OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .ok();
    // Best-effort, as `release`: a failed dup2 leaves the descriptor as it was.
    if let Some(null) = &null {
        let _ = rustix::stdio::dup2_stdout(null);
    }
    let logged = REDIRECT
        .get()
        .is_some_and(|redirect| rustix::stdio::dup2_stderr(&redirect.log).is_ok());
    if !logged && let Some(null) = &null {
        let _ = rustix::stdio::dup2_stderr(null);
    }
}

/// `path`, unless the log open at `log` is empty, in which case it is
/// deleted, through its folder's handle (`crate::state::private::remove`).
fn kept(path: &Path, log: &OwnedFd) -> Option<PathBuf> {
    if rustix::fs::fstat(log).ok()?.st_size > 0 {
        return Some(path.to_path_buf());
    }
    let _ = crate::state::private::remove(path);
    None
}

/// A log in the log directory: its path, when it was last written, its size.
type Entry = (PathBuf, SystemTime, u64);

/// The logs in `entries` to delete: another run's, once that run has ended,
/// straight away when it is empty and after [`KEEP`] when it isn't, which
/// leaves a crashed run's last words there for a week.
fn stale(
    entries: &[Entry],
    own: u32,
    now: SystemTime,
    alive: impl Fn(u32) -> bool,
) -> Vec<PathBuf> {
    entries
        .iter()
        .filter(|(path, modified, len)| {
            let Some(pid) = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.parse::<u32>().ok())
            else {
                return false;
            };
            let old = now.duration_since(*modified).is_ok_and(|age| age > KEEP);
            pid != own && !alive(pid) && (*len == 0 || old)
        })
        .map(|(path, ..)| path.clone())
        .collect()
}

/// Delete the logs [`stale`] picks. Directory IO, so it runs on the log's
/// follower thread, never the loop. Listed and removed through the folder's
/// handle (`crate::state::private`), walked down from the root spyc's start
/// checked, so a link swapped in for the root since deletes nothing of
/// anyone's.
pub fn prune() {
    let Some(dir) = dir() else { return };
    let Ok(read) = crate::state::private::list(&dir) else {
        return;
    };
    let entries: Vec<Entry> = read
        .into_iter()
        .filter(|entry| entry.is_file() && entry.path.extension().is_some_and(|ext| ext == "log"))
        .map(|entry| (entry.path.clone(), entry.modified(), entry.len()))
        .collect();
    let own = std::process::id();
    for path in stale(&entries, own, SystemTime::now(), crate::running::runs) {
        let _ = crate::state::private::remove(&path);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;
    use crate::fork_lock::Fork;

    /// Only the image whose pid the variable names is the upgrade: a program
    /// spyc starts, which inherits it, has another.
    #[test]
    fn the_upgrade_is_the_image_whose_pid_the_variable_names() {
        let pid = |s: &str| Some(std::ffi::OsString::from(s));
        assert!(names_pid(pid("4242").as_deref(), 4242));
        assert!(!names_pid(pid("4242").as_deref(), 4243));
        assert!(!names_pid(pid("1").as_deref(), 4242));
        assert!(!names_pid(pid("").as_deref(), 4242));
        assert!(!names_pid(pid("x4242").as_deref(), 4242));
        assert!(!names_pid(None, 4242));
    }

    /// Set in the copy of the test binary [`what_spyc_and_its_children_print_lands_in_the_log`]
    /// runs, naming the directory its log goes in.
    const CHILD: &str = "SPYC_STDERR_CAPTURE_CHILD";

    /// fd 2 is the process's, so the redirect is tested in a copy of the test
    /// binary rather than in this one, whose stderr the harness reports through.
    #[test]
    fn what_spyc_and_its_children_print_lands_in_the_log() {
        if let Some(dir) = std::env::var_os(CHILD) {
            let path = start_in(Path::new(&dir), false).unwrap();
            eprintln!("spyc, captured");
            std::process::Command::new("/bin/sh")
                .args(["-c", "echo a child, captured >&2"])
                .fork_status()
                .unwrap();
            release();
            eprintln!("spyc, released");
            reclaim();
            eprintln!("spyc, reclaimed");
            assert_eq!(finish(), Some(path));
            eprintln!("spyc, finished");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "stderr_capture::tests::what_spyc_and_its_children_print_lands_in_the_log",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, dir.path())
            .fork_output()
            .unwrap();
        let terminal = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "the child failed: {terminal}");
        let logs: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(logs.len(), 1, "one log per run");
        let log = std::fs::read_to_string(logs[0].as_ref().unwrap().path()).unwrap();
        assert_eq!(
            log, "spyc, captured\na child, captured\nspyc, reclaimed\n",
            "the log holds what was written while captured, and nothing else"
        );
        for line in ["spyc, released", "spyc, finished"] {
            assert!(
                terminal.contains(line),
                "{line:?} missing from {terminal:?}"
            );
        }
        for line in ["captured", "reclaimed"] {
            assert!(
                !terminal.contains(line),
                "{line:?} leaked onto {terminal:?}"
            );
        }
    }

    /// Set in the copy of the test binary [`an_upgrade_in_place_keeps_the_earlier_images_log`]
    /// runs, naming the directory its log goes in.
    const UPGRADE_CHILD: &str = "SPYC_STDERR_UPGRADE_CHILD";

    /// `:upgrade` in place `exec`s the new spyc in the same process, so with
    /// the same pid: the new image's log must not wipe what the old one wrote
    /// there, a crash's last words among it.
    #[test]
    fn an_upgrade_in_place_keeps_the_earlier_images_log() {
        use std::os::unix::process::CommandExt;
        let me = "stderr_capture::tests::an_upgrade_in_place_keeps_the_earlier_images_log";
        let args = [
            "--exact",
            me,
            "--nocapture",
            "--test-threads=1",
            "--include-ignored",
        ];
        if let Some(dir) = std::env::var_os(UPGRADE_CHILD) {
            start_in(Path::new(&dir), upgraded_in_place()).unwrap();
            if upgraded_in_place() {
                eprintln!("the new image");
                release();
                return;
            }
            eprintln!("the old image");
            let err = std::process::Command::new(std::env::current_exe().unwrap())
                .args(args)
                .env(UPGRADED_IN_PLACE, std::process::id().to_string())
                .exec();
            panic!("exec: {err}");
        }
        let dir = tempfile::tempdir().unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(args)
            .env(UPGRADE_CHILD, dir.path())
            .fork_output()
            .unwrap();
        assert!(
            out.status.success(),
            "the child failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let logs: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(logs.len(), 1, "one log for the one process");
        let log = std::fs::read_to_string(logs[0].as_ref().unwrap().path()).unwrap();
        assert_eq!(log, "the old image\nthe new image\n");
    }

    /// Set in the copy of the test binary [`a_fresh_start_never_writes_after_a_stale_log`]
    /// runs, naming the directory its log goes in.
    const STALE_CHILD: &str = "SPYC_STDERR_STALE_CHILD";

    /// A fresh spyc given the pid of a run whose log is still kept (logs stay
    /// a week) starts the log anew: none of that run's lines read as this
    /// one's.
    #[test]
    fn a_fresh_start_never_writes_after_a_stale_log() {
        let me = "stderr_capture::tests::a_fresh_start_never_writes_after_a_stale_log";
        if let Some(dir) = std::env::var_os(STALE_CHILD) {
            let dir = Path::new(&dir);
            std::fs::write(
                dir.join(format!("{}.log", std::process::id())),
                "a run long gone\n",
            )
            .unwrap();
            start_in(dir, false).unwrap();
            eprintln!("this run");
            release();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                me,
                "--nocapture",
                "--test-threads=1",
                "--include-ignored",
            ])
            .env(STALE_CHILD, dir.path())
            .fork_output()
            .unwrap();
        assert!(
            out.status.success(),
            "the child failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let logs: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        let log = std::fs::read_to_string(logs[0].as_ref().unwrap().path()).unwrap();
        assert_eq!(log, "this run\n");
    }

    /// A link put where the logs' directory goes takes no log: nothing is
    /// written through it.
    #[test]
    fn a_link_in_place_of_the_logs_directory_takes_no_log() {
        let tmp = tempfile::tempdir().unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let dir = tmp.path().join("stderr");
        std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
        assert!(
            open_log(&dir, false).is_err(),
            "a log was opened through a link"
        );
        assert_eq!(
            std::fs::read_dir(&elsewhere).unwrap().count(),
            0,
            "a log was written there"
        );
    }

    /// A log planted as a link is never written through.
    #[test]
    fn a_log_planted_as_a_link_is_never_written_through() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("stderr");
        std::fs::create_dir(&dir).unwrap();
        let target = tmp.path().join("target");
        std::fs::write(&target, "kept\n").unwrap();
        let log = dir.join(format!("{}.log", std::process::id()));
        std::os::unix::fs::symlink(&target, &log).unwrap();
        assert!(
            open_log(&dir, false).is_err(),
            "a log was opened through a link"
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "kept\n");
    }

    #[test]
    fn an_empty_log_is_deleted_and_a_written_one_kept() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("1.log");
        std::fs::write(&empty, "").unwrap();
        let log = |p: &Path| OwnedFd::from(std::fs::File::open(p).unwrap());
        assert_eq!(kept(&empty, &log(&empty)), None);
        assert!(!empty.exists());

        let written = dir.path().join("2.log");
        std::fs::write(&written, "boom\n").unwrap();
        assert_eq!(kept(&written, &log(&written)), Some(written.clone()));
        assert!(written.exists());
    }

    #[test]
    fn only_an_ended_runs_log_is_pruned_and_a_written_one_only_after_a_week() {
        let now = SystemTime::now();
        let fresh = now - Duration::from_secs(60);
        let old = now - KEEP - Duration::from_secs(60);
        let entries: Vec<Entry> = vec![
            ("/s/10.log".into(), fresh, 0),
            ("/s/11.log".into(), fresh, 5),
            ("/s/12.log".into(), old, 5),
            ("/s/13.log".into(), old, 5),
            ("/s/14.log".into(), old, 0),
            ("/s/notes.log".into(), old, 0),
        ];
        // 13 is still running; 14 is this run.
        let picked = stale(&entries, 14, now, |pid| pid == 13);
        assert_eq!(
            picked,
            vec![PathBuf::from("/s/10.log"), PathBuf::from("/s/12.log")]
        );
    }

    /// Set in the copy of the test binary [`what_cant_be_said_ends_nothing`]
    /// runs, naming a directory of its own.
    const UNSAID_CHILD: &str = "SPYC_STDERR_UNSAID_CHILD";

    /// #1612: spyc's log on a full disk, here a pipe nothing reads, fails each
    /// write, and what says something there goes on: it may owe a tab or the
    /// loop an answer.
    #[test]
    fn what_cant_be_said_ends_nothing() {
        use std::os::unix::fs::PermissionsExt as _;
        let me = "stderr_capture::tests::what_cant_be_said_ends_nothing";
        if let Some(dir) = std::env::var_os(UNSAID_CHILD) {
            let dir = PathBuf::from(dir);
            let open = |name: &str| {
                let at = dir.join(name);
                std::fs::create_dir(&at).unwrap();
                std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
                at
            };
            let (closed, refused) = (open("closed"), open("refused"));
            let (reader, writer) = io::pipe().unwrap();
            drop(reader);
            rustix::stdio::dup2_stderr(&writer).unwrap();
            assert!(
                writeln!(io::stderr(), "a line").is_err(),
                "premise: a write to standard error fails"
            );
            let sayers: [(&str, &dyn Fn()); 3] = [
                ("a directory closed to others", &|| {
                    crate::state::private::make_dir(&closed).unwrap();
                }),
                ("a socket refused", &|| {
                    assert!(crate::mcp::reach(&refused.join("sock")).is_err());
                }),
                ("a saved start misread", &|| {
                    let read = |text| serde_json::from_str::<crate::proc_group::Exact>(text);
                    assert!(read(r#"{"boot_id":5}"#).unwrap().is_unread());
                }),
            ];
            let ended: Vec<_> = sayers
                .iter()
                .filter(|(_, say)| {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(say)).is_err()
                })
                .map(|(what, _)| *what)
                .collect();
            std::fs::write(dir.join("ended"), ended.join(", ")).unwrap();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                me,
                "--nocapture",
                "--test-threads=1",
                "--include-ignored",
            ])
            .env(UNSAID_CHILD, dir.path())
            .fork_output()
            .unwrap();
        let ended = std::fs::read_to_string(dir.path().join("ended"));
        assert_eq!(ended.expect("the copy ran"), "", "ended by what it said");
    }
}
