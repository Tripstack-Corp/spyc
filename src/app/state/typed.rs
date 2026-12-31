//! What a path typed at `:cd`, `J` or `^a C` names (#2182): in a column that is
//! here a path of this machine's, and in one that is on a host one of that
//! host's. A leading colon names this machine from either, and `./` in front
//! makes a name of whatever follows. Pure: a home there is the host's to say, so
//! `~` goes to it as it is.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use super::AppState;
use crate::remote::far_path;

/// Where a typed path is.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::app) enum TypedPath {
    Here(PathBuf),
    /// On the host of the column: whole, or from `~`.
    There {
        host: String,
        path: PathBuf,
    },
}

/// The path after the colon that names this machine. In a column that is here
/// (not `far`) `:x` is the name it looks like, as there `x` needs no colon.
pub(in crate::app) fn after_the_colon(typed: &str, far: bool) -> Option<&str> {
    let rest = typed.strip_prefix(':')?;
    (far || rest.is_empty() || rest.starts_with(['/', '~', '$'])).then_some(rest)
}

/// The variable that `part` of a path begins with, as it is written.
fn variable(part: &str) -> Option<&str> {
    let after = part.strip_prefix('$')?;
    let name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let len = match after.strip_prefix('{') {
        Some(braced) => braced.find('}')? + 2,
        None => after.find(|c| !name(c)).unwrap_or(after.len()),
    };
    let first = after.trim_start_matches('{').chars().next()?;
    (name(first) && !first.is_ascii_digit()).then(|| &part[..=len])
}

/// Why `host` isn't asked for `path`: it holds what would have to be
/// expanded there, or here. What follows a `./` in front is a name.
pub(in crate::app) fn unexpandable(host: &str, path: &str) -> Option<String> {
    let shown = spyc_jar::clean::seen;
    let host = shown(host);
    let path = path.strip_prefix("./").map_or(path, past_the_first);
    let first = path.split('/').next().unwrap_or_default();
    if first.len() > 1 && first.starts_with('~') {
        let user = shown(first);
        return Some(format!(
            "spyc can't tell where {user} is on {host}: type the path in full"
        ));
    }
    let var = path.split('/').find_map(variable)?;
    Some(format!(
        "{var} is a variable of this machine: type the path on {host} in full"
    ))
}

/// What follows the first name of `path`, from its `/` on.
fn past_the_first(path: &str) -> &str {
    path.find('/').map_or("", |at| &path[at..])
}

impl AppState {
    /// `typed` as a path of this machine's: with its leading colon, or without
    /// one. From a column on a host a relative one after the colon starts from
    /// the last folder here.
    pub(in crate::app) fn path_here(&self, typed: &str) -> PathBuf {
        let far = far_path::is_far(self.asked_dir());
        let path = match after_the_colon(typed, far) {
            None => return self.as_typed(crate::paths::expand(typed)),
            Some("") => crate::paths::expand("~"),
            Some(rest) => crate::paths::expand(rest),
        };
        if far {
            self.asked_local_dir().join(path)
        } else {
            self.as_typed(path)
        }
    }

    /// Where `typed` is. The error says why a host isn't asked for it.
    pub(in crate::app) fn path_typed(&self, typed: &str) -> Result<TypedPath, String> {
        let dir = self.asked_dir();
        if !far_path::is_far(dir) || typed.starts_with(':') {
            return Ok(TypedPath::Here(self.path_here(typed)));
        }
        let Some((host, dir)) = far_path::split(dir) else {
            return Err("this list names no host".into());
        };
        let of_home = typed == "~" || typed.starts_with("~/");
        // The names of the folder in view, and those in the list, are what they
        // are, whatever they look like.
        let in_view = dir.to_str().and_then(|dir| {
            let dir = dir.trim_end_matches('/');
            typed.strip_prefix(dir)
        });
        let from_view = in_view.and_then(|rest| rest.strip_prefix('/'));
        let rest = from_view.unwrap_or(typed);
        let looked_at = if in_view == Some("") {
            ""
        } else if !of_home && self.lists_first_of(Path::new(rest)) {
            past_the_first(rest.trim_start_matches("./"))
        } else {
            rest
        };
        if let Some(why) = unexpandable(host, looked_at) {
            return Err(why);
        }
        let path = if of_home {
            PathBuf::from(typed)
        } else {
            dir.join(typed)
        };
        let host = host.to_string();
        Ok(TypedPath::There { host, path })
    }

    /// Whether the folder the user works in lists the first name of `path`, a
    /// relative one.
    pub(in crate::app) fn lists_first_of(&self, path: &Path) -> bool {
        let mut parts = path.components();
        let first = parts.find(|part| *part != Component::CurDir);
        let Some(Component::Normal(first)) = first else {
            return false;
        };
        self.names_in_view().any(|(name, _)| name == first)
    }

    /// The names in the folder the user works in, and whether each is a
    /// folder's, as the column lists them. None once it has gone elsewhere.
    pub(in crate::app) fn names_in_view(&self) -> impl Iterator<Item = (&OsStr, bool)> {
        let listing = &self.col(self.asked_side()).listing;
        let there = listing.dir == self.asked_dir();
        let entries = listing.entries.iter().filter(move |_| there);
        entries.filter_map(|entry| {
            let folder = entry.kind == crate::fs::EntryKind::Dir;
            Some((entry.path.file_name()?, folder))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colon_names_this_machine() {
        for (typed, there, here) in [
            (":", Some(""), Some("")),
            (":~/src", Some("~/src"), Some("~/src")),
            (":/tmp", Some("/tmp"), Some("/tmp")),
            (":$DIR", Some("$DIR"), Some("$DIR")),
            (":x", Some("x"), None),
            ("./:x", None, None),
            ("/tmp", None, None),
            ("box:/srv", None, None),
        ] {
            assert_eq!(after_the_colon(typed, true), there, "{typed}");
            assert_eq!(after_the_colon(typed, false), here, "{typed}");
        }
    }

    #[test]
    fn what_a_host_isnt_asked_for() {
        for (path, names) in [
            ("$HOME", "$HOME"),
            ("$HOME.d/x", "$HOME"),
            ("/srv/${A_1}x/y", "${A_1}"),
            ("~/$A", "$A"),
            ("~bob/x", "~bob"),
            ("./$A/$B", "$B"),
        ] {
            let why = unexpandable("box", path).unwrap_or_default();
            assert!(why.contains(names) && why.contains("box"), "{path}: {why}");
        }
        for path in [
            "",
            "~",
            "~/x",
            "/srv",
            "Outer$Inner",
            "$",
            "$1",
            "a/$(x)",
            "${",
            "${}",
            "x/~bob",
            "./$HOME",
            "./~bob/x",
        ] {
            assert_eq!(unexpandable("box", path), None, "{path}");
        }
    }

    #[test]
    fn a_typed_path_is_the_hosts_unless_a_colon_says_here() {
        let dir = far_path::held("box", Path::new("/srv/$app")).unwrap();
        let state = AppState::test_default(dir);
        for (text, there) in [
            ("", "/srv/$app"),
            ("src", "/srv/$app/src"),
            ("../b", "/srv/$app/../b"),
            ("/etc", "/etc"),
            ("~", "~"),
            ("~/x", "~/x"),
            ("./:x", "/srv/$app/./:x"),
            ("a:b", "/srv/$app/a:b"),
            ("./$x", "/srv/$app/./$x"),
            ("/srv/$app", "/srv/$app"),
            ("/srv/$app/in", "/srv/$app/in"),
            ("two words", "/srv/$app/two words"),
        ] {
            let path = there.into();
            let host = "box".to_string();
            let there = TypedPath::There { host, path };
            assert_eq!(state.path_typed(text), Ok(there), "{text:?}");
        }
        for (text, here) in [(":/tmp", "/tmp"), (":/tmp/a:b", "/tmp/a:b")] {
            let here = TypedPath::Here(here.into());
            assert_eq!(state.path_typed(text), Ok(here), "{text:?}");
        }
        for text in [
            "$HOME",
            "$HOME/x",
            "~other/x",
            "/srv/$app/$x",
            "/srv/$application",
        ] {
            let said = state.path_typed(text).expect_err(text);
            assert!(said.contains("box"), "{said}");
        }
    }

    /// A path in the top of a host names what the list shows there.
    #[test]
    fn a_listed_name_at_the_top_of_a_host_is_one() {
        let top = far_path::held("box", Path::new("/")).unwrap();
        let mut state = AppState::test_default(top.clone());
        let name = "$data".to_string();
        state.cur_mut().listing.entries = vec![crate::fs::Entry {
            path: top.join(&name),
            name,
            kind: crate::fs::EntryKind::Dir,
            size: 0,
            mtime: std::time::SystemTime::UNIX_EPOCH,
            id: None,
            disk: None,
            away: false,
        }];
        for typed in ["$data/in", "/$data/in"] {
            let path = "/$data/in".into();
            let host = "box".to_string();
            assert_eq!(state.path_typed(typed), Ok(TypedPath::There { host, path }));
        }
        assert!(state.path_typed("/$other").is_err());
    }
}
