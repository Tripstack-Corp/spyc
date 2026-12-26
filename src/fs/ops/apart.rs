//! The folder a copy makes its files in, `.spyc-copy-XXXXXX` beside where they go,
//! and how it goes: with the copy, with a spyc that ends in the middle of one, or,
//! left by a spyc that was killed, with the next copy to that folder.
//!
//! In it are the file being copied and spyc's mark, a file its copy holds a `flock`
//! on. The kernel lets that go when the process ends, however it does, so the lock
//! says whether a copy still runs, and no age does. The mark names the machine too:
//! on a disk several share, a lock another holds may not show here. It is written
//! only once the lock is held, so a folder with a whole mark and no lock is one a
//! spyc of this machine left. Only such a folder is removed, and only with nothing
//! in it but what spyc makes: one with no mark could be anyone's.

use super::kept;
use std::collections::HashSet;
use std::ffi::{CString, OsStr};
use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use rustix::fs::{FlockOperation, OFlags, flock};

const PREFIX: &str = ".spyc-copy-";
/// How many letters and digits follow [`PREFIX`].
const RANDOM: usize = 6;
/// The file being copied.
pub(super) const NEW: &str = "new";
const MARK: &str = "spyc-copies-here";

/// Where a copy makes its files: one folder at a time, on the disk each file goes
/// to and closed to everyone else, and gone when this drops. One for a whole
/// operation looks through each folder for what was left there once.
#[derive(Default)]
pub struct Apart {
    now: Option<Folder>,
    looked: HashSet<PathBuf>,
    /// A copy is left without what [`kept`] takes off: for spyc's own use.
    pub(super) unlocked: bool,
}

impl Apart {
    /// For copies that spyc goes on to move, change and remove.
    pub fn unlocked() -> Self {
        Self {
            unlocked: true,
            ..Self::default()
        }
    }

    /// The folder to make a file in that goes to `folder`.
    pub(super) fn inside(&mut self, folder: &Path) -> io::Result<&Path> {
        if ENDING.load(Ordering::SeqCst) {
            return Err(io::Error::other("spyc is ending"));
        }
        if self.now.as_ref().is_none_or(|now| now.of != folder) {
            self.now = None;
            if self.looked.insert(folder.to_path_buf()) {
                take_what_was_left(folder);
            }
            self.now = Some(Folder::made_in(folder)?);
        }
        let now = self.now.as_ref().expect("made above when there was none");
        Ok(&now.at)
    }
}

struct Folder {
    /// The folder it is in.
    of: PathBuf,
    at: PathBuf,
    /// What [`GOING`] has of it, null when it had no room.
    going: *mut Going,
    /// The lock on its mark, held until it is gone.
    _mark: Option<File>,
}

impl Folder {
    fn made_in(of: &Path) -> io::Result<Self> {
        let made = tempfile::Builder::new()
            .prefix(PREFIX)
            .rand_bytes(RANDOM)
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(of)
            .map_err(|e| {
                let why = format!("no file can be made in {}: {e}", of.display());
                io::Error::new(e.kind(), why)
            })?;
        let at = made.keep();
        reached("copy.folder-made");
        Ok(Self {
            of: of.to_path_buf(),
            going: Going::note(&at),
            _mark: marked(&at),
            at,
        })
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        Going::forget(self.going);
        reached("copy.folder-going");
        let _ = remove(&self.at);
    }
}

/// Where a test holds a copy: one in its own process with [`meanwhile`], one in a
/// spyc it runs with a pause point.
fn reached(point: &'static str) {
    #[cfg(test)]
    if let Some((_, run)) = MEANWHILE.with_borrow_mut(|at| at.take_if(|(name, _)| *name == point)) {
        run();
    }
    crate::pause::at_once_made(point);
}

#[cfg(test)]
type Held = (&'static str, Box<dyn FnOnce()>);

#[cfg(test)]
thread_local! {
    static MEANWHILE: std::cell::RefCell<Option<Held>> = const { std::cell::RefCell::new(None) };
}

/// Test-only: run `run` as this thread's next copy reaches `point`.
#[cfg(test)]
pub(super) fn meanwhile(point: &'static str, run: impl FnOnce() + 'static) {
    MEANWHILE.set(Some((point, Box::new(run))));
}

/// spyc's mark in its folder `at`, held. `None` on a disk with no `flock` or no
/// room: the copy goes on, and its folder, should spyc be killed, stays.
fn marked(at: &Path) -> Option<File> {
    let mut options = File::options();
    let options = options.write(true).create_new(true).mode(0o600);
    let mut mark = options.open(at.join(MARK)).ok()?;
    flock(&mark, FlockOperation::NonBlockingLockExclusive).ok()?;
    mark.write_all(&what_a_mark_says()).ok()?;
    Some(mark)
}

fn what_a_mark_says() -> Vec<u8> {
    let machine = rustix::system::uname();
    [b"spyc on ", machine.nodename().to_bytes(), b"\n"].concat()
}

/// Remove spyc's folder `at` and what is in it, the mark last: a folder that can't
/// go now can by the next copy.
fn remove(at: &Path) -> io::Result<()> {
    for name in [NEW, MARK] {
        let file = at.join(name);
        let _ = kept::let_go(&file);
        match fs::remove_file(&file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    let _ = kept::let_go(at);
    fs::remove_dir(at)
}

/// Remove from `folder` what a killed spyc's copies left there.
fn take_what_was_left(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if named_as_spycs(&entry.file_name()) {
            let _ = take_if_left(&entry.path());
        }
    }
}

fn named_as_spycs(name: &OsStr) -> bool {
    let random = name.as_bytes().strip_prefix(PREFIX.as_bytes());
    random.is_some_and(|r| r.len() == RANDOM && r.iter().all(u8::is_ascii_alphanumeric))
}

/// Remove `at` if it is a folder of spyc's whose copy no longer runs.
fn take_if_left(at: &Path) -> io::Result<()> {
    let there = fs::symlink_metadata(at)?;
    if !there.is_dir() || there.uid() != rustix::process::getuid().as_raw() {
        return Ok(());
    }
    for entry in fs::read_dir(at)? {
        let name = entry?.file_name();
        // `._NAME` is where macOS keeps a file's attributes on a disk with none.
        let name = name.as_bytes();
        let name = name.strip_prefix(b"._").unwrap_or(name);
        if name != NEW.as_bytes() && name != MARK.as_bytes() {
            return Ok(());
        }
    }
    let mut mark = File::options()
        .read(true)
        .write(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits().cast_signed())
        .open(at.join(MARK))?;
    if !mark.metadata()?.is_file() {
        return Ok(());
    }
    flock(&mark, FlockOperation::NonBlockingLockExclusive)?;
    let mut says = Vec::new();
    (&mut mark).take(1024).read_to_end(&mut says)?;
    if says == what_a_mark_says() {
        remove(at)?;
    }
    Ok(())
}

/// Set as spyc ends: no copy makes another file.
static ENDING: AtomicBool = AtomicBool::new(false);

/// The folders of this process's copies, for [`take_away_running`], which may run in
/// a signal handler: no lock, and each path ready to hand to the system. Whoever
/// swaps one out has it alone. A copy has one at a time, so there is room for more
/// than ever run; a folder there is none for is left as a killed spyc's is.
static GOING: [AtomicPtr<Going>; 32] = [const { AtomicPtr::new(std::ptr::null_mut()) }; 32];

struct Going {
    new: CString,
    mark: CString,
    at: CString,
}

impl Going {
    fn note(at: &Path) -> *mut Self {
        let c = |path: &Path| CString::new(path.as_os_str().as_bytes()).ok();
        let paths = (c(&at.join(NEW)), c(&at.join(MARK)), c(at));
        let (Some(new), Some(mark), Some(at)) = paths else {
            return std::ptr::null_mut();
        };
        let going = Box::into_raw(Box::new(Self { new, mark, at }));
        let null = std::ptr::null_mut();
        let into = |slot: &AtomicPtr<Self>| {
            let put = slot.compare_exchange(null, going, Ordering::SeqCst, Ordering::SeqCst);
            put.is_ok()
        };
        if GOING.iter().any(into) {
            return going;
        }
        // SAFETY: from `Box::into_raw` above, and in no slot.
        drop(unsafe { Box::from_raw(going) });
        null
    }

    fn forget(going: *mut Self) {
        let null = std::ptr::null_mut();
        let out = |slot: &AtomicPtr<Self>| {
            let taken = slot.compare_exchange(going, null, Ordering::SeqCst, Ordering::SeqCst);
            taken.is_ok()
        };
        if !going.is_null() && GOING.iter().any(out) {
            // SAFETY: from `Box::into_raw` in `note`, and the exchange that took it out
            // of its slot left it to this thread alone.
            drop(unsafe { Box::from_raw(going) });
        }
    }

    /// Remove the folder. Its copy may have been about to make a file in it, one at
    /// most as [`ENDING`] is set, so it is tried again for a moment. The mark stays
    /// with a file that can't go, for the next copy there.
    fn take_away(&self) {
        let gone = || io::Error::last_os_error().kind() == io::ErrorKind::NotFound;
        for _ in 0..100 {
            // SAFETY: each path is a C string that is never freed, and each call is one
            // a signal handler may make; `lchflags` is a bare system call too.
            unsafe {
                #[cfg(target_os = "macos")]
                libc::lchflags(self.new.as_ptr(), 0);
                if libc::unlink(self.new.as_ptr()) != 0 && !gone() {
                    return;
                }
                libc::unlink(self.mark.as_ptr());
                if libc::rmdir(self.at.as_ptr()) == 0 || gone() {
                    return;
                }
                libc::poll(std::ptr::null_mut(), 0, 1);
            }
        }
    }
}

/// Remove the folder of every copy this process runs, as it ends: each copy fails,
/// and what it was to replace stays.
///
/// `terminal::signal_terminate` calls this (SPYC-TRAP `signal-teardown-precomputed`), so
/// it allocates nothing, frees nothing and takes no lock. It waits on the disk.
pub fn take_away_running() {
    ENDING.store(true, Ordering::SeqCst);
    for slot in &GOING {
        let going = slot.swap(std::ptr::null_mut(), Ordering::SeqCst);
        // SAFETY: null, or from `Box::into_raw` in `note` and, once swapped out, this
        // thread's alone. It is never freed.
        if let Some(going) = unsafe { going.as_ref() } {
            going.take_away();
        }
    }
}

/// [`take_away_running`] for a quit, which a disk that doesn't answer holds up for a
/// second at most.
pub fn end_running() {
    let (done, gone) = std::sync::mpsc::channel();
    let taking = std::thread::Builder::new().spawn(move || {
        take_away_running();
        let _ = done.send(());
    });
    if taking.is_ok() {
        let _ = gone.recv_timeout(std::time::Duration::from_secs(1));
    }
}
