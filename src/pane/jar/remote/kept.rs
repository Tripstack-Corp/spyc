//! What this machine keeps of a jar a host lists: the token spyc takes it by,
//! and the tab that started it.

use super::super::listed::Listed;
use super::{FarTab, Place, forwards, mark, tokens};
use crate::state::sessions::SavedRemote;

/// A jar on another host, with what this machine keeps of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Its command and directory are what this machine sent, wherever a mark says:
    /// `^a R` goes by them later, so a host's word for them isn't taken.
    pub jar: Listed,
    /// This spyc can take it: its start was sent from this machine, which keeps
    /// its token and its tab's mark.
    pub token: bool,
    /// The tab that started it, by this machine's own mark: a host's word alone
    /// gives no tab another's id.
    pub tab: Option<String>,
}

impl FarTab {
    /// Another spyc has this tab's program: its close here ends nothing.
    pub(super) fn is_anothers(&self) {
        self.lock().passed_on = true;
    }

    /// Whether a close of this tab ends what it may run there.
    pub fn ends_its_own(&self) -> bool {
        let jar = self.lock();
        jar.may_run() && !jar.passed_on
    }
}

/// `jars`, which `host` listed, each with what `place` (this user's when `None`)
/// keeps of it. It reads files, and for a place checks the store: never on the
/// loop.
pub fn found(place: Option<Place>, host: &str, jars: Vec<Listed>) -> anyhow::Result<Vec<Found>> {
    let place = place.map_or_else(Place::for_this_user, Ok)?;
    let mut marks = mark::all_on(&place, host);
    let of = |mut jar: Listed| {
        let named = SavedRemote {
            host: host.to_string(),
            instance: jar.instance.clone(),
            socket: jar.socket.clone(),
        };
        let Some(mark) = marks.remove(&jar.socket).filter(|_| named.is_whole()) else {
            return Found {
                jar,
                token: false,
                tab: None,
            };
        };
        let token = tokens::load(&place, &forwards::token_of(&place, host, &jar.socket)).is_some();
        (jar.command, jar.cwd) = (mark.command, mark.cwd);
        let tab = Some(mark.tab).filter(|tab| !tab.is_empty());
        Found { jar, token, tab }
    };
    Ok(jars.into_iter().map(of).collect())
}
