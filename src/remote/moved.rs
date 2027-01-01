//! A host's name that comes to stand for another address while it is
//! connected (#2861).
//!
//! From then on nothing new goes over the connection to the old address: a
//! listing, a new tab or a file reaches the name's new address by a connection
//! of its own. What was the name's moves to a key of its own ([`left_key`]),
//! the way there with its master and what that readied: the machine the name
//! left. A tab whose program runs there keeps the address it was reached at and
//! asks for that machine ([`Hosts::known_as`]), so its take-back, its close, its
//! images and its tools go there and nowhere else, connecting it again if they
//! must. A name given its old address back has all of it again.
//!
//! The user knows one host by the name: a disconnect ends the connections of
//! the machines it left too, and a connect lets their tabs have them again. No
//! save holds the address, so the next spyc knows the name alone.
//!
//! A control socket is named by the host's key and its address, so no two share
//! one. A connect begun for the old address is refused its master, and one
//! already made notes nothing it readied ([`Hosts::note_ready`]).

use std::collections::HashMap;
use std::sync::{Arc, PoisonError};

use super::Failure;
use super::ssh::{Hosts, Link, Master};

/// What the control socket of host `name` at `alias` is named by.
pub(super) fn socket_key(name: &str, alias: &str) -> String {
    format!("{name} {alias}")
}

/// What the machine at `alias` is kept by, once `name` stands for another. No
/// configuration's name holds the zero byte.
fn left_key(name: &str, alias: &str) -> String {
    format!("{name}\0{alias}")
}

/// What [`Hosts::follow`] did for a name.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Followed {
    /// The address of the connection the name left.
    pub left: Option<String>,
    /// The way noted for it goes to another address.
    pub way_moved: bool,
}

impl Hosts {
    /// Keep `way` as how to connect host `name`, in place of an older one, and
    /// have a tab that waits for it try that way at once, unless the user has
    /// disconnected it.
    pub fn note_way(&self, name: &str, way: super::Way) {
        let mut ways = self.ways.lock().unwrap_or_else(PoisonError::into_inner);
        let moves = ways.get(name).is_some_and(|was| was.alias != way.alias);
        if moves {
            drop(ways);
            self.move_to(name, way);
        } else {
            // The loop's, for every tab it opens: it waits for no thread that
            // starts or ends a connection.
            ways.insert(name.to_string(), way);
            drop(ways);
        }
        self.hurry(name);
    }

    /// Have `name` stand for the address of `way`, another than it did: the
    /// machine it leaves is kept by [`left_key`], and one it left before that is
    /// at this address is its own again.
    fn move_to(&self, name: &str, way: super::Way) {
        let mut masters = self.masters.lock().unwrap_or_else(PoisonError::into_inner);
        // Under `masters`' lock, which `master` reads the way under.
        self.set_aside(&mut masters, name, &way.alias);
        let mut ways = self.ways.lock().unwrap_or_else(PoisonError::into_inner);
        let back = left_key(name, &way.alias);
        ways.remove(&back);
        let left = ways.insert(name.to_string(), way);
        let left = left.map(|old| (left_key(name, &old.alias), old));
        if let Some((key, old)) = &left {
            ways.insert(key.clone(), old.clone());
        }
        drop(ways);
        self.carry(&mut masters, &back, name);
        drop(masters);
        // Nothing connects what the user disconnected until they ask for it.
        if let Some((key, _)) = left
            && self.is_cut_off(name)
        {
            self.away.cut_off(&key);
        }
    }

    /// Host `name` readied, with how to reach it: as it stands, or connected
    /// now by the way kept for it. A connect the name moved under is made
    /// once more, to where it stands for then.
    pub fn reach(&self, name: &str) -> Result<(Link, super::Ready), Failure> {
        for again in [false, true] {
            if let Some(standing) = self.connected(name) {
                return Ok(standing);
            }
            let way = self
                .ways
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(name)
                .cloned()
                .ok_or_else(|| Failure::Unnamed(name.to_string()))?;
            let made = way.ready(self, name);
            if !again && self.goes_elsewhere(name, &way.alias) {
                continue;
            }
            made?;
            break;
        }
        self.connected(name).ok_or_else(|| Failure::Lost {
            step: "using it",
            said: String::new(),
        })
    }

    /// Note host `name` readied through `link`, while `link` is through the
    /// name's master: not once that was set aside. Whether it was noted.
    pub fn note_ready(&self, name: &str, link: Link, ready: super::Ready) -> bool {
        let masters = self.masters.lock().unwrap_or_else(PoisonError::into_inner);
        let current = (masters.get(name)).is_some_and(|m| m.has(&link));
        if current {
            self.readied
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(name.to_string(), (link, ready));
        }
        drop(masters);
        if current {
            self.away.connected(name);
        }
        current
    }

    /// Keep the master `masters` has for host `name`, and what it readied, by its
    /// own address once that isn't `alias`; the caller holds the lock. That
    /// address is returned. It isn't ended, even with no tab over it: an end can
    /// take seconds, and this runs on the loop.
    pub(super) fn set_aside(
        &self,
        masters: &mut HashMap<String, Arc<Master>>,
        name: &str,
        alias: &str,
    ) -> Option<String> {
        let left = masters.get(name)?.alias.clone();
        if left == alias {
            return None;
        }
        self.carry(masters, name, &left_key(name, &left));
        Some(left)
    }

    /// Have `to` be what the master of `from` is known by, with what it readied
    /// and who wants its login. The caller holds `masters`' lock.
    fn carry(&self, masters: &mut HashMap<String, Arc<Master>>, from: &str, to: &str) {
        let Some(master) = masters.remove(from) else {
            return;
        };
        if let Some(gone) = masters.insert(to.to_string(), master) {
            gone.end_by_pid();
        }
        let mut readied = self.readied.lock().unwrap_or_else(PoisonError::into_inner);
        let carried = readied.remove(from);
        // What another master readied there goes with it.
        readied.remove(to);
        if let Some(carried) = carried {
            readied.insert(to.to_string(), carried);
        }
        drop(readied);
        // Those who want its login go with it, to end it as the last lets go.
        let mut wanted = self.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(by) = wanted.remove(from) {
            wanted.entry(to.to_string()).or_default().extend(by);
        }
    }

    /// Whether a connect to host `name` at `alias` is for an address the name
    /// no longer stands for. Asked under `masters`' lock by a connect.
    pub(super) fn goes_elsewhere(&self, name: &str, alias: &str) -> bool {
        let ways = self.ways.lock().unwrap_or_else(PoisonError::into_inner);
        ways.get(name).is_some_and(|way| way.alias != alias)
    }

    /// What the machine that host `name` was at `alias` is known by here: the
    /// name, or the key it is kept by since the name moved. The name too where
    /// `alias` is empty, as for a program that this spyc hasn't reached.
    pub fn known_as(&self, name: &str, alias: &str) -> String {
        let ways = self.ways.lock().unwrap_or_else(PoisonError::into_inner);
        let left = left_key(name, alias);
        let moved = ways.get(name).is_some_and(|way| way.alias != alias);
        let key = (moved && ways.contains_key(&left)).then_some(left);
        drop(ways);
        key.unwrap_or_else(|| name.to_string())
    }

    /// The machines host `name` left, as [`Self::known_as`] has them.
    pub(super) fn left_by(&self, name: &str) -> Vec<String> {
        let ways = self.ways.lock().unwrap_or_else(PoisonError::into_inner);
        let left = left_key(name, "");
        (ways.keys())
            .filter(|key| key.starts_with(&left))
            .cloned()
            .collect()
    }

    /// Have host `name` stand for `alias` from now on: nothing new goes over a
    /// connection to another address. A way to another address is left for the
    /// caller to note, as it knows how.
    pub fn follow(&self, name: &str, alias: &str) -> Followed {
        let mut masters = self.masters.lock().unwrap_or_else(PoisonError::into_inner);
        let left = self.set_aside(&mut masters, name, alias);
        let way_moved = self.goes_elsewhere(name, alias);
        drop(masters);
        Followed { left, way_moved }
    }
}

#[cfg(test)]
#[path = "moved_tests.rs"]
mod tests;
