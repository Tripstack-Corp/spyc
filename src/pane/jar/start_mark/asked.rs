//! The marks a restore makes before it asks a session's jars (#2360): one
//! that doesn't answer is kept for a later restore, and one that does is taken
//! back, but until a save of this spyc's lists the jar, or the take marks it,
//! nothing on disk says so, and a look in another spyc would offer it.
//!
//! Each says what a mark already there says of the jar's start, under this
//! spyc's pid. The save that lists the jar takes it
//! ([`super::taken_by_a_save`]); one no save will list is undone. A killed
//! spyc's marks name no running spyc, so they hide nothing.

use std::path::{Path, PathBuf};

use super::super::{SocketState, socket_state, tokens};
use super::{Start, Starter, changing, path_in, remove, starter_in};

/// The marks made for one asking, undone when dropped.
#[derive(Debug, Default)]
#[must_use = "dropping it undoes the marks at once"]
pub struct AskedMarks(Vec<Asked>);

#[derive(Debug)]
struct Asked {
    socket: PathBuf,
    path: PathBuf,
    /// The mark that was there.
    before: Option<Vec<u8>>,
    wrote: Vec<u8>,
}

/// Mark, in the tokens directory `dir`, each of the jars at `sockets` that may
/// run and that a look could offer. One another running spyc's mark names is
/// that spyc's, one told to end is offered by no look, and one with this
/// spyc's mark needs no other.
pub fn mark_asked<'a>(dir: &Path, sockets: impl IntoIterator<Item = &'a Path>) -> AskedMarks {
    let mut marks = AskedMarks::default();
    for socket in sockets {
        let may_run = matches!(
            socket_state(socket),
            SocketState::Live | SocketState::Unknown
        );
        let Some(path) = path_in(dir, socket).filter(|_| may_run) else {
            continue;
        };
        if tokens::load_in(dir, socket).is_none() {
            continue;
        }
        let _changing = changing();
        let before = tokens::read_own(&path);
        let said = before.as_deref().and_then(starter_in);
        if said.as_ref().is_some_and(|said| {
            said.start.told || said.is_this() || said.names_another_running().is_some()
        }) {
            continue;
        }
        let starter = Starter::this(said.map_or_else(Start::default, |said| said.start));
        let Ok(wrote) = serde_json::to_vec(&starter) else {
            continue;
        };
        match crate::state::private::write(&path, &wrote) {
            Ok(()) => marks.0.push(Asked {
                socket: socket.to_path_buf(),
                path,
                before,
                wrote,
            }),
            Err(e) => crate::spyc_debug!("jar asked: {} unmarked: {e:#}", path.display()),
        }
    }
    marks
}

impl AskedMarks {
    /// The restore is made: the marks of the jars it `has`, taken or kept,
    /// stay for the save that lists each, and the others are undone.
    pub fn settle(mut self, has: impl Fn(&Path) -> bool) {
        self.0.retain(|asked| !has(&asked.socket));
    }
}

impl Drop for AskedMarks {
    fn drop(&mut self) {
        for asked in self.0.drain(..) {
            let _changing = changing();
            // A take's mark, or one another spyc wrote since, isn't this one's.
            if tokens::read_own(&asked.path).as_ref() != Some(&asked.wrote) {
                continue;
            }
            match asked.before {
                Some(before) => _ = crate::state::private::write(&asked.path, &before),
                None => remove(&asked.path),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A crashed spyc's mark says what it started: a restore's mark keeps
    /// that, and undone gives it back as it was. A mark a take wrote since
    /// stays, and so does one of a jar the restore has.
    #[test]
    fn an_asked_jars_mark_is_undone_as_it_was() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("jar-tokens");
        std::fs::create_dir(&dir).unwrap();
        let socket = tmp.path().join("0123456789abcdef.sock");
        // No lock file, as an old jar has none: it answers, so it may run.
        let _bound = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let path = path_in(&dir, &socket).unwrap();
        let said = || tokens::read_own(&path);
        let asked = || mark_asked(&dir, [socket.as_path()]);

        drop(asked());
        assert_eq!(said(), None, "a jar with no token here was marked");
        crate::state::private::write(&dir.join("0123456789abcdef"), b"t").unwrap();
        assert!(tokens::load_in(&dir, &socket).is_some(), "premise: a token");

        let marks = asked();
        let own = starter_in(&said().unwrap()).unwrap();
        assert!(own.is_this(), "{own:?}");
        drop(marks);
        assert_eq!(said(), None, "undone");

        let mut crashed = Starter::this(Start {
            tab: "tab".into(),
            ..Start::default()
        });
        crashed.pid = u32::MAX / 2;
        let crashed = serde_json::to_vec(&crashed).unwrap();
        crate::state::private::write(&path, &crashed).unwrap();
        let marks = asked();
        let own = starter_in(&said().unwrap()).unwrap();
        assert!(own.is_this() && own.start.tab == "tab", "{own:?}");
        marks.settle(|_| false);
        assert_eq!(said().as_ref(), Some(&crashed), "given back");

        let marks = asked();
        crate::state::private::write(&path, b"another's").unwrap();
        drop(marks);
        assert_eq!(said().as_deref(), Some(&b"another's"[..]));

        crate::state::private::write(&path, &crashed).unwrap();
        asked().settle(|s| s == socket);
        assert!(starter_in(&said().unwrap()).unwrap().is_this(), "kept");
    }
}
