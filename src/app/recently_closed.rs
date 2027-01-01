//! Which closed projects the switcher (`Space j`) lists after the open ones
//! (#99, `docs/archive/PROJECTS_PLAN.md` §3): this spyc's own, and every
//! project a spyc that has quit had open or had closed, newest first and one
//! per anchor. The saved sessions are read, and their spycs and directories
//! looked at, on a worker, so the switcher opens at once with the open
//! projects and the closed rows follow it.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use super::landing::{Landing, spawn_worker};
use super::pane_starts::ClosedStart;
use super::state::{ProjectId, RECENTLY_CLOSED, newest_per_anchor};
use super::{App, Wake};
use crate::state::sessions::{ClosedProject, Manifest};

mod looks;

/// How long the switcher's rows wait for the disks: one that hasn't answered by
/// then has its row all the same, which says so.
const QUICK: Duration = Duration::from_millis(300);

/// What spyc keeps of closed projects beside the Model.
#[derive(Default)]
pub(super) struct Closed {
    /// Where the switcher's rows land (`spawn_closed_rows`). Drained by
    /// `apply_closed_rows`, which keeps only the rows for
    /// `latest.closed_rows`, the switcher opened last.
    pub(super) rows: Landing<ClosedRows>,
    /// By tab id, the starts of their tabs (`as_its_starts_left_it`).
    pub(super) starts: BTreeMap<String, ClosedStart>,
    looks: looks::Looks,
    /// Those the switcher lists whose disk hasn't answered.
    silent: Vec<ProjectId>,
}

/// Whether the switcher lists a closed project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Listed {
    Yes,
    /// Its disk hasn't said whether it can be opened.
    Silent,
    /// It is open here, or has no directory left to open at.
    No,
}

/// What one read of the saved sessions found for a switcher.
pub(super) struct ClosedRows {
    /// Which switcher it is for (`Latest::closed_rows`).
    seq: u64,
    /// The project the switcher opened in.
    project: ProjectId,
    /// The rows, or why the read stopped.
    rows: Result<Vec<(ClosedProject, Listed)>, String>,
}

/// The closed projects to list, newest first: `own`, this spyc's, and from
/// each of `saved` but this spyc's own file (`own_id`), which `own` is newer
/// than, the projects a spyc that has quit had open, as closed when it last
/// saved, and those it had closed. A spyc still running has its projects open
/// and its closed ones to reopen itself, so its file adds none, and no
/// project anchored or started where one of its open ones is is listed. A
/// file naming no pid, as 2.2 wrote them, can't say whether its spyc has
/// quit, so it adds none either. `look` says of each in turn whether it is
/// listed, asked of as many at once as there is room for. Each anchor's newest
/// is kept before any is dropped, and no more than [`RECENTLY_CLOSED`].
pub(super) fn recently_closed(
    own: &[ClosedProject],
    saved: &[(Manifest, bool)],
    own_id: Option<u64>,
    look: impl Fn(&[ClosedProject]) -> Vec<Listed>,
) -> Vec<(ClosedProject, Listed)> {
    let mut candidates = own.to_vec();
    let mut elsewhere: Vec<(&Path, &Path)> = Vec::new();
    for (manifest, running) in saved.iter().filter(|(m, _)| Some(m.id) != own_id) {
        if *running {
            elsewhere.extend(
                manifest
                    .projects
                    .iter()
                    .map(|p| (p.anchor(), p.start_dir.as_path())),
            );
            continue;
        }
        if manifest.pid.is_none() {
            continue;
        }
        candidates.extend(manifest.projects.iter().map(|project| ClosedProject {
            closed_secs: manifest.epoch_secs,
            project: project.clone(),
        }));
        candidates.extend_from_slice(&manifest.closed_projects);
    }
    let mut candidates = newest_per_anchor(candidates);
    candidates.retain(|closed| {
        let (anchor, start) = (closed.project.anchor(), closed.project.start_dir.as_path());
        !elsewhere.iter().any(|(a, s)| *a == anchor || *s == start)
    });
    let mut candidates = candidates.into_iter();
    let mut rows = Vec::new();
    while rows.len() < RECENTLY_CLOSED {
        let room = RECENTLY_CLOSED - rows.len();
        let next: Vec<ClosedProject> = candidates.by_ref().take(room).collect();
        if next.is_empty() {
            break;
        }
        let listed = look(&next);
        rows.extend(
            next.into_iter()
                .zip(listed)
                .filter(|(_, l)| *l != Listed::No),
        );
    }
    rows
}

/// How long before `now` a project closed, for its switcher row: `closed <1m`,
/// `closed 5m`, `closed 3h`, `closed 2d`.
pub(super) fn closed_ago(closed_secs: u64, now: u64) -> String {
    let secs = now.saturating_sub(closed_secs);
    match secs {
        0..60 => "closed <1m".to_owned(),
        60..3_600 => format!("closed {}m", secs / 60),
        3_600..86_400 => format!("closed {}h", secs / 3_600),
        _ => format!("closed {}d", secs / 86_400),
    }
}

impl App {
    /// Read the closed rows for the switcher just opened, on a worker
    /// ([`recently_closed`]): the saved sessions, whether each one's spyc
    /// still runs, and which projects have a directory left. A switcher
    /// opened since supersedes one still being read.
    pub(super) fn spawn_closed_rows(&mut self) {
        self.runtime.latest.closed_rows += 1;
        let seq = self.runtime.latest.closed_rows;
        let project = self.state.active;
        let own = self.state.closed_projects.clone();
        let own_id = self.state.session_id;
        let open = self.open_dirs();
        let looks = self.runtime.closed.looks.clone();
        let dir = crate::state::sessions::sessions_dir();
        let results = self
            .runtime
            .closed
            .rows
            .sender(self.runtime.pane_wake_tx.clone(), Wake::ClosedRows);
        let cooking = self.start_cooking();
        let work = move || {
            let _cooking = cooking;
            let saved: Vec<(Manifest, bool)> = dir
                .as_deref()
                .map_or_default(crate::state::sessions::load_manifests_in)
                .into_iter()
                .map(|manifest| {
                    let running = manifest.running();
                    (manifest, running)
                })
                .collect();
            let look = |next: &[ClosedProject]| {
                let begun: Vec<_> = next.iter().map(|c| looks.begin(&c.project)).collect();
                let until = Instant::now() + QUICK;
                let listed = |(closed, look): (&ClosedProject, &looks::Look)| {
                    let found = look.by(until);
                    let dirs = found.as_ref().map_or_else(
                        || super::projects::named_dirs(&closed.project),
                        |found| found.dirs.clone(),
                    );
                    match found {
                        _ if super::projects::opened_in(&open, &dirs) => Listed::No,
                        Some(found) if found.opens => Listed::Yes,
                        Some(_) => Listed::No,
                        None => Listed::Silent,
                    }
                };
                next.iter().zip(&begun).map(listed).collect()
            };
            let rows = recently_closed(&own, &saved, own_id, look);
            ClosedRows {
                seq,
                project,
                rows: Ok(rows),
            }
        };
        spawn_worker(results, work, move |why| ClosedRows {
            seq,
            project,
            rows: Err(why),
        });
    }

    /// What the switcher says of when `closed` closed, and of a disk that
    /// hasn't answered.
    pub(super) fn closed_marker(&self, closed: &ClosedProject, now: u64) -> String {
        let ago = closed_ago(closed.closed_secs, now);
        if self.runtime.closed.silent.contains(&closed.project.id) {
            return format!("{ago}, no answer from its disk");
        }
        ago
    }

    /// Add the rows read for the switcher opened last to it, while it is
    /// still open where it opened. Drained every pre-recv scan, so the landing
    /// never holds rows for a later switcher. Returns whether the frame
    /// changed.
    pub(crate) fn apply_closed_rows(&mut self) -> bool {
        let landed = self.runtime.closed.rows.drain();
        let latest = self.runtime.latest.closed_rows;
        let Some(found) = landed.into_iter().find(|rows| rows.seq == latest) else {
            return false;
        };
        if found.project != self.state.active {
            return false;
        }
        match found.rows {
            Ok(rows) => {
                let silent = rows.iter().filter(|(_, listed)| *listed == Listed::Silent);
                self.runtime.closed.silent = silent.map(|(closed, _)| closed.project.id).collect();
                let rows: Vec<_> = rows.into_iter().map(|(closed, _)| closed).collect();
                !rows.is_empty() && self.show_closed_rows(rows)
            }
            Err(why) => {
                self.state.flash_error(format!("closed projects: {why}"));
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::sessions::{SavedProject, parse_manifest};
    use crate::ui::pager::list_keys::ListKeys;
    use serde_json::json;
    use std::path::PathBuf;

    fn project(dir: &str) -> serde_json::Value {
        json!({
            "id": ProjectId::new(), "home": dir, "label": dir, "start_dir": dir,
            "pane_height_pct": 30
        })
    }

    fn closed(dir: &str, closed_secs: u64) -> ClosedProject {
        serde_json::from_value(json!({ "closed_secs": closed_secs, "project": project(dir) }))
            .expect("a closed project")
    }

    /// A saved session `id`, last saved at `epoch_secs`, with `open` open and
    /// `shut` closed.
    fn session(id: u64, epoch_secs: u64, open: &[&str], shut: &[(&str, u64)]) -> Manifest {
        let projects: Vec<_> = open.iter().map(|dir| project(dir)).collect();
        let closed: Vec<_> = shut
            .iter()
            .map(|(dir, secs)| json!({ "closed_secs": secs, "project": project(dir) }))
            .collect();
        parse_manifest(json!({
            "version": 2, "id": id, "epoch_secs": epoch_secs, "pid": 1, "process_started": 1,
            "projects": projects, "closed_projects": closed
        }))
        .expect("a session")
    }

    fn listed(rows: &[(ClosedProject, Listed)]) -> Vec<(PathBuf, u64)> {
        rows.iter()
            .map(|(c, _)| (c.project.anchor().to_path_buf(), c.closed_secs))
            .collect()
    }

    /// A look that lists each that `lists`.
    fn each(lists: impl Fn(&SavedProject) -> bool) -> impl Fn(&[ClosedProject]) -> Vec<Listed> {
        move |next| {
            let listed = |c: &ClosedProject| {
                if lists(&c.project) {
                    Listed::Yes
                } else {
                    Listed::No
                }
            };
            next.iter().map(listed).collect()
        }
    }

    fn pairs(rows: &[(&str, u64)]) -> Vec<(PathBuf, u64)> {
        rows.iter().map(|(d, s)| (PathBuf::from(d), *s)).collect()
    }

    fn list(own: &[ClosedProject], saved: &[(Manifest, bool)]) -> Vec<(PathBuf, u64)> {
        listed(&recently_closed(own, saved, Some(1), each(|_| true)))
    }

    /// This spyc's closed projects, an earlier spyc's open ones as closed when
    /// it saved, and its closed ones, newest first.
    #[test]
    fn own_and_quit_spycs_projects_are_listed_newest_first() {
        let own = [closed("/a", 50)];
        let saved = [(session(2, 40, &["/b"], &[("/c", 60)]), false)];
        assert_eq!(
            list(&own, &saved),
            pairs(&[("/c", 60), ("/a", 50), ("/b", 40)])
        );
    }

    /// A running spyc's file adds nothing, and none of its open projects is
    /// listed from elsewhere, by anchor or start dir.
    #[test]
    fn a_running_spycs_projects_are_not_listed() {
        let own = [closed("/a", 50), closed("/b", 50)];
        let mut running = session(2, 90, &["/a"], &[("/c", 80)]);
        running.projects[0].home = None;
        running.projects[0].start_dir = PathBuf::from("/a");
        let mut started_in_b = session(3, 90, &["/elsewhere"], &[]);
        started_in_b.projects[0].start_dir = PathBuf::from("/b");
        let saved = [(running, true), (started_in_b, true)];
        assert_eq!(list(&own, &saved), Vec::<(PathBuf, u64)>::new());
    }

    /// A file naming no pid, as 2.2 wrote them, may be a spyc still running,
    /// and its agents' conversations aren't held, so it adds nothing.
    #[test]
    fn a_file_naming_no_pid_adds_nothing() {
        let mut old = session(2, 90, &["/a"], &[("/b", 80)]);
        old.pid = None;
        assert_eq!(
            list(&[], &[(old, false)]),
            [] as [(std::path::PathBuf, u64); 0]
        );
    }

    /// This spyc's own file is older than its own state, so it adds nothing.
    #[test]
    fn this_spycs_own_file_is_skipped() {
        let saved = [(session(1, 90, &["/a"], &[("/b", 80)]), false)];
        assert_eq!(list(&[], &saved), [] as [(std::path::PathBuf, u64); 0]);
    }

    /// The newest close of an anchor is the one listed, even when a newer one
    /// is then dropped as open, so an older one never shows through.
    #[test]
    fn each_anchor_is_listed_once_as_it_closed_last() {
        let own = [closed("/a", 50)];
        let mut newest = session(2, 70, &["/a"], &[]);
        newest.projects[0].start_dir = PathBuf::from("/s");
        let saved = [
            (newest, false),
            (session(3, 30, &["/b"], &[("/a", 20)]), false),
        ];
        assert_eq!(list(&own, &saved), pairs(&[("/a", 70), ("/b", 30)]));
        let rows = recently_closed(
            &own,
            &saved,
            Some(1),
            each(|p| p.start_dir != Path::new("/s")),
        );
        assert_eq!(listed(&rows), pairs(&[("/b", 30)]));
    }

    /// An app with its switcher open on its one project, and nothing read.
    fn switcher_open() -> App {
        let mut app = App::test_app(std::env::temp_dir());
        app.open_project_switcher();
        // The worker the switcher started lands on the channel replaced here.
        app.runtime.closed.rows = Landing::default();
        app
    }

    fn land(app: &App, seq: u64, project: ProjectId) {
        app.runtime.closed.rows.land(ClosedRows {
            seq,
            project,
            rows: Ok(vec![(closed("/a", 1), Listed::Yes)]),
        });
    }

    fn rows(app: &App) -> usize {
        app.state.pending_projects.as_ref().map_or(0, Vec::len)
    }

    /// The rows read for the switcher open now are listed in it.
    #[test]
    fn the_rows_read_for_this_switcher_are_listed() {
        let mut app = switcher_open();
        let (seq, here) = (app.runtime.latest.closed_rows, app.state.active);
        land(&app, seq, here);
        assert!(app.apply_closed_rows());
        assert_eq!(rows(&app), 2);
        let pager = app.view.project().pager.as_ref().expect("the switcher");
        assert_eq!(pager.list_keys, Some(ListKeys::PROJECTS_AND_CLOSED));
    }

    /// Rows read for a switcher opened before this one, or in another
    /// project, or once the switcher has closed, are dropped.
    #[test]
    fn rows_read_for_another_switcher_are_dropped() {
        let mut app = switcher_open();
        let (seq, here) = (app.runtime.latest.closed_rows, app.state.active);
        land(&app, seq - 1, here);
        land(&app, seq, ProjectId::new());
        assert!(!app.apply_closed_rows());
        assert_eq!(rows(&app), 1);
        app.clear_pending_pickers();
        land(&app, seq, here);
        assert!(!app.apply_closed_rows());
        assert!(app.runtime.closed.rows.is_empty());
    }

    /// Rows read for a switcher the help covers land in it, under the help,
    /// so `q` brings the switcher back with them.
    #[test]
    fn rows_land_in_a_switcher_under_the_help() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = switcher_open();
        let (seq, here) = (app.runtime.latest.closed_rows, app.state.active);
        let press = |app: &mut App, c: char| {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
                .unwrap();
        };
        press(&mut app, 'H');
        land(&app, seq, here);
        assert!(!app.apply_closed_rows(), "the help in view changed");
        press(&mut app, 'q');
        assert_eq!(rows(&app), 2);
        let pager = app.view.project().pager.as_ref().expect("the switcher");
        assert_eq!(pager.lines.len(), 2, "the closed row isn't drawn");
    }

    /// Rows read for a switcher another pager has since covered land in
    /// neither.
    #[test]
    fn rows_never_land_in_a_pager_over_the_switcher() {
        let mut app = switcher_open();
        let (seq, here) = (app.runtime.latest.closed_rows, app.state.active);
        app.set_pager(crate::ui::pager::PagerView::new_plain(
            "other",
            vec!["x".to_owned()],
        ));
        land(&app, seq, here);
        assert!(!app.apply_closed_rows());
        let pager = app.view.project().pager.as_ref().expect("the other pager");
        assert_eq!((pager.title.as_str(), pager.lines.len()), ("other", 1));
        assert_eq!(rows(&app), 1);
    }

    /// A project open here, or with no directory left, isn't listed, and the
    /// rest are cut to five after those are dropped.
    #[test]
    fn only_five_that_can_be_reopened_are_listed() {
        let own: Vec<_> = ["/open", "/gone", "/1", "/2", "/3", "/4", "/5", "/6"]
            .into_iter()
            .enumerate()
            .map(|(i, dir)| closed(dir, 100 - i as u64))
            .collect();
        let rows = recently_closed(
            &own,
            &[],
            None,
            each(|p| {
                !["/open", "/gone"]
                    .iter()
                    .any(|dir| p.anchor() == Path::new(dir))
            }),
        );
        assert_eq!(
            listed(&rows),
            pairs(&[("/1", 98), ("/2", 97), ("/3", 96), ("/4", 95), ("/5", 94)])
        );
    }

    #[test]
    fn how_long_ago_reads_in_the_largest_whole_unit() {
        let now = 1_000_000;
        for (ago, said) in [
            (0, "closed <1m"),
            (59, "closed <1m"),
            (60, "closed 1m"),
            (3_599, "closed 59m"),
            (3_600, "closed 1h"),
            (86_399, "closed 23h"),
            (86_400, "closed 1d"),
            (10 * 86_400, "closed 10d"),
        ] {
            assert_eq!(closed_ago(now - ago, now), said, "{ago}s");
        }
        assert_eq!(closed_ago(now + 5, now), "closed <1m", "a clock behind");
    }
}
