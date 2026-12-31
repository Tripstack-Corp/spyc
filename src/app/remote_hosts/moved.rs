//! A host's name that comes to stand for another address (#2861): after
//! `:remote add`, `:remote remove` and a reload of the configuration. Its
//! connection to the old address is used for nothing new
//! (`crate::remote::moved`); the tabs open over it run on, and the user is
//! told where.

use std::collections::{BTreeMap, BTreeSet};

use super::counted;
use crate::app::App;

impl App {
    /// Have each host of `names` whose name now stands for another address
    /// make no new use of its connection, and say where the tabs open over it
    /// run. Only names this project changed: the connections are the
    /// process's, and another project's configuration may name a host this
    /// one doesn't.
    pub(in crate::app) fn note_moved_hosts(&mut self, names: impl IntoIterator<Item = String>) {
        let hosts = crate::remote::ssh::hosts();
        let mut told = Vec::new();
        for name in names {
            // A name this project no longer knows is left as it is: another
            // project may still know it, and nothing here reaches it.
            let Some(now) = self.alias_of(&name) else {
                continue;
            };
            let followed = hosts.follow(&name, &now);
            if followed.way_moved {
                let compresses = self.state.active_project().config.remote.compresses(&name);
                crate::app::remote_tabs::note_way(&name, &now, compresses);
            }
            let tabs = self.tabs_by_host().get(&name).map_or(0, |on| {
                on.here + on.elsewhere.iter().map(|(_, n)| n).sum::<usize>()
            });
            if let (Some(left), true) = (followed.left, tabs > 0) {
                told.push(moved_text(&name, &now, &left, tabs));
            }
        }
        if !told.is_empty() {
            self.state.flash_info(told.join("; "));
        }
    }
}

/// The names whose address differs between `before` and `after`, a
/// project's `[remote.hosts]` read again: one gone among them.
pub(in crate::app) fn changed_hosts(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
) -> Vec<String> {
    let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    (names.into_iter())
        .filter(|name| before.get(*name) != after.get(*name))
        .cloned()
        .collect()
}

/// What the user is told of host `name`, which now stands for `now`, its
/// `tabs` running on at `left`.
fn moved_text(name: &str, now: &str, left: &str, tabs: usize) -> String {
    let run = if tabs == 1 { "runs" } else { "run" };
    format!(
        "remote {name} is now {now}: {} open there still {run} on {left}, the machine it was",
        counted(tabs)
    )
}

#[cfg(test)]
mod tests {
    use super::{changed_hosts, moved_text};

    #[test]
    fn a_reload_follows_the_names_it_moved_or_took_away() {
        let map = |pairs: &[(&str, &str)]| {
            (pairs.iter())
                .map(|(n, a)| ((*n).to_string(), (*a).to_string()))
                .collect()
        };
        let before = map(&[("gone", "g"), ("moved", "m1"), ("same", "s")]);
        let after = map(&[("moved", "m2"), ("new", "n"), ("same", "s")]);
        assert_eq!(changed_hosts(&before, &after), ["gone", "moved", "new"]);
    }

    #[test]
    fn the_user_is_told_which_machine_the_tabs_run_on() {
        assert_eq!(
            moved_text("studio", "10.0.0.2", "10.0.0.1", 2),
            "remote studio is now 10.0.0.2: 2 tabs open there still run on 10.0.0.1, \
             the machine it was"
        );
        assert_eq!(
            moved_text("studio", "10.0.0.2", "10.0.0.1", 1),
            "remote studio is now 10.0.0.2: 1 tab open there still runs on 10.0.0.1, \
             the machine it was"
        );
    }
}
