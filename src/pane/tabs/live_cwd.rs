//! Where a tab's program is now, as the tab's line and the agent strip show it.
//! The look reads the folder's disk, which may not answer, so it runs on a thread
//! of its own, at most one at a time and once a [`LIVE_CWD_TTL`], and the landing
//! wakes the loop. A frame asks for the look, so a tab out of view costs none, and
//! one it asks for too soon is owed: a `cd` straight after another isn't missed
//! (#2795).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use super::TabEntry;
use crate::fs::WakingSender;
use crate::pane::PaneWake;
use crate::remote::far_path;

/// How long after one look the next may begin. A bound on how often a thread
/// is made for it, not on any frame.
const LIVE_CWD_TTL: Duration = Duration::from_secs(1);

/// Where a lookup found a tab's program.
struct Found {
    cwd: PathBuf,
    /// Whether that is another folder than the one the tab started in, however
    /// the two are spelled: the system gives `cwd` with every link resolved.
    moved: bool,
}

impl Found {
    /// Reads the disk, so it is for the lookup's own thread.
    fn new(cwd: PathBuf, start: &Path) -> Self {
        let moved = cwd != start && !crate::fs::ops::same_file(&cwd, start);
        Self { cwd, moved }
    }
}

/// What a tab knows of where its program is.
#[derive(Default)]
pub(super) struct LiveCwd {
    /// `None` until the first lookup succeeds.
    found: Option<Found>,
    /// The lookup in flight, if one is.
    lookup: Option<Receiver<Option<Found>>>,
    looked_at: Option<Instant>,
    /// A frame showed output that the last look may have come before, and
    /// couldn't have another yet.
    owed: bool,
}

impl LiveCwd {
    /// When another look may begin.
    fn may_look_at(&self) -> Option<Instant> {
        self.looked_at.map(|at| at + LIVE_CWD_TTL)
    }
}

impl TabEntry {
    /// PURE `&self` read for the draw pass: the last resolved live cwd of the
    /// subprocess, or the spawn-time cwd until the first look lands. Never
    /// blocks, never spawns, never mutates.
    pub fn live_cwd(&self) -> PathBuf {
        self.live_cwd
            .found
            .as_ref()
            .map_or_else(|| self.info.cwd.clone(), |found| found.cwd.clone())
    }

    /// [`Self::live_cwd`] for a reader of what is there: the folder of a tab on
    /// another host as a column holds it, which is none here, since one here may
    /// have the same path.
    pub fn cwd_to_read(&self) -> PathBuf {
        let Some(far) = &self.info.far else {
            return self.live_cwd();
        };
        far_path::held(&far.host, &self.info.cwd).unwrap_or_else(|| far_path::ROOT.into())
    }

    /// [`Self::live_cwd`] as the divider shows it, and whether the program has
    /// left the folder the tab started in, which keeps the user's spelling.
    /// Only for show: a link's own parents aren't its folder's, so whoever
    /// looks for a repo from it needs the resolved path.
    pub fn shown_cwd(&self) -> (&Path, bool) {
        match &self.live_cwd.found {
            Some(found) if found.moved => (&found.cwd, true),
            _ => (&self.info.cwd, false),
        }
    }

    /// Record that the child has moved to `cwd`, as a landed look would.
    #[cfg(test)]
    pub fn set_live_cwd(&mut self, cwd: PathBuf) {
        self.live_cwd.found = Some(Found::new(cwd, &self.info.cwd));
    }

    /// `&mut` settle step (called from `prepare_panes`, NOT the draw): pick up
    /// what a look has landed, then begin another, whose landing calls `wake`,
    /// or owe it when it is too soon.
    pub fn refresh_live_cwd(&mut self, wake: PaneWake) {
        self.land_live_cwd();
        let now = Instant::now();
        let live = &mut self.live_cwd;
        if live.lookup.is_none() && live.may_look_at().is_none_or(|at| at <= now) {
            self.look_for_cwd(now, wake);
        } else {
            let output = self.info.last_output_at;
            live.owed |= output.is_some_and(|out| live.looked_at.is_some_and(|at| at <= out));
        }
    }

    /// Pick up the look that finished, if one did: whether the folder shown is
    /// another now. One whose thread died without an answer ends too, so the
    /// next can start.
    pub fn land_live_cwd(&mut self) -> bool {
        let landed = match self.live_cwd.lookup.as_ref().map(Receiver::try_recv) {
            None | Some(Err(TryRecvError::Empty)) => return false,
            Some(Err(TryRecvError::Disconnected)) => None,
            Some(Ok(found)) => found,
        };
        self.live_cwd.lookup = None;
        let Some(found) = landed else {
            return false;
        };
        // The divider shows one spelling of it, the agent strip the other.
        let shows = |tab: &Self| (tab.live_cwd(), tab.shown_cwd().1);
        let before = shows(self);
        self.live_cwd.found = Some(found);
        before != shows(self)
    }

    /// When the look owed may begin; `None` with none owed, or one in flight,
    /// whose landing wakes the loop.
    pub fn live_cwd_due(&self) -> Option<Instant> {
        let live = &self.live_cwd;
        (live.owed && live.lookup.is_none())
            .then(|| live.may_look_at())
            .flatten()
    }

    /// Look now where the program is, on a thread that calls `wake` once it has
    /// landed.
    pub fn look_for_cwd(&mut self, now: Instant, wake: PaneWake) {
        self.live_cwd.owed = false;
        let Some(pid) = self.pane.process_id() else {
            return;
        };
        self.live_cwd.looked_at = Some(now);
        let (tx, rx) = mpsc::channel();
        self.live_cwd.lookup = Some(rx);
        let tx = WakingSender::new(tx, wake);
        let start = self.info.cwd.clone();
        let thread = crate::threads::refusable(std::thread::Builder::new());
        // One refused drops `tx`, which ends the lookup: a later frame asks
        // again.
        let _ = thread.spawn(move || {
            let cwd = crate::proc_cwd::cwd_for_pid(pid);
            let _ = tx.send(cwd.map(|cwd| Found::new(cwd, &start)));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::dummy_tab;
    use super::*;
    use std::sync::Arc;

    /// A tab whose look began just now, and what lands it.
    fn looking() -> (TabEntry, mpsc::Sender<Option<Found>>) {
        let mut entry = dummy_tab();
        let (tx, rx) = mpsc::channel();
        entry.live_cwd.lookup = Some(rx);
        entry.live_cwd.looked_at = Some(entry.info.spawn_at);
        (entry, tx)
    }

    #[test]
    fn live_cwd_reads_cache_purely_and_refresh_picks_up_landed() {
        let start = dummy_tab().info.cwd;
        let there = PathBuf::from("/tmp/spyc-live-cwd-test");
        let (mut entry, tx) = looking();
        tx.send(Some(Found::new(there.clone(), &start))).unwrap();
        assert_eq!(entry.live_cwd(), start, "until it is picked up");
        entry.refresh_live_cwd(Arc::new(|| {}));
        assert_eq!(entry.live_cwd(), there);
    }

    /// A lookup whose thread died without an answer ends, so the next one
    /// can start.
    #[test]
    fn a_dead_lookup_ends_its_flight() {
        let (mut entry, tx) = looking();
        drop(tx);
        entry.refresh_live_cwd(Arc::new(|| {}));
        assert!(entry.live_cwd.lookup.is_none());
    }

    /// Only a look that lands another folder than the one shown changes what is
    /// shown.
    #[test]
    fn a_look_that_finds_the_same_folder_changes_nothing() {
        let start = dummy_tab().info.cwd;
        let there = PathBuf::from("/tmp/spyc-live-cwd-test");
        let (mut entry, tx) = looking();
        tx.send(Some(Found::new(there.clone(), &start))).unwrap();
        assert!(entry.land_live_cwd());
        let (again, rx) = mpsc::channel();
        again.send(Some(Found::new(there, &start))).unwrap();
        entry.live_cwd.lookup = Some(rx);
        assert!(!entry.land_live_cwd(), "where it was");
        assert!(!entry.land_live_cwd(), "with nothing landed");
    }

    /// The agent strip names the folder as the system does, with every link
    /// resolved ([`TabEntry::live_cwd`]), so the first look at a tab started
    /// through a link changes the screen, though the divider reads as before.
    #[test]
    fn a_folder_found_by_another_spelling_changes_what_is_shown() {
        let tmp = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(tmp.path()).unwrap().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = real.with_file_name("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let (mut entry, tx) = looking();
        entry.info.cwd.clone_from(&link);
        tx.send(Some(Found::new(real.clone(), &link))).unwrap();
        assert!(entry.land_live_cwd(), "the strip reads otherwise");
        assert_eq!(entry.shown_cwd(), (link.as_path(), false), "no move");
        let (again, rx) = mpsc::channel();
        again.send(Some(Found::new(real, &link))).unwrap();
        entry.live_cwd.lookup = Some(rx);
        assert!(!entry.land_live_cwd(), "where it was");
    }

    /// A frame owes a look only for output since the last one began: a tab at
    /// rest, drawn for something else, wakes nothing.
    #[test]
    fn a_look_is_owed_for_output_since_the_last_alone() {
        let (mut entry, tx) = looking();
        tx.send(None).unwrap();
        entry.refresh_live_cwd(Arc::new(|| {}));
        assert_eq!(entry.live_cwd_due(), None, "no output came");
        entry.info.last_output_at = Some(entry.info.spawn_at);
        entry.refresh_live_cwd(Arc::new(|| {}));
        let began = entry.live_cwd.looked_at.unwrap();
        assert_eq!(entry.live_cwd_due(), Some(began + LIVE_CWD_TTL));
    }
}
