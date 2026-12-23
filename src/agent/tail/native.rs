//! macOS vnode notifications for exactly one session file and its parent, or
//! for a set of paths its reader changes as it learns what to follow
//! ([`SetWatch`]). Descriptor watches register synchronously and do not depend
//! on the FSEvents service.
//!
//! A follower is stopped by an event of its own queue's ([`ring`]), not by a
//! socket: macOS makes a socket close-on-exec only a moment after making it,
//! so a program another thread starts in that moment would keep it (#2397).
//! No child inherits a kqueue.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::SyncSender,
};

pub(super) struct NativeWatch {
    queue: Arc<OwnedFd>,
    failed: Arc<AtomicBool>,
}

impl NativeWatch {
    pub(super) fn start(parent: &Path, path: PathBuf, signal: SyncSender<()>) -> io::Result<Self> {
        let queue = Arc::new(new_queue()?);
        let parent = event_file(parent)?;
        register(
            &queue,
            parent.as_raw_fd(),
            libc::EVFILT_VNODE,
            vnode_flags(),
        )?;
        let file = arm_file(&queue, &path)?;
        let failed = Arc::new(AtomicBool::new(false));
        let worker_queue = queue.clone();
        let worker_failed = failed.clone();
        std::thread::spawn(move || run(&worker_queue, parent, file, path, signal, worker_failed));
        Ok(Self { queue, failed })
    }

    pub(super) fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }
}

impl Drop for NativeWatch {
    fn drop(&mut self) {
        // Teardown never joins a filesystem thread on the UI loop.
        ring(&self.queue);
    }
}

/// Vnode notifications for a set of files and directories: one queue, a thread
/// that wakes the reader on any change to any of them, and the descriptors
/// [`Self::set`] arms. A directory's own vnode changes when an entry is added
/// or removed, not when a file in it grows, so each file followed is armed
/// itself.
pub(super) struct SetWatch {
    queue: Arc<OwnedFd>,
    failed: Arc<AtomicBool>,
    armed: HashMap<PathBuf, File>,
}

impl SetWatch {
    pub(super) fn start(signal: SyncSender<()>) -> io::Result<Self> {
        let queue = Arc::new(new_queue()?);
        let failed = Arc::new(AtomicBool::new(false));
        let worker_queue = queue.clone();
        let worker_failed = failed.clone();
        std::thread::spawn(move || run_set(&worker_queue, &signal, &worker_failed));
        Ok(Self {
            queue,
            failed,
            armed: HashMap::new(),
        })
    }

    pub(super) fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    /// Watch `paths` from now on: arm each that exists and isn't armed, re-arm
    /// one replaced since, and drop the rest; closing a descriptor takes it off
    /// the queue. Whether it armed any, whose changes before now only a fresh
    /// read sees.
    pub(super) fn set(&mut self, paths: &[PathBuf]) -> bool {
        self.armed
            .retain(|path, file| paths.contains(path) && same_inode(path, file));
        let mut armed = false;
        for path in paths {
            if self.armed.contains_key(path) {
                continue;
            }
            let Ok(file) = event_file(path) else {
                continue;
            };
            if register(
                &self.queue,
                file.as_raw_fd(),
                libc::EVFILT_VNODE,
                vnode_flags(),
            )
            .is_ok()
            {
                self.armed.insert(path.clone(), file);
                armed = true;
            }
        }
        armed
    }
}

impl Drop for SetWatch {
    fn drop(&mut self) {
        // Teardown never joins a filesystem thread.
        ring(&self.queue);
    }
}

/// Whether `file` is still what `path` names.
fn same_inode(path: &Path, file: &File) -> bool {
    match (std::fs::symlink_metadata(path), file.metadata()) {
        (Ok(now), Ok(armed)) => now.dev() == armed.dev() && now.ino() == armed.ino(),
        _ => false,
    }
}

/// A queue, with the event [`ring`] stops its thread by armed on it.
fn new_queue() -> io::Result<OwnedFd> {
    // SAFETY: kqueue returns a new descriptor owned solely by its caller.
    let raw = unsafe { libc::kqueue() };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful kqueue returned a valid, uniquely owned descriptor.
    let queue = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: the descriptor is valid; F_SETFD changes only its inheritance flag.
    if unsafe { libc::fcntl(raw, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    register(&queue, STOP, libc::EVFILT_USER, 0)?;
    Ok(queue)
}

/// The one user event of a queue. Its filter tells it from a descriptor of
/// the same number.
const STOP: RawFd = 0;

/// Have the thread waiting on `queue` return, now or when it next waits.
fn ring(queue: &OwnedFd) {
    let _ = change(queue, STOP, libc::EVFILT_USER, 0, libc::NOTE_TRIGGER);
}

const fn rung(event: &libc::kevent) -> bool {
    event.filter == libc::EVFILT_USER
}

/// Wake the reader on any change to anything armed, until [`ring`].
fn run_set(queue: &OwnedFd, signal: &SyncSender<()>, failed: &AtomicBool) {
    loop {
        // SAFETY: zero is valid for every scalar/pointer field. kevent initializes
        // exactly the returned number of entries before they are inspected.
        let mut events: [libc::kevent; 8] = unsafe { std::mem::zeroed() };
        // SAFETY: the event buffer holds eight entries and remains live for the
        // syscall. A null timeout blocks until a kernel event, never on a timer.
        let count = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                std::ptr::null(),
                0,
                events.as_mut_ptr(),
                events.len() as i32,
                std::ptr::null(),
            )
        };
        if count < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            failed.store(true, Ordering::Release);
            let _ = signal.try_send(());
            return;
        }
        let events = &events[..count as usize];
        if events.iter().any(rung) {
            return;
        }
        if !events.is_empty() {
            let _ = signal.try_send(());
        }
    }
}

fn event_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_EVTONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
}

const fn vnode_flags() -> u32 {
    libc::NOTE_WRITE
        | libc::NOTE_EXTEND
        | libc::NOTE_ATTRIB
        | libc::NOTE_RENAME
        | libc::NOTE_DELETE
        | libc::NOTE_REVOKE
}

fn register(queue: &OwnedFd, fd: RawFd, filter: i16, flags: u32) -> io::Result<()> {
    change(queue, fd, filter, libc::EV_ADD | libc::EV_CLEAR, flags)
}

/// Make one change to what `queue` reports: the event `ident` of `filter`.
fn change(queue: &OwnedFd, ident: RawFd, filter: i16, flags: u16, fflags: u32) -> io::Result<()> {
    let event = libc::kevent {
        ident: ident as libc::uintptr_t,
        filter,
        flags,
        fflags,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    // SAFETY: the queue and any watched descriptor are live. One initialized change
    // is supplied; no output events or timeout pointers are dereferenced.
    if unsafe {
        libc::kevent(
            queue.as_raw_fd(),
            &raw const event,
            1,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn arm_file(queue: &OwnedFd, path: &Path) -> io::Result<Option<File>> {
    match event_file(path) {
        Ok(file) => {
            if !file.metadata()?.is_file() {
                return Ok(None);
            }
            register(queue, file.as_raw_fd(), libc::EVFILT_VNODE, vnode_flags())?;
            Ok(Some(file))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn run(
    queue: &OwnedFd,
    parent: File,
    mut file: Option<File>,
    path: PathBuf,
    signal: SyncSender<()>,
    failed: Arc<AtomicBool>,
) {
    loop {
        // SAFETY: zero is valid for every scalar/pointer field. kevent initializes
        // exactly the returned number of entries before they are inspected.
        let mut events: [libc::kevent; 4] = unsafe { std::mem::zeroed() };
        // SAFETY: the event buffer holds four entries and remains live for the
        // syscall. A null timeout blocks until a kernel event, never on a timer.
        let count = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                std::ptr::null(),
                0,
                events.as_mut_ptr(),
                events.len() as i32,
                std::ptr::null(),
            )
        };
        if count < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            failed.store(true, Ordering::Release);
            let _ = signal.try_send(());
            return;
        }
        for event in &events[..count as usize] {
            if rung(event) {
                return;
            }
            if event.flags & libc::EV_ERROR != 0
                || (event.ident == parent.as_raw_fd() as libc::uintptr_t
                    && event.fflags & (libc::NOTE_DELETE | libc::NOTE_REVOKE | libc::NOTE_RENAME)
                        != 0)
            {
                failed.store(true, Ordering::Release);
                let _ = signal.try_send(());
                return;
            }
            let changed_file = file
                .as_ref()
                .is_some_and(|file| event.ident == file.as_raw_fd() as libc::uintptr_t);
            if !changed_file
                || event.fflags & (libc::NOTE_DELETE | libc::NOTE_RENAME | libc::NOTE_REVOKE) != 0
            {
                // Arm the new inode before waking the reader. Writes racing the
                // replacement are covered either by this watch or its first read.
                file = None;
                match arm_file(queue, &path) {
                    Ok(rebound) => file = rebound,
                    Err(_) => {
                        failed.store(true, Ordering::Release);
                    }
                }
            }
            let _ = signal.try_send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork_lock::Fork;

    /// Set in the copy of the test binary that counts its sockets.
    const ALONE: &str = "TAIL_TEST_COUNTS_SOCKETS";

    /// How many sockets this process holds.
    fn sockets() -> usize {
        (0..1024)
            .filter(|fd| {
                // SAFETY: zero is valid for every field of `stat`.
                let mut stat: libc::stat = unsafe { std::mem::zeroed() };
                // SAFETY: `fstat` takes any number, answering `EBADF` for one
                // that is no descriptor, and `stat` outlives the call.
                let held = unsafe { libc::fstat(*fd, &raw mut stat) } == 0;
                held && stat.st_mode & libc::S_IFMT == libc::S_IFSOCK
            })
            .count()
    }

    /// #2397: macOS makes a socket close-on-exec only a moment after making
    /// it, and a program another thread starts in that moment keeps it for as
    /// long as it lives. A follower opens none, so there is no such moment;
    /// its queue is never inherited. Counted in a process of its own, where no
    /// other test opens any.
    #[test]
    fn a_follower_opens_no_socket_a_program_could_inherit() {
        if std::env::var_os(ALONE).is_some() {
            let dir = tempfile::tempdir().unwrap();
            let (signal, _woken) = std::sync::mpsc::sync_channel(1);
            let before = sockets();
            let one = NativeWatch::start(dir.path(), dir.path().join("a"), signal.clone()).unwrap();
            let set = SetWatch::start(signal).unwrap();
            let opened = sockets() - before;
            drop((one, set));
            assert_eq!(opened, 0, "sockets opened by two followers");
            return;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "agent::tail::native::tests::a_follower_opens_no_socket_a_program_could_inherit",
                "--test-threads=1",
            ])
            .env(ALONE, "1")
            .fork_output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && said.contains("1 passed"),
            "{said}{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A dropped follower's thread ends, and its descriptors with it: the
    /// thread holds the last sender once the follower has gone.
    #[test]
    fn a_dropped_followers_thread_ends() {
        use std::sync::mpsc::{TryRecvError, sync_channel};
        let dir = tempfile::tempdir().unwrap();
        let ended = |woken: std::sync::mpsc::Receiver<()>| {
            crate::patience::until(
                "the follower's thread to end",
                std::time::Duration::from_millis(5),
                || matches!(woken.try_recv(), Err(TryRecvError::Disconnected)),
            );
        };
        let (signal, woken) = sync_channel(1);
        drop(NativeWatch::start(dir.path(), dir.path().join("a"), signal).unwrap());
        ended(woken);
        let (signal, woken) = sync_channel(1);
        drop(SetWatch::start(signal).unwrap());
        ended(woken);
    }
}
