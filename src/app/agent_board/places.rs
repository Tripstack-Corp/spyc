//! Where each agent on the board works: the branch its tab's program is on,
//! and the worktree when that isn't its project's own (#2424).
//!
//! As `get_spyc_context` answers for a tab: the program's own cwd, that cwd's
//! repository and its `HEAD`, read in process. Each of those can wait on a
//! disk, so each agent is looked at on a worker of its own, and one on a dead
//! network drive leaves its own row without a branch and no other's.
//!
//! No clock starts a look. The board coming into view starts one for each
//! agent, and what the agent prints after that another, in a settle the loop
//! was making anyway and at most one each [`LOOK_GAP`]. A landing wakes the
//! loop, and without newer output starts nothing. So a branch the user
//! switches under a silent agent shows once an agent in that checkout prints,
//! or the board is opened again: what one look reads of a checkout goes on the
//! row of every agent in it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::super::landing::{Landing, spawn_worker};
use super::super::state::find_repo_root;
use super::super::{App, Wake};
use crate::ui::agent_board::Checkout;

/// The least time between two looks at one agent.
const LOOK_GAP: Duration = Duration::from_secs(1);

/// Numbers each read of a `HEAD` as it starts, so of two reads of one checkout
/// the later is known whichever lands first.
static READS: AtomicU64 = AtomicU64::new(0);

/// What a look found.
#[derive(Default)]
struct Found {
    /// The checkout's root and which read of it this is; `None` outside a
    /// repository.
    read: Option<(PathBuf, u64)>,
    row: Checkout,
}

/// What has been read of the agents on the board in view.
#[derive(Default)]
pub(in crate::app) struct Places {
    /// A tab's pane id, and what its row says.
    landed: Landing<(String, Found)>,
    /// The agents a worker is out for.
    out: HashSet<String>,
    looked: HashMap<String, Instant>,
    found: HashMap<String, Found>,
}

impl Places {
    /// What the row of the agent in `pane` says; empty until it is known.
    pub(super) fn of(&self, pane: &str) -> Checkout {
        self.found
            .get(pane)
            .map_or_default(|found| found.row.clone())
    }

    /// Whether no worker is out.
    #[cfg(test)]
    pub(in crate::app) fn all_landed(&self) -> bool {
        self.out.is_empty()
    }

    /// Take what has landed. With no board in view (`shown`) nothing is kept,
    /// so the next one opened shows nothing older than itself.
    fn take_landed(&mut self, shown: bool) {
        for (pane, place) in self.landed.drain() {
            self.out.remove(&pane);
            self.found.insert(pane.clone(), place);
            self.share_branch(&pane);
        }
        if !shown {
            self.found.clear();
            self.looked.clear();
        }
    }

    /// Bring every row of the checkout that `pane`'s agent is in to the latest
    /// branch read there.
    fn share_branch(&mut self, pane: &str) {
        let Some((root, _)) = self.found.get(pane).and_then(|f| f.read.clone()) else {
            return;
        };
        let here = |found: &Found| found.read.as_ref().is_some_and(|(at, _)| *at == root);
        let rows = self.found.values().filter(|found| here(found));
        let latest = rows.max_by_key(|found| found.read.as_ref().map(|(_, read)| *read));
        let Some((read, branch)) = latest.map(|f| (f.read.clone(), f.row.branch.clone())) else {
            return;
        };
        for found in self.found.values_mut().filter(|found| here(found)) {
            found.read.clone_from(&read);
            found.row.branch.clone_from(&branch);
        }
    }

    /// Whether to look at the agent in `pane` at `now`: it hasn't been, or it
    /// has printed something since.
    fn due(&self, pane: &str, printed: Option<Instant>, now: Instant) -> bool {
        !self.out.contains(pane)
            && self.looked.get(pane).is_none_or(|&looked| {
                printed.is_some_and(|at| at > looked)
                    && now.saturating_duration_since(looked) >= LOOK_GAP
            })
    }
}

/// One agent to look at.
struct Look {
    pane: String,
    pid: Option<u32>,
    /// Its last known cwd, for when the program's own can't be read.
    cwd: PathBuf,
    /// Where its project is anchored.
    project: PathBuf,
}

impl Look {
    /// What its row says: nothing outside a repository, nor in a folder that is
    /// gone, whose parents may be another worktree's.
    fn read(self) -> Found {
        let own = self.pid.and_then(crate::proc_cwd::cwd_for_pid);
        let root_of = |path: &Path| find_repo_root(&std::fs::canonicalize(path).ok()?);
        let Some(root) = root_of(&own.unwrap_or(self.cwd)) else {
            return Found::default();
        };
        let read = READS.fetch_add(1, Ordering::Relaxed);
        let branch = crate::git::discovery::head_branch(&root);
        let elsewhere = root_of(&self.project).as_ref() != Some(&root);
        let tree = root.file_name().filter(|_| elsewhere);
        let shown = |name: String| spyc_jar::clean::shown_name(&name);
        let row = Checkout {
            branch: branch.map_or_default(shown),
            worktree: tree.map_or_default(|tree| shown(tree.to_string_lossy().into_owned())),
        };
        Found {
            read: Some((root, read)),
            row,
        }
    }
}

impl App {
    /// Take the places that landed and, with the board in view (`shown`),
    /// start a look at each agent due one.
    pub(super) fn settle_board_places(&mut self, shown: bool, now: Instant) {
        self.runtime.pickers.boards.places.take_landed(shown);
        if !shown {
            return;
        }
        let mut open = HashSet::new();
        let mut looks = Vec::new();
        for (id, tabs) in self.runtime.every_tab_set() {
            let Some(project) = self.state.project(id) else {
                continue;
            };
            for entry in tabs.tabs() {
                let info = &entry.info;
                if entry.pane.is_closed() || !self.on_board(info) {
                    continue;
                }
                open.insert(info.id.clone());
                let places = &self.runtime.pickers.boards.places;
                if places.due(&info.id, info.last_output_at, now) {
                    looks.push(Look {
                        pane: info.id.clone(),
                        pid: entry.pane.process_id(),
                        cwd: entry.cwd_to_read(),
                        project: project.anchor().to_path_buf(),
                    });
                }
            }
        }
        let places = &mut self.runtime.pickers.boards.places;
        places.found.retain(|pane, _| open.contains(pane));
        places.looked.retain(|pane, _| open.contains(pane));
        for look in looks {
            places.out.insert(look.pane.clone());
            places.looked.insert(look.pane.clone(), now);
            let pane = look.pane.clone();
            spawn_worker(
                places
                    .landed
                    .sender(self.runtime.pane_wake_tx.clone(), Wake::BoardPlaces),
                move || (look.pane.clone(), look.read()),
                move |_| (pane, Found::default()),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An agent is looked at once, then only after it prints and never twice
    /// within the gap, nor while a look is out: a landing's own wake starts
    /// nothing. A board closed and opened again looks afresh.
    #[test]
    fn only_output_starts_another_look() {
        let start = crate::pane::TabInfo::new("claude", "/tmp").spawn_at;
        let at = |ms| start + Duration::from_millis(ms);
        let mut places = Places::default();
        assert!(places.due("a", None, at(0)), "never looked at");
        places.out.insert("a".to_owned());
        places.looked.insert("a".to_owned(), at(0));
        assert!(!places.due("a", Some(at(5_000)), at(9_000)), "one is out");
        let main = Checkout {
            branch: "main".to_owned(),
            worktree: String::new(),
        };
        let found = Found {
            read: None,
            row: main.clone(),
        };
        places.landed.land(("a".to_owned(), found));
        places.take_landed(true);
        assert_eq!(places.of("a"), main);
        assert!(!places.due("a", None, at(90_000)), "it printed nothing");
        assert!(!places.due("a", Some(at(0)), at(90_000)), "nor since");
        assert!(!places.due("a", Some(at(500)), at(999)), "too soon");
        assert!(places.due("a", Some(at(500)), at(1_000)));
        places.take_landed(false);
        let none = Checkout::default();
        assert_eq!(places.of("a"), none, "kept from a board now closed");
        assert!(places.due("a", None, at(1_001)));
    }

    /// Two agents in one checkout show the branch the later read found, though
    /// the earlier read lands last, and one in another checkout keeps its own.
    #[test]
    fn a_checkout_has_the_branch_last_read_there() {
        let found = |root: &str, read, branch: &str| Found {
            read: Some((PathBuf::from(root), read)),
            row: Checkout {
                branch: branch.to_owned(),
                worktree: String::new(),
            },
        };
        let mut places = Places::default();
        for (pane, what) in [
            ("a", found("/r", 1, "old")),
            ("c", found("/other", 2, "mine")),
            ("b", found("/r", 4, "new")),
            ("a", found("/r", 3, "old")),
        ] {
            places.landed.land((pane.to_owned(), what));
            places.take_landed(true);
        }
        let branches = ["a", "b", "c"].map(|pane| places.of(pane).branch);
        assert_eq!(branches, ["new", "new", "mine"]);
    }
}
