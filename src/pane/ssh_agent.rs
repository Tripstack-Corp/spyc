//! The SSH agent a pane's program reaches (#904). A tab's program keeps the
//! environment it started with, and a session outlives the login that
//! started it: once its terminal attaches from a new SSH login, the
//! `SSH_AUTH_SOCK` the program was given names an agent that has gone, and
//! its `git push` fails.
//!
//! So each tab is given a link of its own, `<runtime>/spyc/ssh-agents/<pane
//! id>`, as its `SSH_AUTH_SOCK`, and spyc points it at the agent of the
//! terminal it has now. The pane id is the tab's for good: a restore, a
//! handover, an upgrade and a project's move keep it. `spyc attach NAME`
//! points `<NAME>.session` there at its own terminal's agent before it
//! attaches, and the session's spyc, told a terminal attached, repoints its
//! tabs' links there (`app::proc`).
//!
//! A link only ever names a socket of this user's, under directories no one
//! else can write to, and the links' directory, and the one above it, pass
//! the jars' one ownership check (`jar::place::trusted_dir`). A link's path
//! is a socket's address, so where a tab's id would make it too long, the
//! link is named as the tab's jar's socket is. A closed tab's link goes
//! with it (`app::pane_tabs`), and a link whose tab's jar is gone is removed
//! once a spyc's start settles (`app::orphan_jars`).

use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::Context;

/// Where the links are: beside the jars' sockets.
pub fn links_dir() -> Option<PathBuf> {
    Some(
        super::jar::place::this_users_sessions()
            .parent()?
            .join("ssh-agents"),
    )
}

/// The link a tab's program is given as its `SSH_AUTH_SOCK`: named by the
/// tab's id, or, where that path is longer than a socket's can be, by the
/// first 16 hex digits of the id's SHA-256, as its jar's socket is.
pub fn tab_link(dir: &Path, pane_id: &str) -> PathBuf {
    fitting(dir, pane_id, "")
}

/// The link `spyc attach NAME` points at its terminal's agent, its name
/// shortened as [`tab_link`]'s is.
pub fn session_link(dir: &Path, session: &str) -> PathBuf {
    fitting(dir, session, ".session")
}

/// `dir/<name><suffix>`, or `dir/<short name><suffix>` where that isn't
/// [`fits`].
fn fitting(dir: &Path, name: &str, suffix: &str) -> PathBuf {
    let link = dir.join(format!("{name}{suffix}"));
    if fits(&link) {
        link
    } else {
        dir.join(format!("{}{suffix}", super::jar::place::short_name(name)))
    }
}

/// Whether `path` can be a socket's address: `sun_path` holds 104 bytes on
/// macOS and 108 on Linux, the NUL among them. A link is one, as a program
/// connects to its agent through it.
fn fits(path: &Path) -> bool {
    std::os::unix::net::SocketAddr::from_pathname(path).is_ok()
}

/// The agent `agent` names, checked: a socket of this user's, in a
/// directory none but its owner or root can change, as is every directory
/// above it (one open to others but sticky, as `/tmp` is, aside): whoever
/// can write in any of them could put another agent in its place. Symlinks
/// are followed, so another link of spyc's gives the agent it points at.
pub fn checked(agent: &Path) -> anyhow::Result<PathBuf> {
    let real = std::fs::canonicalize(agent)
        .with_context(|| format!("the SSH agent {} isn't there", agent.display()))?;
    let meta = std::fs::metadata(&real).with_context(|| format!("read {}", real.display()))?;
    anyhow::ensure!(
        meta.file_type().is_socket(),
        "{} isn't a socket",
        real.display()
    );
    let me = rustix::process::getuid().as_raw();
    anyhow::ensure!(
        meta.uid() == me,
        "{} belongs to another user",
        real.display()
    );
    for dir in real.ancestors().skip(1) {
        let dmeta = std::fs::metadata(dir).with_context(|| format!("read {}", dir.display()))?;
        let mode = dmeta.permissions().mode();
        let sticky = mode & 0o1000 != 0;
        anyhow::ensure!(
            (dmeta.uid() == me || dmeta.uid() == 0) && (mode & 0o022 == 0 || sticky),
            "another user could replace the agent in {}",
            dir.display()
        );
    }
    Ok(real)
}

/// Make the links' directory, this user's alone; refuse one that isn't, or
/// one whose directory, the runtime directory's `spyc`, isn't (the jars'
/// one ownership check, `place::trusted_dir`): whoever can write there
/// could move the links away. Nothing is made under a directory refused.
pub fn prepare(dir: &Path) -> anyhow::Result<()> {
    use super::jar::place;
    if let Some(base) = dir.parent()
        && base.symlink_metadata().is_ok()
    {
        place::private_dir(base)?;
    }
    match std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
    {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("make {}", dir.display())),
    }
    place::trusted_dir(dir)
}

/// Point `link` at `agent`, already [`checked`], in one step: a program
/// reading it sees the old agent or the new, never none. Refused where
/// `link` is longer than a socket's path can be.
///
/// The link is made anew each time, even where it names `agent` already,
/// so a link just given to a tab is young: [`remove_gone`] keeps a link
/// younger than a jar takes to start, and a restarted or restored tab's
/// jar is still starting when another spyc's start may sweep.
pub fn point(link: &Path, agent: &Path) -> anyhow::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    /// The calls of this process, each of whose temporary names is its own.
    static CALLS: AtomicU64 = AtomicU64::new(0);
    anyhow::ensure!(
        fits(link),
        "an SSH agent link at {} would be {} bytes, longer than a socket's path can be",
        link.display(),
        link.as_os_str().len()
    );
    let dir = link.parent().context("the link's directory")?;
    prepare(dir)?;
    let name = link
        .file_name()
        .context("the link's name")?
        .to_string_lossy();
    let call = CALLS.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.{}.{call}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    std::os::unix::fs::symlink(agent, &tmp)
        .with_context(|| format!("link {} to {}", tmp.display(), agent.display()))?;
    std::fs::rename(&tmp, link).with_context(|| format!("move {} into place", link.display()))
}

/// Remove the link of tab `pane_id` in `dir`, its program ended. A link
/// already gone is no error.
pub fn remove_tab_link(dir: &Path, pane_id: &str) -> anyhow::Result<()> {
    let link = tab_link(dir, pane_id);
    match std::fs::remove_file(&link) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("remove {}", link.display())),
    }
}

/// Remove each tab's link in `dir` whose tab is gone: a link, made over
/// `settled` ago, whose jar `jar_gone` says is gone, given the jar's socket's
/// name without its `.sock`. So is one [`point`] left under its temporary
/// name, that old, whose maker has ended. A session's link is kept. What was
/// removed.
pub fn remove_gone(
    dir: &Path,
    settled: std::time::Duration,
    jar_gone: impl Fn(&str) -> bool,
) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut removed = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let temporary = name.starts_with('.');
        if !temporary && name.ends_with(".session") {
            continue;
        }
        let path = entry.path();
        let old = || {
            path.symlink_metadata().is_ok_and(|m| {
                m.file_type().is_symlink()
                    && m.modified()
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age >= settled)
            })
        };
        let gone = || {
            if temporary {
                maker_gone(&name)
            } else {
                jar_gone(&jar_of(&name))
            }
        };
        // Its age is read again last: a tab given its link while its jar was
        // asked after has a new one, under the same name (#2329).
        if old() && gone() && old() && std::fs::remove_file(&path).is_ok() {
            removed.push(path);
        }
    }
    removed
}

/// Whether `name` is a temporary one of [`point`]'s,
/// `.<link>.<pid>.<call>`, whose process has ended.
fn maker_gone(name: &str) -> bool {
    let mut parts = name.rsplit('.');
    let call = parts.next().and_then(|call| call.parse::<u64>().ok());
    let pid = parts.next().and_then(|pid| pid.parse::<i32>().ok());
    call.is_some() && pid.is_some_and(|pid| !crate::running::runs(pid))
}

/// The name of the socket of the jar of the tab whose link is `name`,
/// without its `.sock`: a link named by its tab's id ([`tab_link`]) or by
/// that name already.
fn jar_of(name: &str) -> String {
    let short = name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit());
    if short {
        name.to_string()
    } else {
        super::jar::place::short_name(name)
    }
}

/// The agent `link` points at, when it does and that agent is [`checked`].
pub fn pointed_at(link: &Path) -> Option<PathBuf> {
    std::fs::read_link(link).ok()?;
    checked(link).ok()
}

/// The agent this process's `SSH_AUTH_SOCK` names, when it has one and it
/// is [`checked`]; why not, when it has one that isn't.
pub fn from_env() -> Option<anyhow::Result<PathBuf>> {
    let agent = std::env::var_os("SSH_AUTH_SOCK").filter(|a| !a.is_empty())?;
    Some(checked(Path::new(&agent)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The links' directory goes through the one ownership check, the
    /// directory above it included (the refuter on E2): where another user
    /// made or can write in `<runtime>/spyc`, as `/tmp/spyc-<uid>` can be,
    /// they could move the links away and put their own directory in its
    /// place. Refused, with nothing made in their directory.
    #[test]
    fn a_links_directory_under_one_open_to_others_is_refused() {
        let root = private_dir();
        let base = root.path().join("spyc");
        std::fs::create_dir(&base).unwrap();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o777)).unwrap();
        let dir = base.join("ssh-agents");
        let made = prepare(&dir);
        assert!(
            made.is_err(),
            "a links directory trusted under one open to others"
        );
        assert!(!dir.exists(), "made inside a directory open to others");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            prepare(&dir).is_err(),
            "an existing one trusted under one open to others"
        );
    }

    fn private_dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap()
    }

    #[test]
    fn a_link_follows_each_agent_it_is_pointed_at() {
        let agents = private_dir();
        let (a, b) = (agents.path().join("a.sock"), agents.path().join("b.sock"));
        let _la = std::os::unix::net::UnixListener::bind(&a).unwrap();
        let _lb = std::os::unix::net::UnixListener::bind(&b).unwrap();
        let links = private_dir();
        let dir = links.path().join("ssh-agents");
        let link = tab_link(&dir, "pane-1");
        point(&link, &checked(&a).unwrap()).unwrap();
        assert_eq!(pointed_at(&link), Some(std::fs::canonicalize(&a).unwrap()));
        point(&link, &checked(&b).unwrap()).unwrap();
        assert_eq!(pointed_at(&link), Some(std::fs::canonicalize(&b).unwrap()));
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        // A link to a link gives the agent behind it.
        assert_eq!(checked(&link).unwrap(), std::fs::canonicalize(&b).unwrap());
    }

    #[test]
    fn only_a_socket_of_this_users_where_no_one_else_can_write_is_an_agent() {
        let agents = private_dir();
        let file = agents.path().join("not-a-socket");
        std::fs::write(&file, "").unwrap();
        assert!(checked(&file).is_err());
        assert!(checked(&agents.path().join("missing")).is_err());
        let open = private_dir();
        std::fs::set_permissions(open.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
        let sock = open.path().join("a.sock");
        let _l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let err = checked(&sock).unwrap_err().to_string();
        assert!(err.contains("another user could replace"), "{err}");
    }

    /// A directory `len` bytes long under a private one, each part this
    /// user's alone, for links whose paths near a socket's limit.
    fn dir_of_length(root: &Path, len: usize) -> PathBuf {
        let mut dir = root.to_path_buf();
        while dir.as_os_str().len() < len {
            let left = len - dir.as_os_str().len();
            let part = "d".repeat(if left > 41 { 20 } else { left - 1 });
            dir.push(part);
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .unwrap();
        }
        assert_eq!(
            dir.as_os_str().len(),
            len,
            "premise: the directory's length"
        );
        dir
    }

    /// #2301, point 1: a link's path is a socket's address, so it must fit
    /// `sun_path` (104 bytes on macOS, 108 on Linux, the NUL among them).
    /// A tab's id where its link would be too long gives way to a shorter
    /// name, and the program reaches the agent through it; a directory too
    /// long for even that is refused, saying why.
    #[test]
    fn a_tab_link_is_short_enough_to_reach_the_agent_through() {
        let agents = private_dir();
        let agent = agents.path().join("a.sock");
        let _l = std::os::unix::net::UnixListener::bind(&agent).unwrap();
        let root = private_dir();
        // `<dir>/<a v7 UUID>` is over 108 bytes, `<dir>/` and 16 bytes under 104.
        let dir = dir_of_length(root.path(), 66).join("ssh-agents");
        let id = "0193d6a8-7c2e-7b4a-9f10-2e5c4a1b9d07";
        let link = tab_link(&dir, id);
        point(&link, &checked(&agent).unwrap()).unwrap();
        std::os::unix::net::UnixStream::connect(&link)
            .unwrap_or_else(|e| panic!("no agent through {} bytes: {e}", link.as_os_str().len()));
        let other = tab_link(&dir, "0193d6a8-7c2e-7b4a-9f10-2e5c4a1b9d08");
        assert_ne!(link, other, "two tabs share a link");
        let deep = dir_of_length(root.path(), 100).join("ssh-agents");
        let err = point(&tab_link(&deep, id), &checked(&agent).unwrap())
            .expect_err("a link no socket's path can be is made");
        assert!(
            format!("{err:#}").contains("longer than a socket's path can be"),
            "{err:#}"
        );
    }

    /// #2301, point 2: whoever can write in any directory above the agent
    /// can put another directory, and another agent, in its place: each from
    /// the agent's up to the root is this user's or root's, and closed to
    /// others' writes unless sticky.
    #[test]
    fn an_agent_under_any_directory_others_can_write_in_is_refused() {
        let open = private_dir();
        std::fs::set_permissions(open.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
        let own = open.path().join("agent");
        std::fs::DirBuilder::new().mode(0o700).create(&own).unwrap();
        let sock = own.join("a.sock");
        let _l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let err = checked(&sock).expect_err("an agent under a directory open to others");
        assert!(
            err.to_string().contains("another user could replace"),
            "{err:#}"
        );
        // A sticky one, as `/tmp` is, is no such opening.
        std::fs::set_permissions(open.path(), std::fs::Permissions::from_mode(0o1777)).unwrap();
        assert!(checked(&sock).is_ok(), "an agent under a sticky directory");
    }

    /// #2301, point 3: a link is made under a temporary name and moved into
    /// place; two repoints at once, as a terminal's attach and a tab's start
    /// make, each have a name of their own, and both land.
    #[test]
    fn links_repointed_at_once_all_land() {
        let agents = private_dir();
        let (a, b) = (agents.path().join("a.sock"), agents.path().join("b.sock"));
        let _la = std::os::unix::net::UnixListener::bind(&a).unwrap();
        let _lb = std::os::unix::net::UnixListener::bind(&b).unwrap();
        let (a, b) = (checked(&a).unwrap(), checked(&b).unwrap());
        let links = private_dir();
        let dir = links.path().join("ssh-agents");
        let link = tab_link(&dir, "pane-1");
        let start = std::sync::Barrier::new(8);
        let failed: Vec<String> = std::thread::scope(|s| {
            let runs: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        start.wait();
                        (0..200)
                            .filter_map(|i| {
                                let agent = if i % 2 == 0 { &a } else { &b };
                                point(&link, agent).err().map(|e| format!("{e:#}"))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            runs.into_iter().flat_map(|r| r.join().unwrap()).collect()
        });
        assert!(
            failed.is_empty(),
            "{} repoints failed: {:?}",
            failed.len(),
            failed.first()
        );
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["pane-1"], "temporary names left behind");
    }

    /// Give `link` itself the times of one made long ago.
    fn made_long_ago(link: &Path) {
        let then = rustix::fs::Timespec {
            tv_sec: 1_000_000_000,
            tv_nsec: 0,
        };
        rustix::fs::utimensat(
            rustix::fs::CWD,
            link,
            &rustix::fs::Timestamps {
                last_access: then,
                last_modification: then,
            },
            rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
        )
        .unwrap();
    }

    /// #2329: a link made and never moved into place, its maker killed in
    /// between, is swept once it's old. One whose maker still runs is kept,
    /// as is one just made.
    #[test]
    fn a_left_temporary_link_of_a_dead_process_is_swept() {
        /// Above every pid macOS and Linux give.
        const NO_PROCESS: i32 = 99_999_999;
        let links = private_dir();
        let dir = links.path().join("ssh-agents");
        prepare(&dir).unwrap();
        let make = |name: String, old: bool| {
            let link = dir.join(name);
            std::os::unix::fs::symlink("/nowhere", &link).unwrap();
            if old {
                made_long_ago(&link);
            }
            link
        };
        let left = make(format!(".pane-1.{NO_PROCESS}.0"), true);
        let left_session = make(format!(".WORK.session.{NO_PROCESS}.7"), true);
        let kept = [
            make(format!(".pane-1.{}.0", std::process::id()), true),
            make(format!(".pane-2.{NO_PROCESS}.1"), false),
            make(".not-one-of-ours".to_string(), true),
        ];
        let mut removed = remove_gone(&dir, std::time::Duration::from_secs(30), |_| false);
        removed.sort();
        let mut want = vec![left, left_session];
        want.sort();
        assert_eq!(removed, want);
        for link in kept {
            assert!(link.symlink_metadata().is_ok(), "{} gone", link.display());
        }
    }

    /// #2329: a tab given its link again while a sweep asks after its jar
    /// keeps the new one.
    #[test]
    fn a_link_made_again_during_a_sweep_is_kept() {
        let agents = private_dir();
        let agent = agents.path().join("a.sock");
        let _l = std::os::unix::net::UnixListener::bind(&agent).unwrap();
        let agent = checked(&agent).unwrap();
        let links = private_dir();
        let dir = links.path().join("ssh-agents");
        let link = tab_link(&dir, "pane-1");
        point(&link, &agent).unwrap();
        made_long_ago(&link);
        let removed = remove_gone(&dir, std::time::Duration::from_secs(30), |_| {
            point(&link, &agent).unwrap();
            true
        });
        assert!(removed.is_empty(), "removed {removed:?}");
        assert_eq!(pointed_at(&link), Some(agent));
    }

    #[test]
    fn a_links_directory_others_can_read_is_refused() {
        let base = private_dir();
        let dir = base.path().join("ssh-agents");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(prepare(&dir).is_err());
    }
}
