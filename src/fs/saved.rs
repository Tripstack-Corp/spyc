//! What the user saves from a pager or a pane's scrollback, in a file named for the time.

use std::fs::OpenOptions;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// Save `text` in `dir` as `<kind>_<time>.txt`, or under the next free name: what is
/// there, a link too, is never written over. Where it went.
pub fn save_new(dir: &Path, kind: &str, text: &str) -> io::Result<PathBuf> {
    let now = crate::sysinfo::format_now().replace([' ', ':'], "_");
    let stamp = now.trim_end_matches("_UTC");
    save_as(dir, &format!("{kind}_{stamp}"), text)
}

fn save_as(dir: &Path, stem: &str, text: &str) -> io::Result<PathBuf> {
    let mut n = 1;
    loop {
        let path = dir.join(match n {
            1 => format!("{stem}.txt"),
            n => format!("{stem}-{n}.txt"),
        });
        let file = OpenOptions::new().write(true).create_new(true).open(&path);
        match file {
            Ok(mut file) => return file.write_all(text.as_bytes()).map(|()| path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two in one second, and a file or a link of the user's by that very name.
    #[test]
    fn a_save_takes_the_next_free_name_and_never_writes_over_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        std::fs::write(at("spyc_pane_t.txt"), "mine").unwrap();
        std::os::unix::fs::symlink(at("elsewhere"), at("spyc_pane_t-2.txt")).unwrap();
        for (text, name) in [("one", "spyc_pane_t-3.txt"), ("two", "spyc_pane_t-4.txt")] {
            let saved = save_as(dir.path(), "spyc_pane_t", text).unwrap();
            assert_eq!(saved, at(name));
            assert_eq!(std::fs::read_to_string(saved).unwrap(), text);
        }
        assert_eq!(
            std::fs::read_to_string(at("spyc_pane_t.txt")).unwrap(),
            "mine"
        );
        assert!(!at("elsewhere").exists(), "it was written through the link");
    }
}
