//! spyc's image, pinned for [`super::spawn`]'s helper on macOS (#1334): an
//! install that replaces or removes spyc's file then changes nothing for the
//! tabs this spyc starts. Linux needs none: it execs `/proc/self/exe`.
//!
//! As it starts, spyc opens its own file and holds a shared `flock` on it.
//! That file is the image, by `(dev, ino)`, unless an install replaced it in
//! the moment between `exec` and the open. The pin is a hard link to that
//! inode in the cache (`$XDG_CACHE_HOME`, else `~/.cache`, then `spyc/self`),
//! a directory only this user can write, outside `$TMPDIR`, whose old files
//! macOS removes. Where no link can be made (the cache on another volume, or
//! the file replaced already) it is a copy, read from the open image. Nothing
//! is run to check either: a link is the image by `(dev, ino)` and a copy by
//! its bytes, which tells apart two builds of one commit.
//!
//! Every spyc holds a shared lock on its pin while it runs (a link's is the
//! image's own), where the file system has `flock`, and each pin sweeps the
//! entries no spyc holds: it takes an entry's exclusive lock without waiting
//! and unlinks it while holding that.
//! A spyc that finds an entry to reuse takes its shared lock, which waits out
//! a sweep, then checks the name still leads to what it locked. An entry is
//! only ever added by `link`, which never replaces a name, so a sweep can't
//! unlink one it didn't check.
//!
//! Before each start [`Pinned::path`] checks the pin is still the file
//! pinned. One that has gone or changed is made again from the open image;
//! only when that fails does the tab say to restart spyc. Where the file
//! system has no `flock`, nothing is locked and nothing is swept: the
//! identity check alone keeps another build from running.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::FlockOperation;

/// A file's identity: its device and inode numbers.
type Id = (u64, u64);

fn id_of(meta: &std::fs::Metadata) -> Id {
    (meta.dev(), meta.ino())
}

/// How many times an entry is tried again after a sweep or another spyc
/// changed it meanwhile.
const TRIES: usize = 5;

/// spyc's image: the file it started from, opened as it starts and held
/// under a shared lock.
pub(super) struct Image {
    path: PathBuf,
    file: File,
    id: Id,
}

impl Image {
    /// Open the file at `path`, which spyc started from.
    pub(super) fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        lock_shared(&file);
        let id = id_of(&file.metadata().map_err(|e| e.to_string())?);
        Ok(Self {
            path: path.to_path_buf(),
            file,
            id,
        })
    }

    /// Where spyc started from.
    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

/// A pinned image.
pub(super) struct Pinned {
    path: PathBuf,
    id: Id,
    /// Its shared lock, which a sweep leaves alone.
    _held: File,
}

impl Pinned {
    /// The pin's path, while it is still the file pinned.
    pub(super) fn path(&self) -> Result<&Path, String> {
        match std::fs::symlink_metadata(&self.path) {
            Ok(meta) if id_of(&meta) == self.id => Ok(&self.path),
            Ok(_) => Err(format!("{} was replaced", self.path.display())),
            Err(e) => Err(format!("{}: {e}", self.path.display())),
        }
    }
}

/// How a pin is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum How {
    /// A hard link: the image's own inode, which outlives a replaced file.
    Link,
    /// A copy of the image's bytes.
    Copy,
}

/// The directory spyc pins in, from the environment `var` reads:
/// `$XDG_CACHE_HOME`, else `$HOME/.cache`, then `spyc/self`. A relative
/// value is ignored, as the XDG specification has it.
pub(super) fn dir(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let absolute = |key: &str| var(key).map(PathBuf::from).filter(|p| p.is_absolute());
    absolute("XDG_CACHE_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".cache")))
        .map(|cache| cache.join("spyc").join("self"))
}

/// Pin `image` in `dir`, a hard link where one can be made, else a copy,
/// then sweep the entries no spyc holds.
pub(super) fn pin(image: &Image, dir: &Path) -> Result<Pinned, String> {
    own(dir)?;
    let pinned = pin_as(image, dir, How::Link).or_else(|linked| {
        pin_as(image, dir, How::Copy).map_err(|copied| format!("{linked}; {copied}"))
    })?;
    sweep(dir, &pinned.path);
    Ok(pinned)
}

/// Pin `image` in `dir` as `how`: the entry already there when it is the
/// image, else a new one.
pub(super) fn pin_as(image: &Image, dir: &Path, how: How) -> Result<Pinned, String> {
    let (dev, ino) = image.id;
    let name = match how {
        How::Link => format!("spyc-{dev}-{ino}"),
        How::Copy => format!("spyc-{dev}-{ino}.copy"),
    };
    let at = dir.join(&name);
    for _ in 0..TRIES {
        if let Some((held, id)) = hold(&at)? {
            let is_image = match how {
                How::Link => id == image.id,
                How::Copy => same_bytes(&held, &image.file)
                    .map_err(|e| format!("read {}: {e}", at.display()))?,
            };
            if is_image {
                return Ok(Pinned {
                    path: at,
                    id,
                    _held: held,
                });
            }
            // An older image's entry, whose numbers this image has now. Its
            // lock is let go of before the descriptor closes: a child another
            // thread forks meanwhile shares the descriptor until it execs,
            // and would hold the lock that long.
            let _ = flock(&held, FlockOperation::Unlock);
            drop(held);
            if !unlink_unheld(&at) {
                return Err(format!("{} is held by another spyc", at.display()));
            }
            continue;
        }
        match how {
            How::Link => link(image, &at)?,
            How::Copy => {
                let temp = dir.join(format!(".{name}.{}", std::process::id()));
                if let Some(pinned) = copy(image, &temp, &at)? {
                    return Ok(pinned);
                }
            }
        }
    }
    Err(format!("{} kept changing", at.display()))
}

/// Link the file `image` started from as `at`, unless another did first;
/// refused when that file is no longer the image.
fn link(image: &Image, at: &Path) -> Result<(), String> {
    match std::fs::hard_link(&image.path, at) {
        Ok(()) => {
            let linked = std::fs::symlink_metadata(at).map(|meta| id_of(&meta));
            if linked.ok() == Some(image.id) {
                return Ok(());
            }
            unlink_unheld(at);
            Err(format!(
                "{} was replaced since spyc started",
                image.path.display()
            ))
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(format!("link {}: {e}", at.display())),
    }
}

/// Copy `image`'s bytes to `temp`, held under its shared lock (through a
/// descriptor that can't write it, once written), and link that as `at`:
/// the pin, or `None` when another entry had the name first or a sweep took
/// the copy, and the pin is tried again.
fn copy(image: &Image, temp: &Path, at: &Path) -> Result<Option<Pinned>, String> {
    unlink_unheld(temp);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(temp)
        .map_err(|e| format!("{}: {e}", temp.display()))?;
    // A sweep before this lock may take the file; the link then finds
    // nothing, and the pin is tried again.
    lock_shared(&file);
    let mut buf = vec![0_u8; 1 << 16];
    let mut offset = 0_u64;
    loop {
        let read = read_full_at(&image.file, &mut buf, offset)
            .map_err(|e| format!("read {}: {e}", image.path.display()))?;
        if read == 0 {
            break;
        }
        file.write_all(&buf[..read])
            .map_err(|e| format!("write {}: {e}", temp.display()))?;
        offset += read as u64;
    }
    // Held from here on through a descriptor that can't write it: Linux
    // won't run a file that one open for writing holds (ETXTBSY).
    let held = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(temp)
        .map_err(|e| format!("{}: {e}", temp.display()))?;
    lock_shared(&held);
    let id = id_of(&held.metadata().map_err(|e| e.to_string())?);
    if id_of(&file.metadata().map_err(|e| e.to_string())?) != id {
        // A sweep took the copy and another file has its name.
        return Ok(None);
    }
    drop(file);
    let linked = std::fs::hard_link(temp, at);
    let _ = std::fs::remove_file(temp);
    match linked {
        Ok(()) => {
            let named = std::fs::symlink_metadata(at).map(|meta| id_of(&meta));
            Ok((named.ok() == Some(id)).then(|| Pinned {
                path: at.to_path_buf(),
                id,
                _held: held,
            }))
        }
        Err(e) if matches!(e.kind(), ErrorKind::AlreadyExists | ErrorKind::NotFound) => Ok(None),
        Err(e) => Err(format!("link {}: {e}", at.display())),
    }
}

/// Open `at` and take its shared lock, which waits out a sweep's unlink:
/// the file and its identity, or `None` when no entry leads to it.
fn hold(at: &Path) -> Result<Option<(File, Id)>, String> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(at)
    {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", at.display())),
    };
    lock_shared(&file);
    let id = id_of(&file.metadata().map_err(|e| e.to_string())?);
    let named = std::fs::symlink_metadata(at).map(|meta| id_of(&meta));
    Ok((named.ok() == Some(id)).then_some((file, id)))
}

/// Unlink `at` when no spyc holds it: under its exclusive lock, taken
/// without waiting, and only while the name leads to what was locked.
/// Whether `at` is gone.
fn unlink_unheld(at: &Path) -> bool {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(at)
    {
        Ok(file) => file,
        Err(e) => return e.kind() == ErrorKind::NotFound,
    };
    if flock(&file, FlockOperation::NonBlockingLockExclusive).is_err() {
        return false;
    }
    let locked = file.metadata().map(|meta| id_of(&meta));
    let named = std::fs::symlink_metadata(at).map(|meta| id_of(&meta));
    matches!((locked, named), (Ok(a), Ok(b)) if a == b) && std::fs::remove_file(at).is_ok()
}

/// Hold `file` under a shared lock, which keeps a sweep off it, where its
/// file system has `flock`. Where it hasn't (some network file systems),
/// nothing is held: no sweep can lock the file there either, so none takes
/// it, and a start still checks the pin is the image by `(dev, ino)` or its
/// bytes. A lock that fails for another reason leaves the file to a sweep,
/// which the next start notices and pins again.
fn lock_shared(file: &File) {
    while flock(file, FlockOperation::LockShared) == Err(rustix::io::Errno::INTR) {}
}

/// `flock(2)` on `file`. Under test, [`tests::NO_LOCKS`] makes it fail as
/// on a file system without `flock`.
fn flock(file: &File, op: FlockOperation) -> rustix::io::Result<()> {
    #[cfg(test)]
    if tests::NO_LOCKS.with(std::cell::Cell::get) {
        return Err(rustix::io::Errno::NOTSUP);
    }
    rustix::fs::flock(file, op)
}

/// Unlink every entry of `dir` no spyc holds, but `keep`.
fn sweep(dir: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path != keep {
            unlink_unheld(&path);
        }
    }
}

/// Make `dir` if need be, and check only this user can write it.
fn own(dir: &Path) -> Result<(), String> {
    let _ = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir);
    let meta = std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if !meta.is_dir()
        || meta.uid() != rustix::process::getuid().as_raw()
        || meta.mode() & 0o077 != 0
    {
        return Err(format!(
            "{} isn't a directory only this user can write",
            dir.display()
        ));
    }
    Ok(())
}

/// Whether `one` and `other` hold the same bytes.
fn same_bytes(one: &File, other: &File) -> std::io::Result<bool> {
    if one.metadata()?.len() != other.metadata()?.len() {
        return Ok(false);
    }
    let mut ours = vec![0_u8; 1 << 16];
    let mut theirs = vec![0_u8; 1 << 16];
    let mut offset = 0_u64;
    loop {
        let read = read_full_at(one, &mut ours, offset)?;
        if read_full_at(other, &mut theirs, offset)? != read || ours[..read] != theirs[..read] {
            return Ok(false);
        }
        if read == 0 {
            return Ok(true);
        }
        offset += read as u64;
    }
}

/// Read `file` at `offset` until `buf` is full or the file ends: how much.
fn read_full_at(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    let mut done = 0;
    while done < buf.len() {
        match file.read_at(&mut buf[done..], offset + done as u64)? {
            0 => break,
            n => done += n,
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// Set: this thread's `flock`s fail, as on a file system without it.
        pub(super) static NO_LOCKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Refuter round 4: where files can't be locked (some network file
    /// systems), the image still pins and is still checked, and a sweep,
    /// which can't tell what another spyc holds, unlinks nothing.
    #[test]
    fn where_files_cant_be_locked_a_pin_is_still_made_and_nothing_swept() {
        NO_LOCKS.with(|no| no.set(true));
        let tmp = tempfile::tempdir().unwrap();
        let image = Image::open(&image_file(tmp.path(), "spyc", "build-a"));
        let pins = tmp.path().join("pins");
        own(&pins).unwrap();
        let other = image_file(&pins, "spyc-1-1", "another spyc's");
        let pinned = image.and_then(|image| {
            let pinned = pin(&image, &pins)?;
            let bytes = std::fs::read_to_string(pinned.path()?).map_err(|e| e.to_string())?;
            Ok((pinned, image, bytes))
        });
        NO_LOCKS.with(|no| no.set(false));
        let (pinned, _image, bytes) = pinned.expect("a pin where files can't be locked");
        assert_eq!(bytes, "build-a");
        assert!(other.exists(), "an entry was swept without its lock");
        std::fs::remove_file(pinned.path().unwrap()).unwrap();
        assert!(pinned.path().is_err(), "a removed pin is still refused");
    }

    /// A file to stand for spyc's image, holding `bytes`.
    fn image_file(dir: &Path, name: &str, bytes: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// The pin lives in this user's cache, never in `$TMPDIR` or the
    /// runtime directory, whose old files a cleaner removes.
    #[test]
    fn the_pin_lives_in_the_users_cache() {
        fn env(
            pairs: &'static [(&'static str, &'static str)],
        ) -> impl Fn(&str) -> Option<OsString> {
            move |key| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| OsString::from(v))
            }
        }
        assert_eq!(
            dir(env(&[
                ("TMPDIR", "/t"),
                ("XDG_RUNTIME_DIR", "/r"),
                ("HOME", "/h")
            ])),
            Some(PathBuf::from("/h/.cache/spyc/self"))
        );
        assert_eq!(
            dir(env(&[
                ("TMPDIR", "/t"),
                ("XDG_CACHE_HOME", "/c"),
                ("HOME", "/h")
            ])),
            Some(PathBuf::from("/c/spyc/self"))
        );
        assert_eq!(
            dir(env(&[("XDG_CACHE_HOME", "c"), ("HOME", "/h")])),
            Some(PathBuf::from("/h/.cache/spyc/self"))
        );
        assert_eq!(dir(env(&[("TMPDIR", "/t")])), None);
    }

    /// A link is the image's own inode, and a second pin of the image
    /// reuses it.
    #[test]
    fn a_link_is_the_image_and_is_reused() {
        let tmp = tempfile::tempdir().unwrap();
        let image = Image::open(&image_file(tmp.path(), "spyc", "build-a")).unwrap();
        let pins = tmp.path().join("pins");
        let first = pin(&image, &pins).unwrap();
        let second = pin(&image, &pins).unwrap();
        let path = first.path().unwrap().to_path_buf();
        assert_eq!(second.path().unwrap(), path);
        assert_eq!(
            id_of(&std::fs::metadata(&path).unwrap()),
            image.id,
            "the pin is the image's inode"
        );
        assert_eq!(entries(&pins).len(), 1, "{:?}", entries(&pins));
    }

    /// An entry already under the link's name that isn't the image (an
    /// older image's, whose numbers this one now has) is replaced.
    #[test]
    fn a_stale_entry_under_the_links_name_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let image = Image::open(&image_file(tmp.path(), "spyc", "build-a")).unwrap();
        let pins = tmp.path().join("pins");
        own(&pins).unwrap();
        let (dev, ino) = image.id;
        image_file(&pins, &format!("spyc-{dev}-{ino}"), "build-b");
        let pinned = pin_as(&image, &pins, How::Link).unwrap();
        assert_eq!(
            std::fs::read_to_string(pinned.path().unwrap()).unwrap(),
            "build-a"
        );
    }

    /// A copied pin runs: no descriptor that can write it stays open, which
    /// Linux refuses to run a file under (ETXTBSY).
    #[test]
    fn a_copied_pin_can_be_run() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let script = image_file(tmp.path(), "spyc", "#!/bin/sh\necho copied-pin-ran\n");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let image = Image::open(&script).unwrap();
        let pins = tmp.path().join("pins");
        own(&pins).unwrap();
        let pinned = pin_as(&image, &pins, How::Copy).unwrap();
        let ran = std::process::Command::new(pinned.path().unwrap()).output();
        assert!(
            ran.as_ref()
                .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("copied-pin-ran")),
            "{ran:?}"
        );
    }

    /// A file replaced since spyc started is not the image: the pin is a
    /// copy of the image's bytes, read from the file spyc opened.
    #[test]
    fn a_file_replaced_since_start_is_pinned_as_a_copy_of_the_image() {
        let tmp = tempfile::tempdir().unwrap();
        let path = image_file(tmp.path(), "spyc", "build-a");
        let image = Image::open(&path).unwrap();
        let other = image_file(tmp.path(), "spyc.new", "build-b");
        std::fs::rename(&other, &path).unwrap();
        let pinned = pin(&image, &tmp.path().join("pins")).unwrap();
        assert_eq!(
            std::fs::read_to_string(pinned.path().unwrap()).unwrap(),
            "build-a"
        );
    }

    /// A copy holds the image's bytes, and a stale entry under its name
    /// (another image's, whose numbers this one now has) is replaced.
    #[test]
    fn a_copy_is_the_images_bytes_and_a_stale_one_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let image = Image::open(&image_file(tmp.path(), "spyc", "build-a")).unwrap();
        let pins = tmp.path().join("pins");
        own(&pins).unwrap();
        let path = pin_as(&image, &pins, How::Copy)
            .unwrap()
            .path()
            .unwrap()
            .to_path_buf();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "build-a");
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, "build-b").unwrap();
        let pinned = pin_as(&image, &pins, How::Copy).unwrap();
        assert_eq!(
            std::fs::read_to_string(pinned.path().unwrap()).unwrap(),
            "build-a"
        );
    }

    /// A pin sweeps the entries no spyc holds, and leaves one that a spyc
    /// holds.
    #[test]
    fn a_pin_sweeps_what_no_spyc_holds() {
        let tmp = tempfile::tempdir().unwrap();
        let image = Image::open(&image_file(tmp.path(), "spyc", "build-a")).unwrap();
        let pins = tmp.path().join("pins");
        own(&pins).unwrap();
        let unheld = image_file(&pins, "spyc-1-1", "old");
        let held = image_file(&pins, "spyc-1-2", "running");
        let holder = File::open(&held).unwrap();
        rustix::fs::flock(&holder, FlockOperation::LockShared).unwrap();
        let pinned = pin(&image, &pins).unwrap();
        assert!(!unheld.exists(), "{:?}", entries(&pins));
        assert!(held.exists(), "{:?}", entries(&pins));
        assert!(pinned.path().is_ok());
    }

    /// Before a start the pin is checked to be the file pinned: one
    /// removed, or another file in its place, is refused.
    #[test]
    fn a_pin_that_went_or_changed_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let image = Image::open(&image_file(tmp.path(), "spyc", "build-a")).unwrap();
        let pinned = pin(&image, &tmp.path().join("pins")).unwrap();
        let path = pinned.path().unwrap().to_path_buf();
        std::fs::remove_file(&path).unwrap();
        assert!(pinned.path().is_err(), "a removed pin");
        std::fs::write(&path, "build-a").unwrap();
        assert!(pinned.path().is_err(), "another file in its place");
    }

    /// A directory another user, or the group, could write is refused.
    #[test]
    fn a_directory_others_can_write_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let image = Image::open(&image_file(tmp.path(), "spyc", "build-a")).unwrap();
        let pins = tmp.path().join("pins");
        std::fs::create_dir(&pins).unwrap();
        std::fs::set_permissions(&pins, std::fs::Permissions::from_mode(0o770)).unwrap();
        let refused = pin(&image, &pins).err().unwrap();
        assert!(refused.contains("only this user"), "{refused}");
    }
}
