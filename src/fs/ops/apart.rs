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
//!
//! A spyc that ends takes its copies' folders away ([`take_away_running`]), from a
//! signal handler too, which can take no lock. Each folder has a place in [`GOING`]
//! from before it is made until after it has gone, so there is no moment at which it
//! is there and in no place. Whoever ends spyc sets [`ENDING`], then looks at the
//! places; a copy takes a place, then looks at [`ENDING`]. One of the two sees the
//! other, so a folder is not made, or is waited for and goes. To remove one that has
//! gone does nothing, so the copy and a handler may each do it.
//!
//! A put from the inventory makes its file here too, and a restore from the graveyard
//! the tree it unpacks ([`super::arrive`]). No handler can list a tree to remove it: the
//! restore's own thread does, which keeps the signals off itself for as long as it has
//! the folder, and [`UntilEnding`] stops what it unpacks. To remove a tree takes
//! memory, whose lock the thread that a signal stopped may have, so the handler doesn't
//! wait for it there: it returns, and the last restore to go ends spyc
//! ([`end_with_the_last`]).
//!
//! Where no folder can be made, since the one it goes to takes none or its path has no
//! room for more, one file is made hidden beside its place ([`Loose`]). It goes with its
//! copy and with a spyc that ends. One a killed spyc left stays: it has no mark, so
//! nothing says that it isn't the user's.
//!
//! Nor is there one for a file that the system makes whole at its place in one step
//! ([`super::clone_new`]).

use super::{brief, kept, opened};
use std::collections::HashSet;
use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU32, Ordering};

use crate::signals_elsewhere::SignalsElsewhere;
use rustix::fs::{FlockOperation, OFlags, flock};

const PREFIX: &str = ".spyc-copy-";
/// How many letters and digits follow [`PREFIX`].
const RANDOM: usize = 6;
/// The file being copied.
const NEW: &str = "new";
/// The one being copied when it is to be where macOS keeps another's attributes on a
/// disk with none, `._NAME`. Under this name it is given none itself, which would come
/// along as `._._NAME`.
const BESIDE: &str = "._new";
/// The folder a restore unpacks into.
const TREE: &str = "tree";
/// What is in it is named so to go, where the name it has doesn't do.
const PLAIN: &str = "going";
const MARK: &str = "spyc-copies-here";

/// Where a copy makes its files: one folder at a time, on the disk each file goes
/// to and closed to everyone else, and gone when this drops. One for a whole
/// operation looks through each folder for what was left there once.
#[derive(Default)]
pub struct Apart {
    now: Option<Folder>,
    loose: Option<Loose>,
    looked: HashSet<PathBuf>,
    /// Folders a killed spyc left that are copied, or copied from: device and inode.
    spared: HashSet<(u64, u64)>,
    /// Each folder it made that couldn't be removed, and why.
    stays: Vec<(PathBuf, io::Error)>,
    /// A copy is left without what [`kept`] takes off: for spyc's own use.
    pub(super) unlocked: bool,
    /// A copied folder stays open to its owner, though its source isn't.
    pub(super) leaves_open: bool,
    /// The disk makes no clones, or not of files on the one they come from.
    pub(super) no_clones: bool,
}

impl Apart {
    /// For copies that spyc goes on to move, change and remove.
    pub fn unlocked() -> Self {
        Self {
            unlocked: true,
            ..Self::leaving_open()
        }
    }

    /// For copies that spyc goes on to remove, and that are else as any other.
    pub(super) fn leaving_open() -> Self {
        Self {
            leaves_open: true,
            ..Self::default()
        }
    }

    /// `sources` are copied next: a folder that a killed spyc left stays when it is
    /// one of them, or holds one, whatever links lead there.
    pub fn spare(&mut self, sources: &[&Path]) {
        for from in sources {
            // A link that is copied itself may lead nowhere, and what it is in not.
            let led = [Some(*from), from.parent()].map(|at| fs::canonicalize(at?).ok());
            let led = led.iter().flatten().map(PathBuf::as_path);
            for at in led.chain([*from]).flat_map(Path::ancestors) {
                if at.file_name().is_some_and(named_as_spycs)
                    && let Ok(there) = fs::symlink_metadata(at)
                {
                    self.spared.insert((there.dev(), there.ino()));
                }
            }
        }
    }

    /// What a failure to copy `from` to `at` is said of: a place in a folder of spyc's
    /// own tells the user nothing.
    pub(super) const fn named<'a>(&self, from: &'a Path, at: &'a Path) -> &'a Path {
        if self.unlocked { from } else { at }
    }

    /// Where to make the file that goes to `at`, a copy of `from` if that is one, and
    /// what is there. [`Apart::done`] is to follow.
    pub(super) fn file_for(
        &mut self,
        at: &Path,
        from: Option<&Path>,
    ) -> io::Result<(PathBuf, There)> {
        let folder = at.parent().filter(|p| !p.as_os_str().is_empty());
        let folder = folder.unwrap_or(Path::new("."));
        let refused = match self.inside(folder) {
            Ok(inside) => {
                let beside = at.file_name().is_some_and(is_beside_a_file);
                return Ok((
                    inside.join(if beside { BESIDE } else { NEW }),
                    There::Nothing,
                ));
            }
            Err(e) => e,
        };
        if !matches!(
            refused.kind(),
            io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidFilename
        ) {
            return Err(refused);
        }
        let (loose, there) = Loose::made_in(folder, at.file_name(), from)?;
        let made = self.loose.insert(loose).at.clone();
        Ok((made, there))
    }

    /// The ACL a loose file was made with, before it was let be removed.
    pub(super) fn had(&mut self) -> Option<kept::Had> {
        self.loose.as_mut()?.had.take()
    }

    /// The file made at `made` has `arrived` in its place, or is to go.
    pub(super) fn done(&mut self, made: &Path, arrived: bool) {
        if !arrived {
            let _ = remove_file(made);
        }
        self.loose = None;
    }

    /// Have the folder the last file was made in go now, rather than with the next.
    pub(super) fn folder_goes(&mut self) {
        if let Some(mut folder) = self.now.take()
            && let Err(e) = folder.goes()
        {
            self.stays.push((folder.at.clone(), e));
        }
    }

    /// The folders it made that are still there, and why, once the last has gone too.
    pub(super) fn take_stays(&mut self) -> Vec<(PathBuf, io::Error)> {
        self.folder_goes();
        std::mem::take(&mut self.stays)
    }

    /// The name that the disk `folder` is on gives back for a file made as `name`, found
    /// by making one, empty, where a killed spyc's is found and removed.
    pub(super) fn given_back(&mut self, folder: &Path, name: &OsStr) -> io::Result<OsString> {
        // As with a tree, no handler can remove it: it waits for this thread to.
        let _elsewhere = SignalsElsewhere::now();
        let mut tree = self.inside(folder)?.join(TREE);
        if fs::symlink_metadata(&tree).is_ok() {
            // An earlier one's, that couldn't go: this one is made in a folder of its own.
            self.folder_goes();
            tree = self.inside(folder)?.join(TREE);
        }
        fs::DirBuilder::new().mode(0o700).create(&tree)?;
        let made = tree.join(name);
        let given = File::create_new(&made).and_then(|_| only_name_in(&tree, name));
        // By the name it was made with, the only one exFAT removes it by. What can't go
        // is tried again as the folder goes, and is said then.
        let _ = remove_file(&made);
        let _ = remove_tree(&tree);
        given
    }

    /// The folder to make a file in that goes to `folder`.
    fn inside(&mut self, folder: &Path) -> io::Result<&Path> {
        unless_ending()?;
        if self.now.as_ref().is_none_or(|now| now.of != folder) {
            self.folder_goes();
            if self.looked.insert(folder.to_path_buf()) {
                take_what_was_left(folder, &self.spared);
            }
            self.now = Some(Folder::made_in(folder)?);
        }
        let now = self.now.as_ref().expect("made above when there was none");
        Ok(&now.at)
    }

    /// A folder to unpack a tree in that goes to `folder`. This thread is the one to
    /// remove it, so `_elsewhere` is to outlive this.
    pub(super) fn for_a_tree(
        &mut self,
        folder: &Path,
        _elsewhere: &SignalsElsewhere,
    ) -> io::Result<PathBuf> {
        let tree = self.inside(folder)?.join(TREE);
        let now = self.now.as_ref().expect("`inside` made it");
        now.place.holds_a_tree();
        fs::DirBuilder::new().mode(0o700).create(&tree)?;
        kept::gives_as(folder, &tree);
        Ok(tree)
    }
}

/// The name of the one file in `folder`, which was made as `name`.
fn only_name_in(folder: &Path, name: &OsStr) -> io::Result<OsString> {
    for entry in fs::read_dir(folder)? {
        let given = entry?.file_name();
        // The other is where macOS keeps its attributes on a disk with none.
        if is_beside_a_file(name) || !is_beside_a_file(&given) {
            return Ok(given);
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

/// What is where a file is to be made.
pub(super) enum There {
    Nothing,
    /// An empty file, this one.
    Empty(File),
    /// The copy, whole.
    Copy,
}

/// What a tree is unpacked from, which fails once spyc is ending.
pub(super) struct UntilEnding<R> {
    from: R,
    read: usize,
}

/// How much is read before a test may hold a restore: the middle of one.
const HALFWAY: usize = 64 * 1024;

impl<R> UntilEnding<R> {
    pub(super) const fn new(from: R) -> Self {
        Self { from, read: 0 }
    }
}

impl<R: io::Read> io::Read for UntilEnding<R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let before = self.read;
        self.read += self.from.read(into)?;
        if before < HALFWAY && self.read >= HALFWAY {
            reached("restore.halfway");
        }
        unless_ending()?;
        Ok(self.read - before)
    }
}

struct Folder {
    /// The folder it is in.
    of: PathBuf,
    at: PathBuf,
    /// Given back once the folder has gone.
    place: Place,
    /// The lock on its mark, held until it is gone or can't go.
    mark: Option<File>,
    /// Whether its removal was tried.
    went: bool,
}

impl Folder {
    fn made_in(of: &Path) -> io::Result<Self> {
        // Whole: the process may be in another folder as spyc ends.
        let whole = std::path::absolute(of)?;
        // `._` for the mark's own attributes on a disk with none.
        if room_in(&whole) < PREFIX.len() + RANDOM + "/._".len() + MARK.len() {
            return Err(rustix::io::Errno::NAMETOOLONG.into());
        }
        // A signal on this thread would wait for the folder it keeps from being made.
        let _elsewhere = SignalsElsewhere::now();
        let mut place = None;
        let made = tempfile::Builder::new()
            .prefix(PREFIX)
            .rand_bytes(RANDOM)
            .make_in(whole, |at| {
                let taken = Place::of_a_folder(at);
                unless_ending()?;
                fs::DirBuilder::new().mode(0o700).create(at)?;
                kept::gives_as(of, at);
                reached("copy.folder-made");
                taken.made();
                place = Some(taken);
                Ok(())
            })
            .map_err(|e| none_made(of, &e))?;
        let at = made.into_temp_path().keep().map_err(|e| e.error)?;
        Ok(Self {
            of: of.to_path_buf(),
            place: place.expect("taken for the folder that was made"),
            mark: marked(&at),
            at,
            went: false,
        })
    }

    /// Remove it, once.
    fn goes(&mut self) -> io::Result<()> {
        if std::mem::replace(&mut self.went, true) {
            return Ok(());
        }
        remove_marked(&self.at, self.mark.take())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = self.goes();
    }
}

/// How many bytes a name in `folder` can have, for the system to take its path.
fn room_in(folder: &Path) -> usize {
    // Less the separator and the zero at its end.
    (libc::PATH_MAX as usize).saturating_sub(folder.as_os_str().len() + 2)
}

fn none_made(of: &Path, e: &io::Error) -> io::Error {
    // First why, as a long path fills the line.
    let why = format!("{e}: no file can be made in '{}'", brief(of));
    io::Error::new(e.kind(), why)
}

/// A file made beside its place.
struct Loose {
    at: PathBuf,
    /// Its ACL, before it was let be removed.
    had: Option<kept::Had>,
    /// Given back once the file has gone, or has moved.
    _place: Place,
}

impl Loose {
    /// In the folder `of`, for the file to go to `name` there, which is never its own
    /// name: half a file would show at its place, and the move there would be refused.
    fn made_in(of: &Path, name: Option<&OsStr>, from: Option<&Path>) -> io::Result<(Self, There)> {
        let whole = std::path::absolute(of)?;
        let within = if room_in(&whole) > 0 { &whole } else { of };
        // With little room, the shortest name is a letter: the path it goes to has one.
        let room = room_in(within).clamp(1, PREFIX.len() + RANDOM);
        let prefix = room.saturating_sub(RANDOM).max(usize::from(room > 1));
        let _elsewhere = SignalsElsewhere::now();
        let mut kept = None;
        let made = tempfile::Builder::new()
            .prefix(&PREFIX[..prefix])
            .rand_bytes(room - prefix)
            .make_in(within, |at| {
                // Whatever the case: a disk may take both for one name.
                if let (Some(drawn), Some(name)) = (at.file_name(), name)
                    && drawn.eq_ignore_ascii_case(name)
                {
                    // Another is drawn.
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                let taken = Place::of_a_file(at);
                unless_ending()?;
                let there = if from.is_some_and(|from| kept::clone(from, at).is_ok()) {
                    There::Copy
                } else {
                    let mut options = File::options();
                    let options = options.read(true).write(true).create_new(true);
                    There::Empty(options.mode(0o600).open(at)?)
                };
                let had = kept::let_be_removed(at);
                reached("copy.file-made");
                taken.made();
                kept = Some((had, taken));
                Ok(there)
            })
            .map_err(|e| none_made(of, &e))?;
        let (there, at) = made.into_parts();
        let (had, place) = kept.expect("set for the file that was made");
        let loose = Self {
            at: at.keep().map_err(|e| e.error)?,
            had,
            _place: place,
        };
        Ok((loose, there))
    }
}

/// Where a test holds a copy: one in its own process with [`meanwhile`], one in a
/// spyc it runs with a pause point.
pub fn reached(point: &'static str) {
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
pub fn meanwhile(point: &'static str, run: impl FnOnce() + 'static) {
    MEANWHILE.set(Some((point, Box::new(run))));
}

/// spyc's mark in its folder `at`, held. `None` on a disk with no `flock` or no
/// room: the copy goes on, and its folder, should spyc be killed, stays.
fn marked(at: &Path) -> Option<File> {
    let mut mark = new_mark(at).ok()?;
    flock(&mark, FlockOperation::NonBlockingLockExclusive).ok()?;
    reached("copy.mark-held");
    mark.write_all(&what_a_mark_says()).ok()?;
    Some(mark)
}

fn new_mark(at: &Path) -> io::Result<File> {
    let mut options = File::options();
    let options = options.write(true).create_new(true).mode(0o600);
    options.open(at.join(MARK))
}

pub(super) fn what_a_mark_says() -> Vec<u8> {
    let machine = rustix::system::uname();
    [b"spyc on ", machine.nodename().to_bytes(), b"\n"].concat()
}

/// Remove spyc's folder `at`, whose `mark` this process holds: once more without it if
/// that fails. NFS keeps a file that is removed while it is open under another name in its
/// folder, which then can't go before the file is closed.
fn remove_marked(at: &Path, mark: Option<File>) -> io::Result<()> {
    reached("copy.folder-going");
    let gone = remove(at);
    if let Some(mark) = mark {
        // A program starting just then may have the file open for a moment longer.
        let _ = flock(&mark, FlockOperation::Unlock);
    }
    gone.or_else(|_| {
        reached("copy.mark-closed");
        remove(at)
    })
}

/// Remove spyc's folder `at` and what is in it, the mark last, which it gets back when
/// it stays: a folder that can't go now can by a later copy.
fn remove(at: &Path) -> io::Result<()> {
    remove_file(&at.join(NEW))?;
    remove_file(&at.join(BESIDE))?;
    remove_tree(&at.join(TREE))?;
    remove_file(&at.join(MARK))?;
    let gone = removed(at, fs::remove_dir(at)).unwrap_or_else(|| fs::remove_dir(at));
    if gone.is_err()
        && let Ok(mut mark) = new_mark(at)
    {
        let _ = mark.write_all(&what_a_mark_says());
    }
    gone
}

/// Remove the file `at` if there is one.
fn remove_file(at: &Path) -> io::Result<()> {
    removed(at, fs::remove_file(at)).unwrap_or_else(|| fs::remove_file(at))
}

/// What came of removing `at`, that there was nothing being no error. `None` when it
/// was refused, and what may have refused it is taken off `at`: it is to be tried again.
fn removed(at: &Path, tried: io::Result<()>) -> Option<io::Result<()>> {
    match tried {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(Ok(())),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let _ = kept::let_go(at, None);
            let _ = kept::let_be_removed(at);
            None
        }
        done => Some(done),
    }
}

/// Remove what a restore unpacked at `at`, if anything: a folder may have the mode
/// already that keeps its owner from what is in it. exFAT lists an accent in another form
/// than it was given and may not remove the file by that one, but renames it.
pub fn remove_tree(at: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(at).is_ok_and(|there| there.is_dir()) {
        return remove_file(at);
    }
    let _ = kept::let_go(at, None);
    fs::set_permissions(at, fs::Permissions::from_mode(0o700))?;
    for entry in fs::read_dir(at)? {
        let listed = entry?.path();
        let gone = remove_tree(&listed);
        if fs::symlink_metadata(&listed).is_err() {
            continue;
        }
        if let Err(e) = gone
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(e);
        }
        let plain = at.join(PLAIN);
        fs::rename(&listed, &plain)?;
        remove_tree(&plain)?;
    }
    fs::remove_dir(at)
}

/// Remove from `folder` what a killed spyc's copies left there, but for `spared`.
fn take_what_was_left(folder: &Path, spared: &HashSet<(u64, u64)>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if named_as_spycs(&entry.file_name()) {
            let _ = take_if_left(&entry.path(), spared);
        }
    }
}

/// Remove what killed purges left in the folders that the system trash `trash` is in: a
/// purge unpacks in the nearest that is there, which before the first one may be the home
/// (#2749). One that takes nothing from this user has none of them.
#[cfg(any(not(target_os = "macos"), test))]
pub fn take_what_purges_left(trash: &Path) {
    for folder in trash.ancestors().skip(1) {
        if rustix::fs::access(folder, rustix::fs::Access::WRITE_OK).is_ok() {
            take_what_was_left(folder, &HashSet::new());
        }
    }
}

/// Whether `name` is where macOS keeps a file's attributes on a disk with none.
pub(super) fn is_beside_a_file(name: &OsStr) -> bool {
    name.as_bytes().starts_with(b"._")
}

fn named_as_spycs(name: &OsStr) -> bool {
    let random = name.as_bytes().strip_prefix(PREFIX.as_bytes());
    random.is_some_and(|r| r.len() == RANDOM && r.iter().all(u8::is_ascii_alphanumeric))
}

/// Remove `at` if it is a folder of spyc's whose copy no longer runs.
fn take_if_left(at: &Path, spared: &HashSet<(u64, u64)>) -> io::Result<()> {
    let there = fs::symlink_metadata(at)?;
    if !there.is_dir()
        || there.uid() != rustix::process::getuid().as_raw()
        || spared.contains(&(there.dev(), there.ino()))
    {
        return Ok(());
    }
    for entry in fs::read_dir(at)? {
        let name = entry?.file_name();
        // `._NAME` is where macOS keeps a file's attributes on a disk with none.
        let name = name.as_bytes();
        let name = name.strip_prefix(b"._").unwrap_or(name);
        if ![NEW, TREE, MARK].iter().any(|ours| name == ours.as_bytes()) {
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
        return remove_marked(at, Some(mark));
    }
    // As in `remove_marked`.
    let _ = flock(&mark, FlockOperation::Unlock);
    Ok(())
}

/// Set as spyc ends: no copy makes another folder.
static ENDING: AtomicBool = AtomicBool::new(false);

pub(super) fn unless_ending() -> io::Result<()> {
    if ENDING.load(Ordering::SeqCst) {
        return Err(io::Error::other("spyc is ending"));
    }
    Ok(())
}

/// What spyc exits with once the last folder has gone, 0 until a signal's handler
/// leaves the end to that ([`end_with_the_last`]).
static THEN_EXIT: AtomicI32 = AtomicI32::new(0);

/// The folders of this process's copies, for [`take_away_now`], which may run in
/// a signal handler: no lock, and each path ready to hand to the system. A copy has
/// one at a time, so there is room for more than ever run; a folder there is none for
/// is left as a killed spyc's is.
static GOING: [AtomicPtr<Going>; 32] = [const { AtomicPtr::new(std::ptr::null_mut()) }; 32];

/// The process whose folders [`GOING`] has. One forked from it has a copy, and the
/// handler until it runs its program.
static OURS: AtomicU32 = AtomicU32::new(0);

/// This process is the one with something in [`GOING`], or in [`opened`]'s places.
pub(super) fn has_places() {
    OURS.store(std::process::id(), Ordering::SeqCst);
}

struct Going {
    /// The file being copied, whichever name it has.
    files: [Option<CString>; 2],
    /// The folder it is in, unless it is [`Loose`].
    folder: Option<GoingFolder>,
    /// The folder is there, or the loose file. Until then it may be about to be.
    made: AtomicBool,
    /// It holds a tree, or is about to: its own thread removes it.
    tree: AtomicBool,
}

struct GoingFolder {
    at: CString,
    mark: CString,
    says: Vec<u8>,
}

/// A folder's or a loose file's place in [`GOING`], null when there was no room, until
/// this drops.
struct Place(*mut Going);

impl Place {
    fn of_a_folder(at: &Path) -> Self {
        let (Some(mark), Some(folder)) = (c_path(&at.join(MARK)), c_path(at)) else {
            return Self(std::ptr::null_mut());
        };
        let folder = GoingFolder {
            at: folder,
            mark,
            says: what_a_mark_says(),
        };
        let files = [NEW, BESIDE].map(|name| c_path(&at.join(name)));
        Self::take(files, Some(folder))
    }

    fn of_a_file(at: &Path) -> Self {
        Self::take([c_path(at), None], None)
    }

    fn take(files: [Option<CString>; 2], folder: Option<GoingFolder>) -> Self {
        has_places();
        let null = std::ptr::null_mut();
        let going = Box::into_raw(Box::new(Going {
            files,
            folder,
            made: AtomicBool::new(false),
            tree: AtomicBool::new(false),
        }));
        let into = |slot: &AtomicPtr<Going>| {
            let put = slot.compare_exchange(null, going, Ordering::SeqCst, Ordering::SeqCst);
            put.is_ok()
        };
        if GOING.iter().any(into) {
            return Self(going);
        }
        // SAFETY: from `Box::into_raw` above, and in no slot.
        drop(unsafe { Box::from_raw(going) });
        Self(null)
    }

    /// The folder is there.
    fn made(&self) {
        // SAFETY: null, or from `Box::into_raw` in `take`, and freed by the drop alone.
        if let Some(going) = unsafe { self.0.as_ref() } {
            going.made.store(true, Ordering::SeqCst);
        }
    }

    fn holds_a_tree(&self) {
        // SAFETY: as in `made`.
        if let Some(going) = unsafe { self.0.as_ref() } {
            going.tree.store(true, Ordering::SeqCst);
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let null = std::ptr::null_mut();
        let out = |slot: &AtomicPtr<Going>| {
            let taken = slot.compare_exchange(self.0, null, Ordering::SeqCst, Ordering::SeqCst);
            taken.is_ok()
        };
        // Whoever ends spyc looks at the slots once `ENDING` is set, and may still
        // have it: it is never freed then.
        if !self.0.is_null() && GOING.iter().any(out) && !ENDING.load(Ordering::SeqCst) {
            // SAFETY: from `Box::into_raw` in `take`, out of its slot before `ENDING`
            // was set, so no one else has it.
            drop(unsafe { Box::from_raw(self.0) });
        }
        let status = THEN_EXIT.load(Ordering::SeqCst);
        if status != 0 && !any_there() {
            // SAFETY: `_exit` runs nothing more: a signal has ended spyc but for this.
            unsafe { libc::_exit(status) };
        }
    }
}

/// Whether a copy has its folder yet.
fn any_there() -> bool {
    let there = |slot: &AtomicPtr<Going>| !slot.load(Ordering::SeqCst).is_null();
    GOING.iter().any(there)
}

fn c_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

impl Going {
    /// Remove the folder, or the loose file. Whether to try again: it is about to be
    /// made, or its copy made a file in it meanwhile, one at most once [`ENDING`] is
    /// set. The mark stays with a file or a folder that can't go, for a later copy there.
    fn take_away(&self) -> bool {
        if !self.made.load(Ordering::SeqCst) {
            return true;
        }
        let failed = |done: libc::c_int| {
            let why = io::Error::last_os_error().raw_os_error();
            why.filter(|why| done != 0 && *why != libc::ENOENT)
        };
        // SAFETY: each path is a C string that is never freed once `ENDING` is set, and
        // each call is one a signal handler may make; `lchflags` is a bare system call
        // too.
        unsafe {
            for file in self.files.iter().flatten() {
                #[cfg(target_os = "macos")]
                libc::lchflags(file.as_ptr(), 0);
                if failed(libc::unlink(file.as_ptr())).is_some() {
                    return false;
                }
            }
            let Some(folder) = &self.folder else {
                return false;
            };
            if failed(libc::unlink(folder.mark.as_ptr())).is_some() {
                return false;
            }
            let why = failed(libc::rmdir(folder.at.as_ptr()));
            let again = why.is_some_and(|why| why == libc::ENOTEMPTY || why == libc::EEXIST);
            if why.is_some() && !again {
                let new = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC;
                let mark = libc::open(folder.mark.as_ptr(), new, 0o600);
                if mark >= 0 {
                    libc::write(mark, folder.says.as_ptr().cast(), folder.says.len());
                    libc::close(mark);
                }
            }
            again
        }
    }
}

/// Remove the folder of every copy this process runs, as it ends: each copy fails,
/// and what it was to replace stays. It waits on the disk, and for a folder that is
/// being made, for as long as it takes: the caller has the clock.
fn take_away_running() {
    while take_away_now() != Left::Nothing {
        // SAFETY: `poll` of nothing, which reads and writes no memory.
        unsafe { libc::poll(std::ptr::null_mut(), 0, 1) };
    }
}

/// What is left of the folders, of those that take the longest.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Left {
    Nothing,
    /// Trees, each its own thread's to remove, which goes with its place.
    Trees,
    /// One to be asked for again.
    Folders,
}

/// How often [`take_away_now`] found a folder that can't go yet.
static LOOKS: AtomicU32 = AtomicU32::new(0);
/// After so many, a millisecond apart, the opened folders are closed all the same: well
/// within the second that spyc waits at most as it ends.
const LOOKS_AT_MOST: u32 = 300;

/// [`take_away_running`] without the wait: what is left. With the folders gone it closes
/// those that were opened for a copy or a removal ([`opened`]).
///
/// `terminal`'s signal handler calls this (SPYC-TRAP `signal-teardown-precomputed`), so
/// it allocates nothing, frees nothing and takes no lock.
pub fn take_away_now() -> Left {
    ENDING.store(true, Ordering::SeqCst);
    if std::process::id() != OURS.load(Ordering::SeqCst) {
        return Left::Nothing;
    }
    let mut left = Left::Nothing;
    for slot in &GOING {
        // SAFETY: null, or from `Box::into_raw` in `Place::take`, and, there with
        // `ENDING` set, never freed.
        let Some(going) = (unsafe { slot.load(Ordering::SeqCst).as_ref() }) else {
            continue;
        };
        if going.tree.load(Ordering::SeqCst) {
            left = left.max(Left::Trees);
        } else if going.take_away() {
            left = Left::Folders;
        }
    }
    // Nothing goes from a closed folder, so these are last, but for a folder that doesn't go.
    let waited = left == Left::Folders && LOOKS.fetch_add(1, Ordering::SeqCst) >= LOOKS_AT_MOST;
    if (left != Left::Folders || waited) && opened::close_now() {
        left = Left::Folders;
    }
    left
}

/// For a signal's handler with only trees left: the last of their threads ends spyc,
/// with `status`. Whether there is one, which looks for this as its folder has gone.
pub fn end_with_the_last(status: i32) -> bool {
    THEN_EXIT.store(status, Ordering::SeqCst);
    any_there()
}

/// Whether spyc, as it ends, waits for its copies' folders for as long as it takes, with
/// no second to do it in: a test of what goes then, on a machine of any speed.
#[cfg(debug_assertions)]
pub fn untimed() -> bool {
    spyc_jar::knobs::var("SPYC_END_UNTIMED").is_ok_and(|asked| asked == "1")
}

#[cfg(not(debug_assertions))]
pub const fn untimed() -> bool {
    false
}

/// [`take_away_running`] for a quit, which a disk that doesn't answer holds up for a
/// second at most.
pub fn end_running() {
    let (done, gone) = std::sync::mpsc::channel();
    let taking = std::thread::Builder::new().spawn(move || {
        take_away_running();
        let _ = done.send(());
    });
    if taking.is_err() {
        return;
    }
    if untimed() {
        let _ = gone.recv();
    } else {
        let _ = gone.recv_timeout(std::time::Duration::from_secs(1));
    }
}
