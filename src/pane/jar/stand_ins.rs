//! What a tab shows while its program isn't here: starting, ended, or left in
//! its jar, each with its reason on the screen.

use std::path::Path;

use super::{EXIT_UNKNOWN, Jarred, Lost, Watch, as_screen, link, take};

/// A tab's stand-ins while its jar starts or is taken back: `note` on its
/// screen, what's typed dropped, open until spyc replaces them. `socket` is a
/// restored tab's jar, which a session saved meanwhile still records. The
/// [`Watch`] is what its worker sees it through.
pub fn starting_watched(note: &str, socket: Option<&Path>, size: (u16, u16)) -> (Jarred, Watch) {
    let (jarred, watch) = link::stand_in(as_screen(note).as_bytes(), socket, None, size);
    watch.steps().say(note);
    (jarred, watch)
}

/// A tab with no program here: `why` on its screen, the tab ended as `lost`
/// labels it.
pub fn ended(why: &str, lost: Lost, size: (u16, u16)) -> Jarred {
    ended_at(why, lost, None, size)
}

/// [`ended`], keeping the record of the jar at `socket`, which may still
/// hold the program: a session saved meanwhile records it, and a restart
/// asks it first.
pub fn ended_at(why: &str, lost: Lost, socket: Option<&Path>, size: (u16, u16)) -> Jarred {
    link::stand_in(as_screen(why).as_bytes(), socket, Some(lost.label()), size).0
}

/// A tab whose program ended, its exit not kept: `why` on its screen.
pub fn ended_unknown(why: &str, size: (u16, u16)) -> Jarred {
    link::stand_in(as_screen(why).as_bytes(), None, Some(EXIT_UNKNOWN), size).0
}

/// A tab whose jar at `socket` runs on without this spyc: `why` on its
/// screen, the tab labelled `detached`, nothing started.
pub fn detached(socket: &Path, why: &str, size: (u16, u16)) -> Jarred {
    link::detached(socket, why, size)
}

/// The screen of a tab whose jar this spyc has no token for; `told` once a
/// kill went to its program, its end unseen.
pub fn no_token_screen(socket: &Path, told: bool) -> String {
    take::no_token_told(socket, told)
}
