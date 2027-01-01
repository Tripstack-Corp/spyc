//! The folder on its host that a remote tab's program is in (#2182): the one it
//! starts in, and the one it is in now, which a relative path it printed goes by.

use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};

use super::{FarTab, forwards, place};
use crate::remote::files::askable;
use crate::remote::{Link, first_folder};

/// How long the tab's jar may take to say where its program is.
const WAIT: Duration = Duration::from_secs(5);

/// The folder on a host that a relative path goes by.
///
/// It holds nothing of a tab's, so one that closes meanwhile is let go all the
/// same.
#[derive(Debug)]
pub enum FarFolder {
    /// The home there.
    Home,
    /// The one the program of the jar at `socket` there is in.
    OfProgram {
        socket: String,
        host: String,
        /// Where this spyc's sockets are, when not this user's own place.
        dirs: Option<Vec<PathBuf>>,
    },
}

impl FarTab {
    pub fn folder(&self) -> FarFolder {
        FarFolder::OfProgram {
            socket: self.jar().socket,
            host: self.host.clone(),
            dirs: self.place.as_ref().map(|place| place.dirs.clone()),
        }
    }

    /// The tab, to start in `folder`: whole, or from `~`, the home there; the
    /// home for an empty one.
    #[must_use]
    pub fn in_folder(mut self, folder: &Path) -> Self {
        if !folder.as_os_str().is_empty() {
            self.cwd = folder.to_path_buf();
        }
        self
    }

    /// The folder this start's program goes into, `cwd` being the tab's own,
    /// whole: that one, else the project's there, else the `home` there, the
    /// first that can be entered. What the tab's screen says when it isn't its
    /// own. With none of them, or no answer, the start tries its own. Blocks.
    pub(super) fn goes_into(
        &self,
        link: &Link,
        home: &str,
        cwd: PathBuf,
    ) -> (PathBuf, Option<String>) {
        *self.instead() = None;
        if self.cwd == Path::new(super::FAR_HOME) {
            return (cwd, None);
        }
        let mut folders = vec![cwd.clone()];
        folders.extend(self.project_there.clone());
        folders.extend(home.starts_with('/').then(|| PathBuf::from(home)));
        let first = first_folder::first_entered(link, &folders).unwrap_or(0);
        let went = folders.swap_remove(first);
        if went == cwd {
            return (cwd, None);
        }
        let said = format!("spyc: {}", went_instead(&self.host, &cwd, &went));
        *self.instead() = Some(went.clone());
        (went, Some(said))
    }

    /// The address its program was reached at, which its host's name may no longer
    /// stand for; `None` before it was.
    pub fn reached_at(&self) -> Option<String> {
        let jar = self.jar();
        (jar.may_run() && !jar.reached_at.is_empty()).then_some(jar.reached_at)
    }

    /// Where its last start puts its program.
    pub(super) fn starts_in(&self) -> PathBuf {
        self.instead().clone().unwrap_or_else(|| self.cwd.clone())
    }

    /// Its last start put its program in `folder`, as was kept of it.
    pub(super) fn was_put_in(&self, folder: &str) {
        let known = self.starts_in().to_string_lossy() == folder;
        // Text that lost a byte names another folder.
        if !known && !folder.is_empty() && !folder.contains(char::REPLACEMENT_CHARACTER) {
            *self.instead() = Some(PathBuf::from(folder));
        }
    }

    /// Its program has landed: the tab is in the folder that start went into, its
    /// own from here on. What to say when that is another than it was.
    pub fn lands_in_its_folder(&mut self) -> Option<String> {
        let went = self.instead().take()?;
        let was = std::mem::replace(&mut self.cwd, went);
        Some(went_instead(&self.host, &was, &self.cwd))
    }

    fn instead(&self) -> std::sync::MutexGuard<'_, Option<PathBuf>> {
        (self.instead.lock()).unwrap_or_else(PoisonError::into_inner)
    }
}

fn went_instead(host: &str, was: &Path, went: &Path) -> String {
    let shown = |path: &Path| {
        let path = path.to_string_lossy();
        spyc_jar::clean::shown_path(&path, spyc_jar::clean::NAME_AT_MOST)
    };
    format!(
        "can't enter {} on {host}, so this tab is in {}",
        shown(was),
        shown(went)
    )
}

impl FarFolder {
    /// The folder now, `home` being the far one. An error when the tab's jar
    /// can't say: another folder's file of that name would pass for this one's.
    /// Blocks.
    pub fn now(&self, home: &str) -> Result<PathBuf> {
        let (socket, host, dirs) = match self {
            Self::Home => {
                ensure!(home.starts_with('/'), "it gives no home directory");
                return Ok(PathBuf::from(home));
            }
            Self::OfProgram { socket, host, dirs } => (socket, host, dirs),
        };
        ensure!(!socket.is_empty(), "the tab's program hasn't started");
        let dirs = dirs.clone().unwrap_or_else(place::this_users_dirs);
        let jar = forwards::listens_in(&dirs, host, socket);
        let fields = place::describe_within(&jar, WAIT).context("its jar doesn't answer")?;
        let folder = (fields.into_iter())
            .find(|(key, _)| key == "program_cwd")
            .map(|(_, folder)| PathBuf::from(folder));
        // The host's own word, so it is held to what a path of its may be.
        folder
            .filter(|folder| askable(folder))
            .context("its jar doesn't say")
    }
}

/// `raw`, a path on a host, as a whole one: from `folder` when it is
/// relative, and `~/` its `home`.
pub fn whole_there(
    raw: &str,
    home: &str,
    folder: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    let whole = match raw.strip_prefix("~/") {
        Some(rest) if home.starts_with('/') => Path::new(home).join(rest.trim_start_matches('/')),
        _ if raw.starts_with('/') => PathBuf::from(raw),
        _ => folder()?.join(raw),
    };
    // Without its `.` and doubled `/`; a `..` stays, as the folder before it
    // may be a link.
    Some(whole.components().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_there_is_made_whole_by_its_folder_and_home() {
        let whole = |raw: &str| whole_there(raw, "/home/me", || Some("/srv/app".into()));
        for (raw, there) in [
            ("src/a.rs", "/srv/app/src/a.rs"),
            ("./a.rs", "/srv/app/a.rs"),
            ("../b//c", "/srv/app/../b/c"),
            ("/etc/hosts", "/etc/hosts"),
            ("~/a.rs", "/home/me/a.rs"),
            ("~//etc/hosts", "/home/me/etc/hosts"),
            ("~other/a", "/srv/app/~other/a"),
            ("-n", "/srv/app/-n"),
        ] {
            assert_eq!(whole(raw), Some(there.into()), "{raw}");
        }
        assert_eq!(whole_there("a.rs", "/home/me", || None), None);
    }

    /// A tab whose jar can't say where its program is has no folder: the one
    /// it was started in may hold another file of the same name.
    #[test]
    fn a_folder_that_cant_be_told_is_none() {
        let tab = FarTab::new("t", "buildbox", Some("~/src"));
        assert!(tab.folder().now("/home/me").is_err(), "not started");
        let gone = FarFolder::OfProgram {
            socket: "/run/user/1/gone.sock".into(),
            host: "buildbox".into(),
            dirs: Some(vec!["/nowhere".into()]),
        };
        assert!(gone.now("/home/me").is_err(), "no jar");
        assert_eq!(
            FarFolder::Home.now("/home/me").unwrap(),
            Path::new("/home/me")
        );
        assert!(FarFolder::Home.now("").is_err(), "a home it didn't give");
    }
}
