//! The other sessions that run on this machine and the tabs their last saves have,
//! as `:attach` and the remote hosts' lists look for them. It reads files and asks a
//! jar who it is, and holds nothing of the `App`, so a worker may own it.

use std::collections::HashSet;
use std::path::PathBuf;

use super::App;
use crate::pane::jar::attach::{Running, running};
use crate::pane::jar::place;
use crate::state::sessions::{SavedTab, load_manifests};

pub(in crate::app) struct Others {
    /// None in the test harness, so a test never reads the user's own (#1567).
    sessions_dir: Option<PathBuf>,
    /// The address of the jar this spyc runs in.
    own: Option<String>,
}

impl App {
    pub(in crate::app) fn other_sessions(&self) -> Others {
        Others {
            sessions_dir: self.runtime.sessions_dir.clone(),
            own: (self.runtime.own_jar.as_ref()).map(|jar| jar.address().to_string()),
        }
    }
}

impl Others {
    /// Every session running in the directory spyc runs with, this one too.
    pub(super) fn all(&self) -> Vec<Running> {
        self.sessions_dir.as_deref().map_or_default(running)
    }

    /// Whether `running` is this spyc's session: its own jar's, else one whose
    /// jar runs this spyc as its program. A name says nothing: a plain spyc
    /// can go by the name of one another spyc bound (#1742).
    pub(super) fn is_own(&self, running: &Running) -> bool {
        match &self.own {
            Some(address) => running.address == *address,
            None => place::describe(&running.socket).is_ok_and(|fields| {
                fields
                    .iter()
                    .any(|(k, v)| k == "program_pid" && v.parse() == Ok(std::process::id()))
            }),
        }
    }

    /// Each other session, by name, with the tabs of its last save.
    fn with_tabs(&self) -> impl Iterator<Item = (String, Vec<SavedTab>)> {
        let mut others = self.all();
        others.retain(|session| !self.is_own(session));
        let saved = if others.is_empty() {
            Vec::new()
        } else {
            load_manifests()
        };
        others.into_iter().map(move |session| {
            let last = saved.iter().filter(|m| m.name == session.name);
            let last = last.max_by_key(|m| m.epoch_secs);
            let tabs = last.map(|m| m.projects.iter().flat_map(|p| &p.tabs).cloned().collect());
            (session.name, tabs.unwrap_or_default())
        })
    }

    /// The session that has a tab for the jar at `socket` on `host`.
    pub(in crate::app) fn with_far_jar(&self, host: &str, socket: &str) -> Option<String> {
        let of = |tab: &SavedTab| {
            let far = tab.remote.as_ref();
            far.is_some_and(|far| far.host == host && far.socket == socket)
        };
        let mut others = self.with_tabs();
        others
            .find(|(_, tabs)| tabs.iter().any(of))
            .map(|(name, _)| name)
    }

    /// The jars on `host` that another session has a tab for, by socket there.
    pub(in crate::app) fn far_jars_on(&self, host: &str) -> HashSet<String> {
        let tabs = self.with_tabs().flat_map(|(_, tabs)| tabs);
        tabs.filter_map(|tab| tab.remote)
            .filter(|far| far.host == host && !far.socket.is_empty())
            .map(|far| far.socket)
            .collect()
    }
}
