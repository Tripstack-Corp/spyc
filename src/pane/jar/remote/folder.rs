//! The folder on its host that a remote tab's program is in (#2182), which a
//! relative path the program printed goes by.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};

use super::{FarTab, forwards, place};
use crate::remote::files::askable;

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
