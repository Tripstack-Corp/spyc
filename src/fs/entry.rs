//! One directory entry: its name, its kind (directory, executable, file,
//! symlink) and metadata, and the suffix a row shows for that kind.

use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    Executable,
    File,
    Symlink,
    Other,
}

/// Which file an entry is, whatever its name: some disks give a number again, so when it
/// was made is part of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileId {
    disk: u64,
    number: u64,
    made: SystemTime,
}

impl FileId {
    /// `None` where the disk doesn't say when it was made, which macOS gives as 0: many
    /// disks over the network. Their numbers alone may be given again.
    fn of(path: &Path, md: &Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt as _;
        Some(Self {
            disk: md.dev(),
            number: md.ino(),
            made: made(path, md).filter(|at| *at > SystemTime::UNIX_EPOCH)?,
        })
    }

    /// Whether `now`, at the same path, may be this file. macOS moves the time a file was
    /// made back when it is given an older time, as `touch -t` does. One that takes the
    /// number of a file that is gone was made later. Where `numbers_move`, another number
    /// says nothing, and one made at that very time is taken for it.
    fn may_be(self, now: Self, numbers_move: impl FnOnce() -> bool) -> bool {
        self.disk == now.disk
            && if self.number == now.number {
                now.made <= self.made
            } else {
                now.made == self.made && numbers_move()
            }
    }
}

/// When the file of `md`, at `path`, was made: a link's own time. std can't tell in a
/// musl build, as spyc's Linux releases are. `None` too if another is there by now.
#[cfg(target_os = "linux")]
fn made(path: &Path, md: &Metadata) -> Option<SystemTime> {
    use rustix::fs::{AtFlags, CWD, StatxFlags, statx};
    let (asked, own) = (
        StatxFlags::BTIME | StatxFlags::INO,
        AtFlags::SYMLINK_NOFOLLOW,
    );
    let stat = statx(CWD, path, own | AtFlags::STATX_DONT_SYNC, asked).ok()?;
    let told = StatxFlags::from_bits_retain(stat.stx_mask).contains(asked);
    let is_it = stat.stx_ino == std::os::unix::fs::MetadataExt::ino(md);
    let (secs, nanos) = (stat.stx_btime.tv_sec, stat.stx_btime.tv_nsec);
    let since = std::time::Duration::new(u64::try_from(secs).ok()?, nanos);
    (told && is_it).then(|| SystemTime::UNIX_EPOCH + since)
}

#[cfg(not(target_os = "linux"))]
fn made(_path: &Path, md: &Metadata) -> Option<SystemTime> {
    md.created().ok()
}

/// Whether the disk `path` is on, FAT or exFAT, has no numbers of its own for its files.
/// macOS gives a file there one by where its bytes begin, which a save in place moves, and
/// Linux another each time it has forgotten the last. Blocks.
fn numbers_move(path: &Path) -> bool {
    let Ok(disk) = rustix::fs::statfs(path) else {
        return false;
    };
    #[cfg(target_os = "macos")]
    let is_fat = {
        let name = disk.f_fstypename.map(|c| c.to_ne_bytes()[0]);
        [&b"msdos\0"[..], b"exfat\0"]
            .iter()
            .any(|kind| name.starts_with(kind))
    };
    #[cfg(not(target_os = "macos"))]
    let is_fat = {
        const FAT: i128 = 0x4d44;
        const EXFAT: i128 = 0x2011_bab0;
        [FAT, EXFAT].contains(&i128::from(disk.f_type))
    };
    is_fat
}

/// What the user saw at a path as they were asked about it: its kind, and which file it is
/// where the disk tells. An answer is for that one, and not for what is there by then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsSeen {
    /// `None` for nothing, as in the row of a file that git knows and that is gone. Never
    /// [`EntryKind::Executable`]: `chmod` makes no other file of one.
    kind: Option<EntryKind>,
    id: Option<FileId>,
    disk: Option<u64>,
}

/// [`AsSeen`], by path. A path that isn't here goes by itself.
pub type Seen = std::collections::HashMap<PathBuf, AsSeen>;

impl AsSeen {
    /// Nothing was there.
    pub const NOTHING: Self = Self {
        kind: None,
        id: None,
        disk: None,
    };

    const fn of(kind: EntryKind, id: Option<FileId>, disk: Option<u64>) -> Self {
        let kind = match kind {
            EntryKind::Executable => EntryKind::File,
            kind => kind,
        };
        Self {
            kind: Some(kind),
            id,
            disk,
        }
    }

    /// What is at `path` now; `None` for nothing. Blocks.
    pub fn now(path: &Path) -> Option<Self> {
        let md = std::fs::symlink_metadata(path).ok()?;
        let disk = std::os::unix::fs::MetadataExt::dev(&md);
        Some(Self::of(classify(&md), FileId::of(path, &md), Some(disk)))
    }

    /// That something else is at `path` now, in words. `None` when this still is, and when
    /// nothing is, which what is to be done there says by itself. Where the disk doesn't
    /// say which file it is, only its kind and its disk tell. Blocks.
    pub fn another_at(&self, path: &Path) -> Option<String> {
        let now = Self::now(path)?;
        let same = self.kind == now.kind
            && (self.id.zip(now.id)).is_none_or(|(was, is)| was.may_be(is, || numbers_move(path)))
            && (self.disk.zip(now.disk)).is_none_or(|(was, is)| was == is);
        let word = |kind| match kind {
            None => "nothing",
            Some(EntryKind::Dir) => "folder",
            Some(EntryKind::Symlink) => "link",
            Some(_) => "file",
        };
        (!same).then(|| {
            let (was, is) = (word(self.kind), word(now.kind));
            if self.kind.is_none() {
                format!("a {is} is there now, and nothing was as you were asked")
            } else if was == is {
                format!("another {is} is there now than the one you were asked about")
            } else {
                format!("a {is} is there now, and you were asked about a {was}")
            }
        })
    }
}

impl From<&Entry> for AsSeen {
    fn from(entry: &Entry) -> Self {
        Self::of(entry.kind, entry.id, entry.disk)
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    pub mtime: SystemTime,
    /// `None` for one that isn't on a disk, or can't be told.
    pub id: Option<FileId>,
    /// The number of the disk it is on; `None` for one that isn't on a disk.
    pub disk: Option<u64>,
    /// It is here in name only ([`super::not_here`]).
    pub away: bool,
}

impl Entry {
    /// Whether this is still the file `was` was, written to since or not. Where
    /// the disk can't tell one file from another, one written to is another.
    pub fn is_still(&self, was: &Self) -> bool {
        self.kind == was.kind
            && match (self.id, was.id) {
                (Some(now), Some(then)) => now == then,
                _ => (self.size, self.mtime) == (was.size, was.mtime),
            }
    }

    pub fn from_dir_entry(dir_entry: &std::fs::DirEntry) -> std::io::Result<Self> {
        let path = dir_entry.path();
        let name = dir_entry.file_name().to_string_lossy().into_owned();
        let md = dir_entry.metadata()?;
        Ok(Self::from_parts(path, name, &md))
    }

    fn from_parts(path: PathBuf, name: String, md: &Metadata) -> Self {
        let kind = classify(md);
        let away = super::not_here::is_away(&path, md);
        let size = md.len();
        let mtime = md.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let id = FileId::of(&path, md);
        Self {
            path,
            name,
            kind,
            size,
            mtime,
            id,
            disk: Some(std::os::unix::fs::MetadataExt::dev(md)),
            away,
        }
    }

    /// A synthetic entry for a git-deleted file that no longer exists on disk,
    /// so the listing can show it (struck-through). It's a `File` with zero
    /// size and the epoch mtime — those only affect where it sorts under
    /// size/mtime ordering (it sinks to the end, which is sensible for a file
    /// that's gone); under name/ext it interleaves by name like any other.
    /// `path` is the would-be path (`dir/name`) so restore knows the target.
    pub fn deleted_placeholder(dir: &Path, name: &str) -> Self {
        Self {
            path: dir.join(name),
            name: name.to_string(),
            kind: EntryKind::File,
            size: 0,
            mtime: SystemTime::UNIX_EPOCH,
            id: None,
            disk: None,
            away: false,
        }
    }

    /// Display name with a trailing `/` for directories or `*` for
    /// executables (both are classic spy / `ls -F` conventions).
    pub fn display_name(&self) -> String {
        format!("{}{}", self.name, kind_suffix(self.kind))
    }
}

/// Classify a path's metadata into an [`EntryKind`]. Directories win over
/// symlinks (a followed symlink-to-dir reads as `Dir`); a symlink that isn't
/// followed reads as `Symlink`; regular files split on the executable bit.
/// The single source of truth for both the directory listing and the
/// long-listing (`L`) table.
pub fn classify(md: &Metadata) -> EntryKind {
    if md.is_dir() {
        EntryKind::Dir
    } else if md.file_type().is_symlink() {
        EntryKind::Symlink
    } else if md.is_file() {
        if is_executable(md) {
            EntryKind::Executable
        } else {
            EntryKind::File
        }
    } else {
        EntryKind::Other
    }
}

/// The classic `ls -F` name suffix for a kind: `/` for directories, `*` for
/// executables, nothing otherwise. Shared by `Entry::display_name` and the
/// long-listing name column.
pub const fn kind_suffix(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Dir => "/",
        EntryKind::Executable => "*",
        _ => "",
    }
}

/// Follow `path` through symlinks and report whether the *target*
/// is a directory. Returns `false` on broken/missing symlinks (and
/// on any other I/O error) — callers treat that as "fall through to
/// the file dispatch", which will surface the real error there.
pub fn target_is_dir(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|md| md.is_dir())
}

#[cfg(unix)]
fn is_executable(md: &Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    md.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_md: &Metadata) -> bool {
    false
}

#[cfg(test)]
mod kind_suffix_tests {
    use super::*;

    #[test]
    fn kind_suffix_matches_ls_f_convention() {
        assert_eq!(kind_suffix(EntryKind::Dir), "/");
        assert_eq!(kind_suffix(EntryKind::Executable), "*");
        assert_eq!(kind_suffix(EntryKind::File), "");
        assert_eq!(kind_suffix(EntryKind::Symlink), "");
        assert_eq!(kind_suffix(EntryKind::Other), "");
    }

    #[test]
    fn display_name_decorates_via_shared_suffix() {
        let mk = |name: &str, kind| Entry {
            path: PathBuf::from(name),
            name: name.to_string(),
            kind,
            size: 0,
            mtime: SystemTime::UNIX_EPOCH,
            id: None,
            disk: None,
            away: false,
        };
        assert_eq!(mk("d", EntryKind::Dir).display_name(), "d/");
        assert_eq!(mk("x", EntryKind::Executable).display_name(), "x*");
        assert_eq!(mk("f", EntryKind::File).display_name(), "f");
        assert_eq!(mk("l", EntryKind::Symlink).display_name(), "l");
    }
}

#[cfg(test)]
#[cfg(unix)]
mod target_is_dir_tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    #[test]
    fn follows_symlink_to_dir() {
        let tmp = tempdir().unwrap();
        let real_dir = tmp.path().join("real");
        std::fs::create_dir(&real_dir).unwrap();
        let link = tmp.path().join("link");
        symlink(&real_dir, &link).unwrap();
        assert!(target_is_dir(&link));
    }

    #[test]
    fn follows_symlink_to_file_returns_false() {
        let tmp = tempdir().unwrap();
        let real_file = tmp.path().join("f");
        std::fs::File::create(&real_file).unwrap();
        let link = tmp.path().join("link");
        symlink(&real_file, &link).unwrap();
        assert!(!target_is_dir(&link));
    }

    #[test]
    fn broken_symlink_returns_false() {
        let tmp = tempdir().unwrap();
        let link = tmp.path().join("link");
        symlink(tmp.path().join("does-not-exist"), &link).unwrap();
        assert!(!target_is_dir(&link));
    }
}

#[cfg(test)]
mod still_tests {
    use super::*;

    /// By its number where the disk gives one, else by its size and time.
    #[test]
    fn a_file_written_to_is_still_that_file_where_the_disk_can_tell() {
        let made = SystemTime::UNIX_EPOCH;
        let of = |number: Option<u64>, size| Entry {
            path: "/f".into(),
            name: "f".into(),
            kind: EntryKind::File,
            size,
            mtime: made,
            id: number.map(|number| FileId {
                disk: 1,
                number,
                made,
            }),
            disk: Some(1),
            away: false,
        };
        assert!(of(Some(1), 9).is_still(&of(Some(1), 5)), "written to");
        assert!(!of(Some(2), 5).is_still(&of(Some(1), 5)), "another file");
        assert!(of(None, 5).is_still(&of(None, 5)), "left alone");
        assert!(!of(None, 9).is_still(&of(None, 5)), "it can't be told");
        assert!(!of(None, 5).is_still(&of(Some(1), 9)), "nor here");
        let folder = Entry {
            kind: EntryKind::Dir,
            ..of(Some(1), 5)
        };
        assert!(!folder.is_still(&of(Some(1), 5)), "a folder by now");
    }
}

#[cfg(test)]
mod file_id_tests {
    use super::*;

    fn of(at: &Path) -> Option<FileId> {
        FileId::of(at, &std::fs::symlink_metadata(at).unwrap())
    }

    /// Two files that are there at once are two, and a link is itself, not what it leads
    /// to. Each keeps being the file it was as it is written to and renamed.
    #[test]
    fn a_file_is_told_from_another_and_a_link_from_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name| dir.path().join(name);
        for name in ["one", "two"] {
            std::fs::write(at(name), name).unwrap();
        }
        std::os::unix::fs::symlink("one", at("link")).unwrap();
        let [one, two, link] = ["one", "two", "link"].map(|name| of(&at(name)).unwrap());
        assert!(one != two && one != link);
        std::fs::write(at("one"), "more").unwrap();
        std::fs::rename(at("one"), at("three")).unwrap();
        assert_eq!(of(&at("three")), Some(one));
    }

    /// As some disks over the network don't, macOS's `/dev` doesn't say when a file was
    /// made. The number alone may be given again.
    #[test]
    #[cfg(target_os = "macos")]
    fn a_file_whose_disk_does_not_say_when_it_was_made_can_not_be_told() {
        assert_eq!(of(Path::new("/dev/null")), None);
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(of(file.path()).is_some());
    }
}

#[cfg(test)]
#[cfg(target_os = "macos")]
mod fat_disk_tests {
    use super::*;

    /// A disk image of a kind that has no numbers of its own for its files, let go when this
    /// drops.
    struct Disk {
        at: PathBuf,
        _tmp: tempfile::TempDir,
    }

    impl Disk {
        fn new(kind: &str) -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let (image, at) = (tmp.path().join("i.sparseimage"), tmp.path().join("disk"));
            std::fs::create_dir(&at).unwrap();
            let make = ["create", "-quiet", "-size", "40m", "-type", "SPARSE", "-fs"];
            hdiutil(&[&make[..], &[kind]].concat(), &image);
            let on = at.to_str().unwrap();
            hdiutil(
                &["attach", "-quiet", "-nobrowse", "-mountpoint", on],
                &image,
            );
            Self { at, _tmp: tmp }
        }
    }

    impl Drop for Disk {
        fn drop(&mut self) {
            hdiutil(&["detach", "-quiet", "-force"], &self.at);
        }
    }

    fn hdiutil(args: &[&str], on: &Path) {
        use crate::fork_lock::Fork as _;
        let mut hdiutil = std::process::Command::new("hdiutil");
        let done = hdiutil.args(args).arg(on).fork_status();
        assert!(done.unwrap().success(), "hdiutil {args:?}");
    }

    /// macOS numbers a file there by where its bytes begin, so a save in place gives it
    /// another number, and so does the first byte in an empty one.
    #[test]
    #[ignore = "mounts two disk images"]
    fn a_file_saved_in_place_on_a_fat_disk_is_still_the_one_asked_about() {
        for kind in ["ExFAT", "MS-DOS"] {
            let disk = Disk::new(kind);
            for held in ["", "mine"] {
                let at = disk.at.join(format!("y{}.txt", held.len()));
                std::fs::write(&at, held).unwrap();
                let seen = AsSeen::now(&at).unwrap();
                std::fs::write(&at, "mine, and longer".repeat(5000)).unwrap();
                assert_eq!(seen.another_at(&at), None, "{kind}, {held:?}");
                std::fs::remove_file(&at).unwrap();
                std::fs::create_dir(&at).unwrap();
                assert!(seen.another_at(&at).is_some(), "{kind}, {held:?}: a folder");
            }
        }
    }
}

#[cfg(test)]
mod as_seen_tests {
    use super::*;

    /// Two files of one checkout may be made at one time: only where the numbers move does
    /// that make one of them.
    #[test]
    fn another_number_is_another_file_but_where_the_numbers_move() {
        let made = |secs| SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        let of = |number, secs| FileId {
            disk: 1,
            number,
            made: made(secs),
        };
        let was = of(9, 100);
        for (now, fixed, moving) in [
            (of(9, 100), true, true),
            (of(9, 90), true, true),
            (of(9, 110), false, false),
            (of(13, 100), false, true),
            (of(13, 90), false, false),
            (of(13, 110), false, false),
        ] {
            assert_eq!(was.may_be(now, || false), fixed, "{now:?}");
            assert_eq!(was.may_be(now, || true), moving, "{now:?}, where they move");
        }
    }

    /// Where the disk doesn't say when a file was made, its kind and its disk still tell.
    #[test]
    fn a_disk_that_tells_little_still_tells_a_folder_and_another_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let at = tmp.path().join("y");
        std::fs::write(&at, "mine").unwrap();
        let seen = AsSeen {
            id: None,
            ..AsSeen::now(&at).unwrap()
        };
        assert_eq!(seen.another_at(&at), None);
        let elsewhere = AsSeen {
            disk: seen.disk.map(|disk| disk + 1),
            ..seen
        };
        assert!(elsewhere.another_at(&at).is_some(), "another disk");
        std::fs::remove_file(&at).unwrap();
        assert_eq!(seen.another_at(&at), None, "nothing there says so itself");
        std::fs::create_dir(&at).unwrap();
        assert!(seen.another_at(&at).is_some(), "a folder");
    }
}
