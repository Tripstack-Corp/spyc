//! What this machine keeps of a jar a host lists: the token spyc takes it by,
//! and the tab that started it.

use super::super::listed::Listed;
use super::{Place, forwards, mark, tokens};
use crate::state::sessions::SavedRemote;

/// A jar on another host, with what this machine keeps of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub jar: Listed,
    /// This spyc can take it: its start was sent from this machine.
    pub token: bool,
    /// The tab that started it, by this machine's own mark: a host's word alone
    /// gives no tab another's id.
    pub tab: Option<String>,
}

/// `jars`, which `host` listed, each with what `place` (this user's when `None`)
/// keeps of it. It reads files, and for a place checks the store: never on the
/// loop.
pub fn found(place: Option<Place>, host: &str, jars: Vec<Listed>) -> anyhow::Result<Vec<Found>> {
    let place = place.map_or_else(Place::for_this_user, Ok)?;
    let of = |jar: Listed| {
        let named = SavedRemote {
            host: host.to_string(),
            instance: jar.instance.clone(),
            socket: jar.socket.clone(),
        };
        let token = named.is_whole()
            && tokens::load(&place, &forwards::token_of(&place, host, &jar.socket)).is_some();
        let marked = mark::of(&place, &jar.pane_id, host);
        let tab = marked
            .is_some_and(|marked| marked.socket == jar.socket)
            .then(|| jar.pane_id.clone());
        Found { jar, token, tab }
    };
    Ok(jars.into_iter().map(of).collect())
}
