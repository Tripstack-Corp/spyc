//! A path on another host as a column holds it (#2182).
//!
//! It is `ROOT/<host>/<path there>`, and [`ROOT`] is a place under `/dev/null`,
//! which is no folder: whatever here is handed such a path and takes it for a
//! local one finds nothing, makes nothing and changes nothing, so a far file is
//! never mistaken for the file here of the same path. Pure: nothing is asked of
//! a disk or a host.

use std::path::{Component, Path, PathBuf};

// SPYC-TRAP(far-path-root): a far path is held under `/dev/null`, so what
// forgets that it is far fails, and never acts on the file here of the same
// path.
/// What every far path is under.
pub const ROOT: &str = "/dev/null/spyc-remote";

/// `there`, a whole path on `host`, as a column holds it. `None` when `there`
/// isn't whole or `host` can't be a name in a path.
pub fn held(host: &str, there: &Path) -> Option<PathBuf> {
    let one = Path::new(host).components().collect::<Vec<_>>();
    if one != [Component::Normal(host.as_ref())] {
        return None;
    }
    let rest = there.strip_prefix("/").ok()?;
    let mut path = Path::new(ROOT).join(host);
    // An empty one would leave a `/` at the end.
    if !rest.as_os_str().is_empty() {
        path.push(rest);
    }
    Some(path)
}

/// Whether `path` is on another host, or was made of one that is.
pub fn is_far(path: &Path) -> bool {
    path.starts_with(ROOT)
}

/// The host `path` is on and its whole path there, `..` as it stands for the
/// host to follow.
pub fn split(path: &Path) -> Option<(&str, PathBuf)> {
    let mut parts = path.strip_prefix(ROOT).ok()?.components();
    let Component::Normal(host) = parts.next()? else {
        return None;
    };
    Some((host.to_str()?, Path::new("/").join(parts.as_path())))
}

/// `path` as the user is shown it, `host:/path`; `None` for one here. What
/// doesn't show in it is escaped.
pub fn shown(path: &Path) -> Option<String> {
    let (host, there) = split(path)?;
    let named = format!("{host}:{}", there.to_string_lossy());
    Some(spyc_jar::clean::seen(&named))
}

/// `path` as it is copied: `host:/path` for one there, and one here as it is.
///
/// Unlike [`shown`]'s, its characters are its own, so that it leads back. Bytes
/// that aren't UTF-8 are lost, as in a path here: the clipboard holds text.
pub fn copied(path: &Path) -> String {
    split(path).map_or_else(
        || path.display().to_string(),
        |(host, there)| format!("{host}:{}", there.display()),
    )
}

/// Whether `dir` is the top of its host, which nothing is above.
pub fn is_top(dir: &Path) -> bool {
    split(dir).is_some_and(|(_, there)| there == Path::new("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_far_path_is_held_and_split_again() {
        for (there, shows) in [("/home/me/src", "box:/home/me/src"), ("/", "box:/")] {
            let path = held("box", Path::new(there)).unwrap();
            assert_eq!(split(&path), Some(("box", there.into())));
            assert_eq!(shown(&path).as_deref(), Some(shows));
            assert!(is_far(&path));
            assert_eq!(is_top(&path), there == "/");
        }
        assert_eq!(split(Path::new("/home/me")), None);
        assert_eq!(shown(Path::new("/home/me")), None);
        assert!(!is_top(Path::new("/")));
    }

    /// `..` goes to the host, which stops at its own `/`, and never makes
    /// another host or a path here of it.
    #[test]
    fn a_step_up_stays_on_the_host() {
        let dir = held("box", Path::new("/srv")).unwrap();
        let above = dir.join("../../../etc");
        assert_eq!(split(&above), Some(("box", "/srv/../../../etc".into())));
        let odd = Path::new(ROOT).join("../../etc");
        assert_eq!(split(&odd), None);
        assert!(is_far(&odd), "it is still refused as a far one");
    }

    #[test]
    fn what_cant_be_a_host_or_a_whole_path_is_none() {
        for host in ["", ".", "..", "a/b", "/a"] {
            assert_eq!(held(host, Path::new("/x")), None, "{host:?}");
        }
        assert_eq!(held("box", Path::new("x")), None);
        assert_eq!(held("box", Path::new("")), None);
    }

    #[test]
    fn a_copied_path_says_its_host_and_keeps_its_characters() {
        for there in ["/", "/a b/$x", "/a\u{200d}\nb"] {
            let path = held("box", Path::new(there)).unwrap();
            assert_eq!(copied(&path), format!("box:{there}"));
            assert_eq!(copied(Path::new(there)), there);
        }
    }

    #[test]
    fn what_doesnt_show_is_escaped() {
        let path = held("box", Path::new("/a\u{1b}[2J\nb")).unwrap();
        let shown = shown(&path).unwrap();
        assert!(!shown.contains(['\u{1b}', '\n']), "{shown:?}");
    }

    /// Whatever is done here with a far path fails, though the folder of the
    /// same path is here.
    #[test]
    fn nothing_here_is_at_a_far_path() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), "a").unwrap();
        let path = held("box", dir.path()).unwrap();
        assert!(!path.exists() && !path.join("a").exists());
        assert!(std::fs::read_dir(&path).is_err());
        assert!(std::fs::create_dir_all(&path).is_err());
        assert!(std::fs::write(path.join("b"), "b").is_err());
        assert!(std::fs::remove_file(path.join("a")).is_err());
        assert!(std::fs::rename(dir.path().join("a"), path.join("a")).is_err());
    }
}
