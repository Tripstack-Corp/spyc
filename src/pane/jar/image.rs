//! Which program image a jar's process runs, as the kernel says it: what
//! tells a jar that never took an upgrade from one that did and says nothing
//! (#1962). An `exec` keeps the process, so the one the tab knows its jar as is
//! looked at before the upgrade and after, whether the jar answers or not.
//!
//! Linux reads `/proc/<pid>/exe`, which reaches the running file itself, a
//! deleted one too. macOS gives a path (`proc_pidpath`, through `libproc`), and
//! the file there is looked at: with none there, it can't be told. Nowhere else
//! can it be.

use std::path::{Path, PathBuf};

use super::JarProcess;

/// A file by its device and inode.
type FileId = (u64, u64);

/// What a jar's process runs after an upgrade was asked, against what it ran
/// before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runs {
    /// What it ran before: it hasn't taken the upgrade.
    Old,
    /// The binary the upgrade named.
    New,
    /// It can't be told: the process has gone, its image can't be read, or it
    /// is neither file, as a jar with a store of its own runs a copy.
    Unknown,
}

/// The image a jar's process ran when it was looked at.
#[derive(Debug, Clone, Copy)]
pub struct Image {
    jar: JarProcess,
    file: FileId,
}

impl Image {
    /// The image `jar` runs now, if it is known and can be read.
    pub fn of_jar(jar: Option<JarProcess>) -> Option<Self> {
        let jar = jar?;
        let file = running(jar)?;
        Some(Self { jar, file })
    }
}

/// The name of the store entry whose binary `jar` runs, by the running file's
/// path: which build a jar that can't be asked is. The name of whatever
/// directory it is in, when that is no store's; a deleted file keeps its own.
pub fn entry_of(jar: Option<JarProcess>) -> Option<String> {
    let jar = jar?;
    let file = path_of(jar.pid)?;
    let entry = file.parent()?.file_name()?.to_string_lossy().into_owned();
    super::runs(jar).then_some(entry)
}

/// The path of the file process `pid` runs, every link resolved; on Linux a
/// deleted one's ends in ` (deleted)`. Blocks no longer than the kernel does.
pub fn path_of(pid: u32) -> Option<PathBuf> {
    let exe = exe(pid)?;
    // Linux's is a link to the file. macOS's is the file's own path, where a
    // link found now was put since and leads to another file.
    if cfg!(target_os = "linux") {
        exe.read_link().ok()
    } else {
        Some(exe)
    }
}

/// What the jar's process runs now, `before` being what it ran when it was
/// asked to upgrade to `named`.
pub fn runs(before: Option<Image>, named: &Path) -> Runs {
    let Some(before) = before else {
        return Runs::Unknown;
    };
    match running(before.jar) {
        Some(now) if file_at(named) == Some(now) => Runs::New,
        Some(now) if now == before.file => Runs::Old,
        _ => Runs::Unknown,
    }
}

fn file_at(path: &Path) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    let meta = path.metadata().ok()?;
    Some((meta.dev(), meta.ino()))
}

/// The file `jar` runs, while its process is the one its start names: a pid
/// reused since runs a file of another's.
fn running(jar: JarProcess) -> Option<FileId> {
    file_at(&exe(jar.pid)?).filter(|_| super::runs(jar))
}

/// A path to the file process `pid` runs.
#[cfg(target_os = "linux")]
#[allow(clippy::unnecessary_wraps)] // macOS's can fail.
fn exe(pid: u32) -> Option<PathBuf> {
    Some(PathBuf::from(format!("/proc/{pid}/exe")))
}

/// A path to the file process `pid` runs.
#[cfg(target_os = "macos")]
pub(in crate::pane) fn exe(pid: u32) -> Option<PathBuf> {
    let pid = i32::try_from(pid).ok()?;
    libproc::proc_pid::pidpath(pid).ok().map(PathBuf::from)
}

/// A path to the file process `pid` runs.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const fn exe(_pid: u32) -> Option<PathBuf> {
    None
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use crate::fork_lock::Fork;

    fn image_of(pid: u32) -> Option<Image> {
        Image::of_jar(super::super::process_of(pid))
    }

    fn own() -> (Image, PathBuf) {
        let path = std::env::current_exe().expect("this test's binary");
        (image_of(std::process::id()).expect("its image"), path)
    }

    #[test]
    fn a_process_running_what_it_ran_before_has_not_taken_the_upgrade() {
        let (before, _) = own();
        assert_eq!(runs(Some(before), Path::new("/bin/sh")), Runs::Old);
        assert_eq!(runs(Some(before), Path::new("/nowhere")), Runs::Old);
    }

    #[test]
    fn a_process_is_known_by_the_directory_its_file_is_in() {
        let (_, path) = own();
        let dir = path.parent().unwrap().file_name().unwrap();
        let of = |pid| entry_of(super::super::process_of(pid));
        assert_eq!(of(std::process::id()).as_deref(), dir.to_str());
        assert_eq!(entry_of(None), None);
    }

    #[test]
    fn a_process_running_the_named_file_has_taken_it() {
        let (now, path) = own();
        let before = Image {
            file: (now.file.0, now.file.1 + 1),
            ..now
        };
        assert_eq!(runs(Some(before), &path), Runs::New);
        assert_eq!(
            runs(Some(now), &path),
            Runs::New,
            "a jar that ran the named file already is never said to be on its old build"
        );
    }

    #[test]
    fn neither_file_no_process_or_no_look_before_cant_be_told() {
        let (now, _) = own();
        let before = Image {
            file: (now.file.0, now.file.1 + 1),
            ..now
        };
        assert_eq!(runs(Some(before), Path::new("/nowhere")), Runs::Unknown);
        assert_eq!(runs(None, Path::new("/bin/sh")), Runs::Unknown);
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .fork_spawn()
            .expect("spawn sleep");
        let before = image_of(child.id()).expect("a live child's image");
        assert_eq!(runs(Some(before), Path::new("/nowhere")), Runs::Old);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(runs(Some(before), Path::new("/nowhere")), Runs::Unknown);
    }

    /// A pid whose process started at another time than the jar's is a pid
    /// reused, or one of another pid namespace.
    #[test]
    fn a_process_that_isnt_the_jars_by_its_start_cant_be_told() {
        let (own, _) = own();
        let mut other = own.jar;
        other.started -= 1000;
        other.exact = crate::proc_group::Exact::NONE;
        assert!(Image::of_jar(Some(other)).is_none());
        let before = Image { jar: other, ..own };
        assert_eq!(runs(Some(before), Path::new("/nowhere")), Runs::Unknown);
        assert!(Image::of_jar(None).is_none());
    }
}
