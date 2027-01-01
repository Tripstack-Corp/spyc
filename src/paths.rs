//! Path expansion: `~` and `$VAR` / `${VAR}` substitution, and the canonical
//! forms paths are compared in.
//!
//! Scoped deliberately narrow — we do *not* try to emulate `sh -c`. Anyone
//! who needs more power can invoke the shell (`$`, `!`). This just makes
//! jump targets ergonomic (`~/src`, `$HOME/bin`).

use std::path::PathBuf;
use std::time::Duration;

/// How long a start waits for the disk of a folder it is to be in.
pub const QUICK: Duration = Duration::from_millis(300);

/// The folder spyc is started in, asked once. macOS's `getcwd` looks at the
/// folder it names: where that disk doesn't answer, the one the shell says
/// (`$PWD`) is it.
pub fn start_dir() -> std::io::Result<PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| start_dir_by(std::env::current_dir, QUICK, std::env::var_os("PWD")).ok())
        .clone()
        .ok_or_else(|| std::io::Error::other("the folder spyc is in can't be told"))
}

fn start_dir_by(
    getcwd: impl FnOnce() -> std::io::Result<PathBuf> + Send + 'static,
    wait: Duration,
    pwd: Option<std::ffi::OsString>,
) -> std::io::Result<PathBuf> {
    asked_within(wait, getcwd).unwrap_or_else(|e| {
        let pwd = pwd.map(PathBuf::from).filter(|dir| dir.is_absolute());
        pwd.ok_or(e)
    })
}

/// Whether `dir` is a folder, by a disk that answers within `wait`.
pub fn is_there_within(wait: Duration, dir: &std::path::Path) -> bool {
    let dir = dir.to_path_buf();
    asked_within(wait, move || crate::fs::folder_is_there(&dir)).unwrap_or(false)
}

/// What `ask` says, on a thread of its own, if it does within `wait`.
fn asked_within<T: Send + 'static>(
    wait: Duration,
    ask: impl FnOnce() -> T + Send + 'static,
) -> std::io::Result<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    let work = move || {
        let _ = tx.send(ask());
    };
    crate::threads::refusable(std::thread::Builder::new()).spawn(work)?;
    let said = rx.recv_timeout(wait);
    said.map_err(|_| std::io::ErrorKind::TimedOut.into())
}

/// Expand `~` at the start and `$VAR` / `${VAR}` everywhere, then return
/// the result as a `PathBuf`.
///
/// - `~` at the very start expands to `$HOME` (followed by `/rest` if any).
///   `~user` names *another* user's home, which we don't resolve, so it is
///   left verbatim rather than mangled into `$HOME/user`.
/// - `$VAR` and `${VAR}` expand to the corresponding environment value;
///   unset vars are left as-is so the user sees what they typed.
pub fn expand(input: &str) -> PathBuf {
    expand_with(input, home().as_deref(), crate::envset::var)
}

/// `~` and `~/rest` as [`expand`] reads them, any `$VAR` left as printed: for
/// a path read from a program's output, which no shell has expanded.
pub fn expand_tilde(printed: &str) -> PathBuf {
    PathBuf::from(shellexpand::tilde_with_context(printed, home).into_owned())
}

fn home() -> Option<String> {
    // Prefer the `envset` overlay for HOME (the same source used for every
    // other variable via the `lookup` below), falling back to the process
    // environment — otherwise an overridden HOME applied everywhere else was
    // silently ignored by tilde expansion.
    crate::envset::var("HOME")
        .or_else(|| std::env::var_os("HOME").map(|h| h.to_string_lossy().into_owned()))
        // An empty HOME can't name a directory; treat it as unset so `~` is
        // left verbatim (matching how an unset `$VAR` is handled, and the same
        // guard `display_tilde` applies on the way back out) rather than
        // expanding `~/foo` to the relative `foo`.
        .filter(|h| !h.is_empty())
}

/// Pure variant of `expand` that takes the HOME value and an env
/// lookup function as parameters. Tests use this directly so they
/// don't need to mutate the process-global env.
///
/// `shellexpand` does the parsing. It is driven through the `*_with_context`
/// API rather than the convenience wrappers because HOME and every other
/// variable must come from the `envset` overlay (`:setenv`), not from the
/// process environment or the `dirs` crate.
fn expand_with(
    input: &str,
    home: Option<&str>,
    lookup: impl Fn(&str) -> Option<String>,
) -> PathBuf {
    // `_no_errors` because our lookup is infallible: a miss is `None`, which
    // shellexpand renders as the original `$VAR` text — the documented
    // "unset vars are left as-is" behaviour, not an error.
    PathBuf::from(shellexpand::full_with_context_no_errors(input, || home, lookup).into_owned())
}

/// Inverse of [`expand`]'s tilde step, for *display*: if `path` starts with `$HOME`,
/// replace that prefix with `~`. Otherwise return the path verbatim.
///
/// Matches at directory boundaries so `/Users/xx` is not rewritten
/// when `$HOME` is `/Users/x`.
pub fn display_tilde(path: &std::path::Path) -> String {
    if let Some(far) = crate::remote::far_path::shown(path) {
        return far;
    }
    let s = path.to_string_lossy();
    let Some(home) = std::env::var_os("HOME") else {
        return s.into_owned();
    };
    let home = home.to_string_lossy();
    if home.is_empty() {
        return s.into_owned();
    }
    let home = home.trim_end_matches('/');
    if let Some(rest) = s.strip_prefix(home) {
        if rest.is_empty() {
            return "~".to_string();
        }
        if rest.starts_with('/') {
            return format!("~{rest}");
        }
    }
    s.into_owned()
}

/// Whether `candidate` resolves to `root` or somewhere inside it.
///
/// `None` when either side can't be canonicalized, because that question has
/// two right answers and only the caller knows which it wants. A reader
/// checking a path the user typed can fall back to a literal compare — a
/// non-existent path fails at `open` anyway. An *extractor* cannot: its
/// destination doesn't exist yet by definition, and a lexical compare on an
/// unresolved path is what let a symlink chain out of the archive staging root
/// (`starts_with` is happy to call `root/x/..` contained). Callers that must
/// judge a path which doesn't exist yet resolve its parent first and ask about
/// that.
///
/// Canonical on both sides so a symlinked root doesn't false-reject, and
/// component-wise via `starts_with` so `/a/bc` is not inside `/a/b`.
pub fn canonical_contains(root: &std::path::Path, candidate: &std::path::Path) -> Option<bool> {
    let root = std::fs::canonicalize(root).ok()?;
    let candidate = std::fs::canonicalize(candidate).ok()?;
    Some(candidate == root || candidate.starts_with(&root))
}

/// The canonical form of a path that may run on past a file into a mounted
/// archive (`/src/pkg.zip/a/b`): the form a mount is keyed by, and the form
/// a listing row's path already has.
///
/// The deepest existing directory on the path is canonicalized, so a symlink
/// or `..` on the way there resolves as `chdir` resolves it. What follows,
/// a file and the places inside it, is normalized lexically: spyc follows no
/// link inside a mount, and the OS may refuse a `..` that follows a file.
/// A relative path, or one with no directory the OS can resolve, comes back
/// as given.
pub fn canonical_mount_path(path: &std::path::Path) -> PathBuf {
    use std::path::Component;
    if !path.is_absolute() {
        return path.to_path_buf();
    }
    let Some(dir) = path.ancestors().find(|a| a.is_dir()) else {
        return path.to_path_buf();
    };
    let (Ok(mut out), Ok(rest)) = (std::fs::canonicalize(dir), path.strip_prefix(dir)) else {
        return path.to_path_buf();
    };
    for part in rest.components() {
        match part {
            Component::Normal(name) => out.push(name),
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    out
}

/// Where spyc runs from: the path it was started by, which the next install
/// writes or, for a link, points at the new one (#2365). Where that can't be
/// told, Linux names a replaced binary `<path> (deleted)`.
pub fn installed_spyc() -> anyhow::Result<PathBuf> {
    use anyhow::Context as _;
    let exe = spyc_jar::started_by::path().context("where spyc runs from")?;
    Ok(exe
        .to_str()
        .and_then(|s| s.strip_suffix(" (deleted)"))
        .map_or(exe.clone(), PathBuf::from))
}

#[cfg(test)]
mod containment_tests {
    use super::canonical_contains;

    #[test]
    fn a_path_inside_the_root_is_contained() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let inner = tmp.path().join("a/b");
        std::fs::create_dir_all(&inner).expect("mkdir");
        assert_eq!(canonical_contains(tmp.path(), &inner), Some(true));
        assert_eq!(canonical_contains(tmp.path(), tmp.path()), Some(true));
    }

    #[test]
    fn a_sibling_sharing_a_name_prefix_is_not_contained() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("b");
        let sibling = tmp.path().join("bc");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::create_dir_all(&sibling).expect("mkdir");
        assert_eq!(canonical_contains(&root, &sibling), Some(false));
    }

    /// The property the archive extractor depends on: a `..` that climbs out is
    /// caught even though the unresolved path lexically starts with the root.
    #[test]
    fn a_symlink_climbing_out_is_not_contained() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("root");
        std::fs::create_dir_all(root.join("d")).expect("mkdir");
        std::fs::create_dir_all(tmp.path().join("outside")).expect("mkdir");
        #[cfg(unix)]
        std::os::unix::fs::symlink("../../outside", root.join("d/out")).expect("symlink");
        #[cfg(unix)]
        {
            let escaped = root.join("d/out");
            assert!(escaped.starts_with(&root), "lexically it looks contained");
            assert_eq!(canonical_contains(&root, &escaped), Some(false));
        }
    }

    #[test]
    fn an_unresolvable_path_is_none_not_a_guess() {
        let tmp = tempfile::tempdir().expect("tempdir");
        assert_eq!(
            canonical_contains(tmp.path(), &tmp.path().join("does/not/exist")),
            None
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `spyc attach` starts the session's spyc elsewhere when the folder it had
    /// doesn't answer, and that spyc says what it waits for.
    #[test]
    fn a_folder_that_doesnt_answer_in_time_is_none_to_start_in() {
        let tmp = tempfile::tempdir().unwrap();
        let long = std::time::Duration::from_secs(600);
        assert!(super::is_there_within(long, tmp.path()));
        assert!(!super::is_there_within(long, &tmp.path().join("gone")));
        let slow = crate::fs::read_watch::ReadWatch::holding_looks(tmp.path());
        assert!(!super::is_there_within(
            std::time::Duration::ZERO,
            tmp.path()
        ));
        assert_eq!(slow.reads_on_this_thread(), 0);
    }

    /// macOS's `getcwd` looks at the folder it names: a start on a disk that
    /// doesn't answer goes by what the shell says, and one with no such word
    /// can't tell.
    #[test]
    fn a_start_in_a_folder_that_doesnt_answer_goes_by_the_shells_word() {
        let caller = std::thread::current().id();
        let silent = || {
            let (gate, held) = std::sync::mpsc::channel::<()>();
            let ask = move || {
                assert_ne!(std::thread::current().id(), caller, "the start waits");
                let _ = held.recv();
                Ok(PathBuf::from("/late"))
            };
            (gate, ask)
        };
        let said = |pwd: Option<&str>| {
            let (_gate, ask) = silent();
            super::start_dir_by(ask, std::time::Duration::ZERO, pwd.map(Into::into)).ok()
        };
        assert_eq!(said(Some("/w/two")), Some(PathBuf::from("/w/two")));
        assert_eq!(said(Some("two")), None, "not an absolute path");
        assert_eq!(said(None), None);
        let here = super::start_dir_by(
            || Ok(PathBuf::from("/w/one")),
            std::time::Duration::from_secs(600),
            Some("/w/two".into()),
        );
        assert_eq!(here.unwrap(), PathBuf::from("/w/one"), "it answers");
    }

    /// [`expand`] would make one `$` of a `$$`.
    #[test]
    fn a_printed_path_keeps_its_dollars() {
        crate::envset::set("HOME", "/h");
        crate::envset::set("LAMBDA", "x");
        for (printed, path) in [
            ("~/out/Outer$$LAMBDA.class", "/h/out/Outer$$LAMBDA.class"),
            ("out/${LAMBDA}/$LAMBDA", "out/${LAMBDA}/$LAMBDA"),
            ("~other/x", "~other/x"),
        ] {
            assert_eq!(expand_tilde(printed), PathBuf::from(path), "{printed}");
        }
    }

    #[test]
    fn display_tilde_collapses_home_prefix() {
        if std::env::var_os("HOME").is_none() {
            return;
        }
        let home = std::env::var("HOME").unwrap();
        assert_eq!(
            display_tilde(&PathBuf::from(format!("{home}/src/spyc"))),
            "~/src/spyc"
        );
        assert_eq!(display_tilde(&PathBuf::from(&home)), "~");
    }

    #[test]
    fn display_tilde_only_at_directory_boundary() {
        if std::env::var_os("HOME").is_none() {
            return;
        }
        let home = std::env::var("HOME").unwrap();
        // A sibling directory whose name starts with HOME's basename
        // must NOT be rewritten.
        let sibling = format!("{home}_other/foo");
        assert_eq!(display_tilde(&PathBuf::from(&sibling)), sibling);
    }

    #[test]
    fn display_tilde_passes_through_non_home_paths() {
        assert_eq!(display_tilde(&PathBuf::from("/etc/hosts")), "/etc/hosts");
    }

    #[test]
    fn tilde_alone_expands_to_home() {
        // Guard against hosts where HOME is not set.
        if std::env::var_os("HOME").is_none() {
            return;
        }
        let home = std::env::var("HOME").unwrap();
        assert_eq!(expand("~"), PathBuf::from(home));
    }

    #[test]
    fn tilde_with_subpath() {
        if std::env::var_os("HOME").is_none() {
            return;
        }
        let home = std::env::var("HOME").unwrap();
        assert_eq!(
            expand("~/foo/bar"),
            PathBuf::from(format!("{home}/foo/bar"))
        );
    }

    #[test]
    fn tilde_user_is_left_verbatim_not_mangled() {
        // `~user` names another user's home, which we don't resolve — it must
        // be returned unchanged, never rewritten to `$HOME/user`.
        // (Asserted through `expand_with` rather than the former private
        // `expand_tilde` helper, which shellexpand replaced; same expectations.)
        let no_vars = |_: &str| -> Option<String> { None };
        let expand = |s: &str| expand_with(s, Some("/home/me"), no_vars);
        assert_eq!(expand("~alice/foo"), PathBuf::from("~alice/foo"));
        assert_eq!(expand("~root"), PathBuf::from("~root"));
        // Bare `~` and `~/…` still expand.
        assert_eq!(expand("~"), PathBuf::from("/home/me"));
        assert_eq!(expand("~/foo"), PathBuf::from("/home/me/foo"));
    }

    #[test]
    fn empty_home_leaves_tilde_verbatim() {
        // An empty HOME can't name a directory. Leaving `~/foo` alone matches
        // the unset-var rule (the user sees what they typed); expanding it
        // would silently produce the *relative* path `foo`.
        let no_vars = |_: &str| -> Option<String> { None };
        assert_eq!(expand_with("~/foo", None, no_vars), PathBuf::from("~/foo"));
    }

    #[test]
    fn env_var_brace_form() {
        let lookup = |name: &str| -> Option<String> {
            (name == "BRACE").then(|| "/tmp/spyc-brace".to_string())
        };
        assert_eq!(
            expand_with("${BRACE}/sub", None, lookup),
            PathBuf::from("/tmp/spyc-brace/sub")
        );
    }

    #[test]
    fn env_var_bare_form() {
        let lookup = |name: &str| -> Option<String> {
            (name == "BARE").then(|| "/tmp/spyc-bare".to_string())
        };
        assert_eq!(
            expand_with("$BARE/x", None, lookup),
            PathBuf::from("/tmp/spyc-bare/x")
        );
    }

    #[test]
    fn unset_var_passes_through() {
        // Lookup returns None for every name — the literal `$VAR` form
        // must survive verbatim.
        let lookup = |_: &str| -> Option<String> { None };
        assert_eq!(
            expand_with("/prefix/$NEVER_SET/suffix", None, lookup),
            PathBuf::from("/prefix/$NEVER_SET/suffix")
        );
    }

    #[test]
    fn lone_dollar_preserved() {
        assert_eq!(expand("price-$-5"), PathBuf::from("price-$-5"));
    }

    #[test]
    fn literal_without_expansion() {
        assert_eq!(expand("/a/b/c"), PathBuf::from("/a/b/c"));
    }
}
