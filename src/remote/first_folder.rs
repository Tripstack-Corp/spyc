//! Which of some folders a host's user can go into (#2182): asked before a tab
//! starts there, so that one whose folder has gone starts in the next best.

use std::fmt::Write as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::Link;

/// The start of the line that answers.
const ANSWER: &str = "goes in ";

/// The place in `folders` of the first one the user there can go into. `None`
/// for none of them, and for a host that gives no answer: the start itself then
/// says what is wrong. Blocks.
pub fn first_entered(link: &Link, folders: &[PathBuf]) -> Option<usize> {
    let ran = link
        .run_script(&script(folders), b"", "looking for the tab's folder")
        .ok()?;
    let told = ran.out.lines().find_map(|line| line.strip_prefix(ANSWER))?;
    told.trim().parse().ok().filter(|at| *at < folders.len())
}

/// The script that tries each, with no `'`, which [`Link::run_script`] takes none
/// of. `-P` takes a `..` as the system does, which is how
/// the tab's program is put there.
fn script(folders: &[PathBuf]) -> String {
    let mut script = String::new();
    for (at, folder) in folders.iter().enumerate() {
        let _ = write!(
            script,
            "d=$(printf \"{}X\"); cd -P \"${{d%X}}\" 2>/dev/null && {{ echo \"{ANSWER}{at}\"; exit 0; }}; ",
            in_octal(folder)
        );
    }
    script.push_str("exit 0");
    script
}

/// `path` as `printf` is to be given it, each byte by its number, so that no
/// shell reads the name.
fn in_octal(path: &Path) -> String {
    let mut octal = String::new();
    for byte in path.as_os_str().as_bytes() {
        let _ = write!(octal, "\\{byte:03o}");
    }
    octal
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork_lock::Fork as _;

    fn told(folders: &[PathBuf]) -> String {
        assert!(
            !script(folders).contains('\''),
            "ssh is given no such script"
        );
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", &script(folders)])
            .fork_output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    }

    #[test]
    fn the_first_folder_that_can_be_entered_is_told_whatever_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone");
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        for name in [
            "a b",
            "it's",
            "two\nlines",
            "ends\n",
            "-P",
            "$(id)",
            "%s\\n",
        ] {
            let there = dir.path().join(name);
            std::fs::create_dir(&there).unwrap();
            let folders = [gone.clone(), file.clone(), there, dir.path().into()];
            assert_eq!(told(&folders), "goes in 2\n", "{name:?}");
        }
        assert_eq!(told(&[gone, file]), "", "none of them");
    }

    /// macOS's file system takes no such name.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_name_that_isnt_utf_8_is_told_too() {
        let dir = tempfile::tempdir().unwrap();
        let there = dir.path().join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
        std::fs::create_dir(&there).unwrap();
        assert_eq!(told(&[there]), "goes in 0\n");
    }
}
