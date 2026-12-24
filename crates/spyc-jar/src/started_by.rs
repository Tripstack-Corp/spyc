//! The path this process was started by.
//!
//! Linux's `current_exe` reads `/proc/self/exe`, which follows every link and
//! the running file as it is moved: neither is where the next install goes.
//! macOS's keeps the path as it was run, and is read as it is.

use std::path::PathBuf;

/// The path this process was started by, a link in it kept, or where its file
/// is when that can't be told.
///
/// Read once: the first call is made before anything changes directory, since
/// the path may be relative.
pub fn path() -> std::io::Result<PathBuf> {
    static PATH: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    PATH.get_or_init(run_as)
        .clone()
        .map_or_else(std::env::current_exe, Ok)
}

/// The path the kernel was given to run, when this process's file is there.
#[cfg(target_os = "linux")]
fn run_as() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    let given = std::ffi::OsStr::from_bytes(rustix::param::linux_execfn().to_bytes());
    names_the_file(
        &std::env::current_dir().unwrap_or_default().join(given),
        std::path::Path::new("/proc/self/exe"),
    )
}

#[cfg(not(target_os = "linux"))]
const fn run_as() -> Option<PathBuf> {
    None
}

/// `given`, when it is a path an install writes and names `file`: not the
/// loader or an emulator the kernel ran in its place, nor a name in `/proc`
/// or `/dev/fd`, which is the running file whatever is installed.
#[cfg(target_os = "linux")]
fn names_the_file(given: &std::path::Path, file: &std::path::Path) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt as _;
    if !given.is_absolute() || given.starts_with("/proc") || given.starts_with("/dev/fd") {
        return None;
    }
    let (at, runs) = (given.metadata().ok()?, file.metadata().ok()?);
    ((at.dev(), at.ino()) == (runs.dev(), runs.ino())).then(|| given.to_path_buf())
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use super::names_the_file;
    use std::path::Path;

    /// The link's path is kept, and another file's or the running file's name
    /// in `/proc` is none.
    #[test]
    fn only_a_path_that_names_the_running_file_is_kept() {
        let exe = Path::new("/proc/self/exe");
        let own = std::env::current_exe().unwrap();
        let link = std::env::temp_dir().join(format!("started-by-{}", std::process::id()));
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&own, &link).unwrap();
        let kept = names_the_file(&link, exe);
        std::fs::remove_file(&link).unwrap();
        assert_eq!(kept.as_deref(), Some(link.as_path()));
        assert_eq!(names_the_file(&own, exe).as_deref(), Some(own.as_path()));
        assert_eq!(names_the_file(Path::new("/bin/sh"), exe), None);
        assert_eq!(names_the_file(exe, exe), None);
        assert_eq!(names_the_file(Path::new("spyc"), exe), None);
        assert_eq!(names_the_file(&link, exe), None, "nothing is there now");
    }
}
