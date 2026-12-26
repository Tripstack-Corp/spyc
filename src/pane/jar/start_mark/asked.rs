//! The marks a restore makes before it asks a session's jars (#2360): one
//! that doesn't answer is kept for a later restore, and one that does is taken
//! back, but until a save of this spyc's lists the jar, or the take marks it,
//! nothing on disk says so, and a look in another spyc would offer it.
//!
//! Each says what a mark already there says of the jar's start, under this
//! spyc's pid. The save that lists the jar takes it
//! ([`super::taken_by_a_save`]); one no save will list is undone. A killed
//! spyc's marks name no running spyc, so they hide nothing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::super::{SocketState, socket_state, tokens};
use super::{Start, Starter, changing, path_in, remove, starter_in};

/// This spyc's marks made for an asking, by their paths: two askings under way
/// may be of one jar, whose mark goes with the last of them.
static ASKED: Mutex<Option<HashMap<PathBuf, Asked>>> = Mutex::new(None);

struct Asked {
    askings: usize,
    /// The mark that was there.
    before: Option<Vec<u8>>,
    wrote: Vec<u8>,
}

fn asked() -> MutexGuard<'static, Option<HashMap<PathBuf, Asked>>> {
    ASKED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The marks one asking made or shares, undone when dropped: each jar's socket
/// and its mark's path.
#[derive(Debug, Default)]
#[must_use = "dropping it undoes the marks at once"]
pub struct AskedMarks(Vec<(PathBuf, PathBuf)>);

/// Mark, in the tokens directory `dir`, each of the jars at `sockets` that may
/// run and that a look could offer. One another running spyc's mark names is
/// that spyc's, one told to end is offered by no look, and one this spyc
/// starts or takes back is marked for that.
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
        if tokens::load_in(dir, socket).is_some() && marked(&path) {
            marks.0.push((socket.to_path_buf(), path));
        }
    }
    marks
}

/// Mark the jar whose mark is at `path`; whether an asking's mark is there.
fn marked(path: &Path) -> bool {
    let mut asked = asked();
    let asked = asked.get_or_insert_default();
    let _changing = changing();
    let before = tokens::read_own(path);
    if let Some(ours) = asked.get_mut(path) {
        if before.as_ref() == Some(&ours.wrote) {
            ours.askings += 1;
            return true;
        }
        // Taken by a save, or a take's or another spyc's since.
        asked.remove(path);
    }
    let said = before.as_deref().and_then(starter_in);
    if said.as_ref().is_some_and(|said| {
        said.start.told || said.is_this() || said.names_another_running().is_some()
    }) {
        return false;
    }
    let starter = Starter::this(said.map_or_else(Start::default, |said| said.start));
    let Ok(wrote) = serde_json::to_vec(&starter) else {
        return false;
    };
    if let Err(e) = crate::state::private::write(path, &wrote) {
        crate::spyc_debug!("jar asked: {} unmarked: {e:#}", path.display());
        return false;
    }
    let mark = Asked {
        askings: 1,
        before,
        wrote,
    };
    asked.insert(path.to_path_buf(), mark);
    true
}

impl AskedMarks {
    /// These and `more`, of the same asking.
    pub fn and(mut self, mut more: Self) -> Self {
        self.0.append(&mut more.0);
        self
    }

    /// The restore is made: the marks of the jars it `has`, taken or kept,
    /// stay for the save that lists each, and the others are undone.
    pub fn settle(mut self, has: impl Fn(&Path) -> bool) {
        let mut asked = asked();
        self.0.retain(|(socket, path)| {
            let its = has(socket);
            if let Some(asked) = asked.as_mut().filter(|_| its) {
                asked.remove(path);
            }
            !its
        });
    }
}

impl Drop for AskedMarks {
    fn drop(&mut self) {
        let mut asked = asked();
        let Some(asked) = asked.as_mut() else {
            return;
        };
        for (_, path) in self.0.drain(..) {
            let Some(ours) = asked.get_mut(&path) else {
                continue;
            };
            ours.askings -= 1;
            if ours.askings > 0 {
                continue;
            }
            let Some(ours) = asked.remove(&path) else {
                continue;
            };
            let _changing = changing();
            // A take's mark, or one another spyc wrote since, isn't this one's.
            if tokens::read_own(&path).as_ref() != Some(&ours.wrote) {
                continue;
            }
            match ours.before {
                Some(before) => _ = crate::state::private::write(&path, &before),
                None => remove(&path),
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
        let (first, second) = (asked(), asked());
        drop(first);
        let own = || starter_in(&said().unwrap()).unwrap().is_this();
        assert!(own(), "another asking's too");
        let third = asked();
        second.settle(|s| s == socket);
        drop(third);
        assert!(own(), "the restore has the jar: its save takes the mark");
    }
}
