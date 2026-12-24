//! The jar's lock (R32b in `docs/JAR_PROTOCOL.md`): an `fcntl` lock on
//! a file beside the socket, held for as long as the jar lives.
//!
//! A client reads it to tell a jar that is only busy (parked, stopped, its
//! backlog full) from one that is gone, without connecting: macOS refuses a
//! connection to a full backlog as it does one to a socket nothing listens
//! on.
//!
//! An `fcntl` lock belongs to the process, not to a descriptor's copies: a
//! child never holds it, whatever descriptors it inherits, and the process
//! keeps it across `exec` while the descriptor stays open. So the upgrade
//! lets the descriptor cross (it is close-on-exec until then) and the new
//! image holds the lock without knowing which descriptor it is. A `flock`
//! lock would cross as well, but a validator or holder that inherited it
//! would keep it after the jar was gone.

use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use rustix::fs::FlockOperation;
use rustix::io::Errno;

/// How often a jar tries again for its lock while an old reader holds it.
const LOCK_RETRY: Duration = Duration::from_millis(10);

/// The lock file of the jar at `socket`: its path with `.lock` added.
pub fn path(socket: &Path) -> PathBuf {
    let mut p = socket.as_os_str().to_owned();
    p.push(".lock");
    p.into()
}

/// What a jar's lock says about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockState {
    /// A jar holds it: alive, however busy.
    Held,
    /// Nothing holds it: the jar is gone.
    Free,
    /// No lock file, or nothing at its path that can be read as one (a
    /// link, a FIFO, anything but a regular file of this user's): nothing
    /// can be concluded.
    Unknown,
}

/// Read the lock of the jar at `socket`, taking it without waiting and
/// letting go at once; a jar starting meanwhile waits for that, however long
/// this process is stopped in between.
///
/// Never from a jar's own process: closing any descriptor of the file lets
/// go of the process's lock on it.
///
/// Only a regular file of this user's is read, opened without following a
/// link or waiting (#2126): a caller may be spyc's loop, and a FIFO with no
/// writer at the path would hold it in its open.
pub fn state(socket: &Path) -> LockState {
    state_for(socket, rustix::process::getuid().as_raw())
}

/// [`state`], reading only a lock file of `user`'s.
fn state_for(socket: &Path, user: u32) -> LockState {
    let file = match open_lock(socket, user) {
        Opened::Lock(file) => file,
        Opened::Missing | Opened::Unreadable => return LockState::Unknown,
    };
    match rustix::fs::fcntl_lock(&file, FlockOperation::NonBlockingLockShared) {
        Ok(()) => LockState::Free,
        Err(Errno::AGAIN | Errno::ACCESS) => LockState::Held,
        Err(_) => LockState::Unknown,
    }
}

/// What [`open_lock`] found at a jar's lock path.
enum Opened {
    /// A regular file of the user's, open to read.
    Lock(OwnedFd),
    /// Nothing at the path.
    Missing,
    /// Something else, or something that couldn't be opened or examined: a
    /// link, a FIFO, a directory, another user's file.
    Unreadable,
}

/// Open the lock file of the jar at `socket` to read, without following a
/// link or waiting, when it is a regular file of `user`'s.
///
/// Never from a jar's own process: closing the descriptor lets go of that
/// process's lock on the file.
fn open_lock(socket: &Path, user: u32) -> Opened {
    use rustix::fs::{Mode, OFlags};
    let file = match rustix::fs::open(
        path(socket),
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(file) => file,
        Err(Errno::NOENT) => return Opened::Missing,
        Err(_) => return Opened::Unreadable,
    };
    if is_lock_file(&file, user) {
        Opened::Lock(file)
    } else {
        Opened::Unreadable
    }
}

/// Whether `file` can be a jar's lock file: a regular file of `user`'s.
fn is_lock_file(file: impl AsFd, user: u32) -> bool {
    use rustix::fs::FileType;
    rustix::fs::fstat(file).is_ok_and(|st| {
        FileType::from_raw_mode(st.st_mode) == FileType::RegularFile && st.st_uid == user
    })
}

/// Who holds a jar's lock, as the kernel says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    /// No lock file: no jar has taken its lock there.
    Missing,
    /// The file is there and nothing holds it.
    Free,
    /// The process with this pid holds it.
    Held(u32),
    /// Who holds it can't be read, or what is at its path is no lock file
    /// of this user's: a link, a FIFO, a directory, another user's file.
    Unreadable,
}

/// Who holds the lock of the jar at `socket`, as `F_GETLK` names it.
///
/// `F_GETLK` names the holder without taking the lock, so a jar starting
/// meanwhile isn't held up. It asks as a reader would (`F_RDLCK`), so only
/// a jar's exclusive lock is named: a reader's (`state`'s, for its moment)
/// holds no jar. The file is opened as [`state`] opens it: without following
/// a link or waiting, since an open of a FIFO there to read would wait for a
/// writer. A link at the lock path, or anything there but a regular file of
/// this user's (another user's file included), reads `Unreadable`.
///
/// Never call it from a jar's own process: closing any descriptor of the
/// file lets go of the process's lock on it.
pub fn holder(socket: &Path) -> Holder {
    holder_for(socket, rustix::process::getuid().as_raw())
}

/// [`holder`], reading only a lock file of `user`'s.
fn holder_for(socket: &Path, user: u32) -> Holder {
    let file = match open_lock(socket, user) {
        Opened::Lock(file) => file,
        Opened::Missing => return Holder::Missing,
        Opened::Unreadable => return Holder::Unreadable,
    };
    match exclusive_holder(&file) {
        Ok(None) => Holder::Free,
        Ok(Some(pid)) => u32::try_from(pid)
            .ok()
            .filter(|pid| *pid != 0)
            .map_or(Holder::Unreadable, Holder::Held),
        Err(_) => Holder::Unreadable,
    }
}

/// The pid `F_GETLK` names for an exclusive lock another process holds on
/// `file`, as a jar holds its own; `None` when there is none. It asks as a
/// reader would (`F_RDLCK`), which a reader's shared lock doesn't stop, so a
/// reader is never named. The pid can be one that names no process here (0),
/// the holder's when it is outside this process's pid namespace.
fn exclusive_holder(file: impl AsFd) -> nix::Result<Option<nix::libc::pid_t>> {
    use nix::fcntl::{FcntlArg, fcntl};
    use nix::libc;
    let mut asked = libc::flock {
        l_type: libc::F_RDLCK as libc::c_short,
        l_whence: libc::SEEK_SET as libc::c_short,
        l_start: 0,
        l_len: 0,
        l_pid: 0,
    };
    fcntl(file, FcntlArg::F_GETLK(&mut asked))?;
    let held = asked.l_type != libc::F_UNLCK as libc::c_short;
    Ok(held.then_some(asked.l_pid))
}

/// The lock this process took, when it took one. A jar that crossed an
/// upgrade's `exec` holds its lock through a descriptor it can't name, and
/// has `None` here until it makes the file again.
static HELD: Mutex<Option<File>> = Mutex::new(None);

/// How long a jar starting waits for a jar that holds its lock to go, as one
/// that is ending does in a moment.
const ENDING_GRACE: Duration = Duration::from_secs(1);

/// Open the lock file at `at` to take its lock, making it when nothing is
/// there: never through a link, which fails the open even when it leads
/// nowhere, and only a regular file of `user`'s, as [`open_lock`] reads one
/// (#2140).
fn open_to_take(at: &Path, user: u32) -> anyhow::Result<File> {
    use nix::libc;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(at)
        .with_context(|| format!("open {}", at.display()))?;
    if !is_lock_file(&file, user) {
        bail!("{} is not a lock file of this user's", at.display());
    }
    Ok(file)
}

/// Take the lock of the jar about to bind `socket`, or fail when another
/// jar holds it, or when what is at the lock's path is no lock file of this
/// user's. A client reading the lock holds it shared for a moment, and
/// for as long as it is stopped in that moment: it is waited out, however
/// long, since only an exclusive lock is a jar's (#1913). The spyc that
/// started this jar says it is slow, and ends it when no longer wanted.
pub(crate) fn take(socket: &Path) -> anyhow::Result<()> {
    let at = path(socket);
    let file = open_to_take(&at, rustix::process::getuid().as_raw())?;
    // Since when a jar has been seen to hold it, at every look.
    let mut jar_since: Option<Instant> = None;
    loop {
        match rustix::fs::fcntl_lock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => break,
            Err(Errno::AGAIN | Errno::ACCESS) => {}
            Err(e) => return Err(e).with_context(|| format!("lock {}", at.display())),
        }
        let jar =
            exclusive_holder(&file).with_context(|| format!("read who holds {}", at.display()))?;
        if jar.is_none() {
            jar_since = None;
        } else if jar_since.get_or_insert_with(Instant::now).elapsed() >= ENDING_GRACE {
            bail!("a jar already runs at {}", socket.display());
        }
        std::thread::sleep(LOCK_RETRY);
    }
    *HELD.lock().unwrap_or_else(PoisonError::into_inner) = Some(file);
    Ok(())
}

/// Whether this process holds a jar's lock, taken by [`take`] or made
/// again: only then is the record beside its socket this process's to write.
pub(crate) fn taken() -> bool {
    HELD.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some()
}

/// Make and take the lock again when its file has gone, as a cleaner of
/// `$TMPDIR` may delete it; the copy that was deleted is let go. Says
/// whether a file is at the lock's path once it has tried.
pub(crate) fn keep(socket: &Path) -> bool {
    path(socket).symlink_metadata().is_ok() || remake(socket).is_ok()
}

/// Make the lock file again, locked before it appears at its path (review
/// finding A10): made and locked under a name of its own, then linked into
/// place, since the lock belongs to the file and not to its name. A client
/// meanwhile finds no file, which says nothing, never an unlocked one, which
/// says the jar is gone. A file put there meanwhile is left alone.
// SPYC-TRAP(jar-lock-remade-locked): the file is locked before it has the
// lock's name; made there first, a client could read a live jar as gone.
fn remake(socket: &Path) -> anyhow::Result<()> {
    let at = path(socket);
    let mut fresh = at.as_os_str().to_owned();
    fresh.push(format!(".{}", std::process::id()));
    let fresh = PathBuf::from(fresh);
    let _ = std::fs::remove_file(&fresh);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&fresh)
        .with_context(|| format!("open {}", fresh.display()))?;
    let placed = rustix::fs::fcntl_lock(&file, FlockOperation::NonBlockingLockExclusive)
        .with_context(|| format!("lock {}", fresh.display()))
        .and_then(|()| {
            std::fs::hard_link(&fresh, &at).with_context(|| format!("link {}", at.display()))
        });
    let _ = std::fs::remove_file(&fresh);
    placed?;
    crate::pause::at("lock-remade");
    *HELD.lock().unwrap_or_else(PoisonError::into_inner) = Some(file);
    Ok(())
}

/// Let the lock's descriptor cross the `exec` that follows, or stop it from
/// crossing one again when that `exec` failed. A descriptor that crossed an
/// earlier `exec` and isn't named here crosses every one.
///
/// So after an upgrade the lock's descriptor isn't close-on-exec, and every
/// validator and holder the new image starts inherits it (review finding A7).
/// The new image leaves it so: it doesn't know the descriptor's number, and
/// a descriptor can be made from a number only with `unsafe`, which the jar
/// forbids. It costs a child one descriptor and nothing else: an `fcntl`
/// lock is the jar process's and no child's, and a child closing its copy
/// doesn't let go of it. The jar makes the file again only once it is gone,
/// and then holds that descriptor here, close-on-exec.
pub(crate) fn cross_exec(cross: bool) {
    use rustix::io::FdFlags;
    if let Some(file) = HELD.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        let flags = if cross {
            FdFlags::empty()
        } else {
            FdFlags::CLOEXEC
        };
        let _ = rustix::io::fcntl_setfd(file, flags);
    }
}

/// Set the times of the jar's socket and lock file to now. Neither is
/// written once made, and a cleaner removes what has gone untouched for days
/// (macOS's `dirhelper` in `$TMPDIR`, three days; `systemd-tmpfiles` in
/// `/tmp`, ten): gone together, they would let a spyc start the program
/// again beside this jar before its next check put them back (R2-1). A link
/// at either path is not followed.
// SPYC-TRAP(jar-files-stay-fresh): each socket check sets both files' times;
// a cleaner that found them old would remove both, and the tab's program
// could be started twice.
pub(crate) fn freshen(socket: &Path) {
    use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, UTIME_NOW};
    let now = Timespec {
        tv_sec: 0,
        tv_nsec: UTIME_NOW,
    };
    let times = Timestamps {
        last_access: now,
        last_modification: now,
    };
    for path in [socket.to_path_buf(), path(socket)] {
        let _ = rustix::fs::utimensat(CWD, &path, &times, AtFlags::SYMLINK_NOFOLLOW);
    }
}

/// Remove the lock file of a jar that is ending.
pub(crate) fn forget(socket: &Path) {
    let _ = std::fs::remove_file(path(socket));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of the test's own, removed when it's dropped.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new(name: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!("jar-lock-{name}-{nanos}"));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// The socket of a jar named `name` here.
        fn socket(&self, name: &str) -> PathBuf {
            self.0.join(format!("{name}.sock"))
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn mkfifo(at: &Path) {
        let made = std::process::Command::new("mkfifo")
            .arg(at)
            .status()
            .unwrap();
        assert!(made.success(), "mkfifo {}", at.display());
    }

    /// #2126: a FIFO at a jar's lock path is no lock, whoever has it open.
    /// Here the test holds it open to read and write, so no open of it waits.
    #[test]
    fn a_fifo_at_the_lock_path_says_nothing() {
        let tmp = Tmp::new("fifo");
        let socket = tmp.socket("jar");
        mkfifo(&path(&socket));
        let _writer = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path(&socket))
            .unwrap();
        assert_eq!(
            state(&socket),
            LockState::Unknown,
            "a FIFO at the lock's path was read as a lock"
        );
    }

    /// #2126: a FIFO with no writer at a jar's lock path doesn't hold the
    /// caller, which may be spyc's loop: `state` answers, and says nothing.
    /// An open that waits for a writer never answers, so only the hang guard
    /// can tell it from a slow one.
    #[test]
    fn a_fifo_with_no_writer_at_the_lock_path_never_holds_the_caller() {
        let tmp = Tmp::new("fifo-alone");
        let socket = tmp.socket("jar");
        mkfifo(&path(&socket));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(state(&socket));
        });
        let mut answer = None;
        crate::patience::until(
            "lock::state to answer for a FIFO with no writer at the lock's path",
            Duration::from_millis(20),
            || {
                match rx.try_recv() {
                    Ok(said) => answer = Some(said),
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        panic!("lock::state panicked on a FIFO at the lock's path")
                    }
                }
                answer.is_some()
            },
        );
        assert_eq!(
            answer,
            Some(LockState::Unknown),
            "a FIFO at the lock's path was read as a lock"
        );
    }

    /// #2126: a link at a jar's lock path isn't followed, even to a lock
    /// file that could be read.
    #[test]
    fn a_link_at_the_lock_path_is_not_followed() {
        let tmp = Tmp::new("link");
        let real = tmp.socket("real");
        std::fs::write(path(&real), b"").unwrap();
        assert_eq!(
            state(&real),
            LockState::Free,
            "premise: the file the link leads to is a free lock"
        );
        let socket = tmp.socket("jar");
        std::os::unix::fs::symlink(path(&real), path(&socket)).unwrap();
        assert_eq!(
            state(&socket),
            LockState::Unknown,
            "a link at the lock's path was followed"
        );
    }

    /// #2126: a lock file of another user's says nothing of this user's jar.
    /// The file is this test's, read as if by the next user up.
    #[test]
    fn a_lock_file_of_another_users_says_nothing() {
        let tmp = Tmp::new("theirs");
        let socket = tmp.socket("jar");
        std::fs::write(path(&socket), b"").unwrap();
        let me = rustix::process::getuid().as_raw();
        assert_eq!(
            state_for(&socket, me),
            LockState::Free,
            "premise: read by its owner, it is a free lock"
        );
        assert_eq!(
            state_for(&socket, me.wrapping_add(1)),
            LockState::Unknown,
            "another user's file at the lock's path was read as a lock"
        );
    }

    /// The test below, by its name, for the holder tests to run in a process
    /// of its own; and what tells it the lock file to hold.
    const LOCK_HOLDER: &str = "lock::tests::a_lock_holder_in_a_process_of_its_own";
    const HOLD: &str = "SPYC_JAR_TEST_HOLD_LOCK";
    /// Set for a holder that only reads the lock, as a client does.
    const HOLD_READING: &str = "SPYC_JAR_TEST_HOLD_LOCK_READING";

    /// Run by [`Holding`] in a process of its own: holds the exclusive lock
    /// on the file `HOLD` names, as a jar does, or with `HOLD_READING` a
    /// reader's shared one, until its input ends.
    #[test]
    #[ignore = "run by the holder tests, in a process of its own"]
    fn a_lock_holder_in_a_process_of_its_own() {
        use std::io::Read as _;
        let Some(at) = std::env::var_os(HOLD).map(PathBuf::from) else {
            return;
        };
        let file = OpenOptions::new().read(true).write(true).open(&at).unwrap();
        let kind = if std::env::var_os(HOLD_READING).is_some() {
            FlockOperation::LockShared
        } else {
            FlockOperation::LockExclusive
        };
        rustix::fs::fcntl_lock(&file, kind).unwrap();
        std::fs::write(ready(&at), b"").unwrap();
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
    }

    fn ready(at: &Path) -> PathBuf {
        let mut ready = at.as_os_str().to_owned();
        ready.push(".ready");
        ready.into()
    }

    /// Another process holding the lock of the jar at a socket, its file made
    /// there, as a jar holds it; it lets go and is reaped when dropped.
    struct Holding(std::process::Child);

    impl Holding {
        fn at(socket: &Path) -> Self {
            Self::start(socket, false)
        }

        /// A process reading the lock, as [`state`] does for its moment, and
        /// keeping its shared lock until it's dropped, as one stopped in that
        /// moment does.
        fn reading(socket: &Path) -> Self {
            Self::start(socket, true)
        }

        fn start(socket: &Path, reading: bool) -> Self {
            let at = path(socket);
            std::fs::write(&at, b"").unwrap();
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .envs(reading.then_some((HOLD_READING, "1")))
                .args([
                    LOCK_HOLDER,
                    "--exact",
                    "--ignored",
                    "--test-threads=1",
                    "-q",
                ])
                .env(HOLD, &at)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let mut holding = Self(child);
            crate::patience::until(
                "the holder to take the lock",
                Duration::from_millis(20),
                || {
                    let ended = holding.0.try_wait().unwrap();
                    assert!(ended.is_none(), "the holder ended first: {ended:?}");
                    ready(&at).exists()
                },
            );
            holding
        }

        fn pid(&self) -> u32 {
            self.0.id()
        }
    }

    impl Drop for Holding {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let _ = self.0.wait();
        }
    }

    /// #1742: `holder` opens a lock file as `state` does, so a link at the
    /// lock path is no lock, even to a file a jar holds: it reads
    /// `Unreadable`, never that jar's pid.
    #[test]
    fn a_link_at_the_lock_path_to_a_held_lock_reads_unreadable() {
        let tmp = Tmp::new("held-link");
        let real = tmp.socket("real");
        let jar = Holding::at(&real);
        assert_eq!(
            holder(&real),
            Holder::Held(jar.pid()),
            "premise: the file the link leads to is held"
        );
        let socket = tmp.socket("jar");
        std::os::unix::fs::symlink(path(&real), path(&socket)).unwrap();
        assert_eq!(
            holder(&socket),
            Holder::Unreadable,
            "a link at the lock's path was followed to its holder"
        );
    }

    /// #1742: a held lock file of another user's says nothing of this user's
    /// jar: `Unreadable`, never held or free. The file is this test's, read
    /// as if by the next user up.
    #[test]
    fn a_held_lock_file_of_another_users_reads_unreadable() {
        let tmp = Tmp::new("held-theirs");
        let socket = tmp.socket("jar");
        let jar = Holding::at(&socket);
        let me = rustix::process::getuid().as_raw();
        assert_eq!(
            holder_for(&socket, me),
            Holder::Held(jar.pid()),
            "premise: read by its owner, it is held"
        );
        assert_eq!(
            holder_for(&socket, me.wrapping_add(1)),
            Holder::Unreadable,
            "another user's held file at the lock's path was read as a lock"
        );
    }

    /// #2140: a jar doesn't take its lock through a link at its path: it
    /// refuses to start, and makes nothing where a dangling link leads.
    #[test]
    fn take_refuses_a_link_at_the_lock_path_and_makes_nothing_at_its_target() {
        let tmp = Tmp::new("take-link");
        let socket = tmp.socket("jar");
        let target = tmp.0.join("elsewhere");
        std::os::unix::fs::symlink(&target, path(&socket)).unwrap();
        let took = take(&socket);
        assert!(
            target.symlink_metadata().is_err(),
            "a file was made where the link at the lock's path leads"
        );
        let refused = took.expect_err("the lock was taken through a link");
        let said = format!("{refused:#}");
        assert!(
            said.contains(&path(&socket).display().to_string()),
            "the refusal names no path: {said}"
        );
    }

    /// #2140: a FIFO at the lock's path is no lock file to take, and a jar
    /// starting there refuses without waiting for the FIFO's other end. An
    /// open that waits never answers, so only the hang guard can tell it from
    /// a slow one.
    #[test]
    fn take_refuses_a_fifo_at_the_lock_path_without_waiting() {
        let tmp = Tmp::new("take-fifo");
        let socket = tmp.socket("jar");
        mkfifo(&path(&socket));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(take(&socket).map_err(|e| format!("{e:#}")));
        });
        let mut answer = None;
        crate::patience::until(
            "lock::take to answer for a FIFO at the lock's path",
            Duration::from_millis(20),
            || {
                match rx.try_recv() {
                    Ok(took) => answer = Some(took),
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        panic!("lock::take panicked on a FIFO at the lock's path")
                    }
                }
                answer.is_some()
            },
        );
        let said = answer
            .expect("an answer")
            .expect_err("a FIFO was taken as a jar's lock file");
        assert!(
            said.contains("is not a lock file of this user's"),
            "the refusal doesn't say what is at the path: {said}"
        );
    }

    /// #2140: a jar takes no lock file of another user's. The file is this
    /// test's, opened as if by the next user up; opened by its owner, it is
    /// the lock file, as is one made where nothing was.
    #[test]
    fn a_lock_file_of_another_users_is_not_opened_to_take() {
        let tmp = Tmp::new("take-theirs");
        let at = path(&tmp.socket("jar"));
        let me = rustix::process::getuid().as_raw();
        for there in ["nothing", "the file made before"] {
            assert!(
                open_to_take(&at, me).is_ok(),
                "premise: its owner's to take, {there} at the path"
            );
        }
        let refused = open_to_take(&at, me.wrapping_add(1))
            .expect_err("another user's file was opened as the jar's lock file");
        assert!(
            refused
                .to_string()
                .contains("is not a lock file of this user's"),
            "the refusal doesn't say what is at the path: {refused:#}"
        );
    }

    /// #2126: a directory at a jar's lock path is no lock.
    #[test]
    fn a_directory_at_the_lock_path_says_nothing() {
        let tmp = Tmp::new("dir");
        let socket = tmp.socket("jar");
        std::fs::create_dir(path(&socket)).unwrap();
        assert_eq!(
            state(&socket),
            LockState::Unknown,
            "a directory at the lock's path was read as a lock"
        );
    }

    /// #1913: a client holding its reader's lock, as one stopped while it
    /// reads does, is no jar: a jar starting there waits for it to let go,
    /// however long, and then takes its lock.
    #[test]
    fn a_reader_of_the_lock_is_waited_out_never_taken_for_a_jar() {
        use std::sync::mpsc::TryRecvError;
        let tmp = Tmp::new("take-read");
        let socket = tmp.socket("jar");
        let reader = Holding::reading(&socket);
        assert_eq!(
            holder(&socket),
            Holder::Free,
            "premise: only a reader holds the lock, no jar"
        );
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(take(&socket).map_err(|e| format!("{e:#}")));
        });
        // A hold, not a verdict: a sleep lasts at least this long, so the
        // reader has kept its lock well past a second however loaded the
        // machine.
        std::thread::sleep(Duration::from_secs(3));
        let early = rx.try_recv();
        assert!(
            matches!(early, Err(TryRecvError::Empty)),
            "the start didn't wait for a reader of its lock: {early:?}"
        );
        drop(reader);
        let mut took = None;
        crate::patience::until(
            "the start to take the lock its reader let go of",
            Duration::from_millis(20),
            || {
                took = rx.try_recv().ok();
                took.is_some()
            },
        );
        assert_eq!(took, Some(Ok(())), "the lock, its reader gone");
    }

    /// The other half of #1913: a jar's exclusive lock is still a jar's, and
    /// one starting beside it is refused while it runs.
    #[test]
    fn a_jars_lock_still_refuses_a_second_jar() {
        let tmp = Tmp::new("take-held");
        let socket = tmp.socket("jar");
        let jar = Holding::at(&socket);
        let refused = take(&socket).expect_err("a second jar took a running jar's lock");
        assert_eq!(
            refused.to_string(),
            format!("a jar already runs at {}", socket.display())
        );
        drop(jar);
    }
}
