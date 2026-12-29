//! The mark of a start that waits for a slow `spyc-jar` (#2563).

use std::path::PathBuf;

use super::super::place::Place;
use super::{Start, Starter, mark, path_in, read, unmark};
use crate::pane::earlier::Forget;

/// The mark of a start that hasn't gone to its jar ([`mark_waiting`]).
#[must_use = "dropping it removes the mark, unless the start went on to begin something"]
pub struct Waiting(PathBuf, Option<super::super::Watch>);

impl Drop for Waiting {
    fn drop(&mut self) {
        // spyc goes, and the tab is still open: the mark stays, as a crash
        // leaves it, for the spyc that has the tab next.
        if super::super::store::given_up()
            && self.1.as_ref().is_some_and(super::super::Watch::tab_stands)
        {
            return;
        }
        if read(&self.0).is_some_and(|said| said.start.unasked) {
            unmark(&self.0);
        }
    }
}

/// Mark the start of the tab `forget` is of before it waits for `spyc-jar`,
/// the program its tab had found ended, as [`super::mark_start`] marks it again once it
/// goes to its jar in `place` (this user's when `None`). What a crash leaves
/// meanwhile is a start that got no further, which `spyc -r` makes again.
///
/// SPYC-TRAP(waiting-start-marked): it is said here and never in the save. A
/// mark goes with the first save that lists its start, in any spyc of 3.0 or
/// since, and the tab is then refused; a word in the save would outlive it, and
/// have the next restore start the tab a second time.
///
/// A mark already there is an earlier start's last word, and stays, but for two.
/// One that says nothing of a start, as that of a jar asked or taken back, would
/// have this one's tab refused. One whose spyc has gone, its start no further
/// than this one, would have another `spyc -r` start the tab as this waits.
/// Where this one can't be written the start goes on, having begun nothing:
/// after a crash its tab is refused.
pub fn mark_waiting(
    place: Option<&Place>,
    forget: &Forget,
    watch: Option<&super::super::Watch>,
) -> Option<Waiting> {
    let tab = forget.tab()?;
    let (dir, socket) = match place {
        Some(place) => (place.tokens.clone(), place.socket(tab)),
        None => (
            super::super::place::tokens_dir().ok()?,
            super::super::place::this_users_socket(tab),
        ),
    };
    let path = path_in(&dir, &socket)?;
    if path.symlink_metadata().is_ok() {
        let said = read(&path)?;
        let nothing = said.start == Start::default();
        let gone = said.starter_gone(&path);
        if !(nothing && said.is_this() || gone && (nothing || said.start.got_no_further())) {
            return None;
        }
        forget.replacing(said.start.replaces);
    }
    let start = Start::unasked_at(&socket, tab, forget.replaced());
    // Its socket is what says later whether the jar was asked.
    start.socket.as_ref()?;
    let said = serde_json::to_vec(&Starter::this(start)).ok()?;
    mark(&path, &said).ok()?;
    Some(Waiting(path, watch.cloned()))
}
