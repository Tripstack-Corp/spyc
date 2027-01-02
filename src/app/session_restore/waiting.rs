//! The wait for the disks a session's folders are on (#2675). A restore begins
//! once each has answered. The loop gives them [`QUICK`], which a disk that
//! answers never uses up, then goes on, and the picker says which folder is
//! waited for. It is modal, so no tab is opened meanwhile that the restore
//! would end, and nothing is saved, since the session is still the one in the
//! file. `Esc` or `^C` restores what has answered. What the disk says after
//! that starts nothing: it only brings the project's own config.
//!
//! A session saved again during the wait has its jars asked before it comes
//! back, in a picker like the wait's. A second `Esc` was meant for the wait, so
//! it doesn't close that picker, which would drop the restore.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::places::{At, Of, Places, ProjectRead, paths_of};
use crate::app::landing::{Landing, spawn_worker};
use crate::app::{App, Effect, Wake};
use crate::pane::jar::start_mark::AskedMarks;
use crate::state::sessions::{Judged, Manifest, SavedProject};
use crate::ui::pager::list_keys::ListKeys;
use crate::ui::pager::{PagerView, PickerKind};

/// How long the loop waits before it draws what it waits for.
const QUICK: Duration = Duration::from_millis(100);

/// The columns of a folder's or a session's name on the screen that waits.
const NAME_COLS: usize = 60;

/// The looks at a session's folders, and the restore that waits for them.
#[derive(Default)]
pub(in crate::app) struct Restores {
    landed: Landing<Landed>,
    /// Looks begun so far.
    begun: u64,
    waiting: Option<Waiting>,
    /// What the restore under way knows of the disks; nothing at any other time.
    pub(in crate::app) places: Places,
}

struct Landed {
    look: u64,
    answer: Answer,
}

enum Answer {
    Path(PathBuf, At),
    /// `None` if its worker stopped.
    Project(Of, Option<Box<ProjectRead>>),
}

/// A session to restore once its folders have answered.
struct Waiting {
    look: u64,
    asked: Asked,
    places: Places,
    /// What hasn't answered yet.
    paths: BTreeSet<PathBuf>,
    projects: HashSet<Of>,
    /// When it began, as a test's disks count: a look given up before it may
    /// still be held.
    #[cfg(test)]
    began: u64,
}

/// What [`App::restore_session_judged`] was asked.
pub(super) struct Asked {
    pub(super) manifest: Manifest,
    pub(super) judged: Judged,
    pub(super) found: HashSet<PathBuf>,
    pub(super) marks: AskedMarks,
    /// What the session is called once it is back, if not by its own name.
    pub(super) named: Option<String>,
}

impl Waiting {
    fn is_over(&self) -> bool {
        self.paths.is_empty() && self.projects.is_empty()
    }

    fn take(&mut self, answer: Answer) {
        match answer {
            Answer::Path(path, at) => {
                self.paths.remove(&path);
                self.places.note(path, at);
            }
            Answer::Project(of, read) => {
                self.projects.remove(&of);
                self.places.note_project(of, read.map(|read| *read));
            }
        }
    }

    /// The folders with no answer yet.
    fn unanswered(&self) -> BTreeSet<&PathBuf> {
        if self.paths.is_empty() {
            return self.projects.iter().map(|of| &of.start).collect();
        }
        self.paths.iter().collect()
    }

    /// Give the rest of the answers up.
    fn stop(&mut self) {
        for path in std::mem::take(&mut self.paths) {
            self.places.note(path, At::NoAnswer);
        }
        for of in std::mem::take(&mut self.projects) {
            self.places.note_project(of, None);
        }
    }
}

impl Restores {
    /// Whether a restore waits for a disk.
    pub(in crate::app) const fn waits(&self) -> bool {
        self.waiting.is_some()
    }

    /// Give the disks [`QUICK`] to answer.
    fn wait_a_moment(&mut self) {
        let until = Instant::now() + QUICK;
        while let Some(waiting) = self.waiting.as_mut().filter(|w| !w.is_over()) {
            let left = until.saturating_duration_since(Instant::now());
            // A test's disk answers when the test says so, however busy the
            // machine is.
            #[cfg(test)]
            let left = if crate::fs::read_watch::holds_since(
                waiting.began,
                waiting.paths.len() + waiting.projects.len(),
            ) {
                Duration::ZERO
            } else {
                left.max(Duration::from_millis(5))
            };
            if !self.landed.wait(left) && left.is_zero() {
                return;
            }
            for landed in self.landed.drain() {
                if landed.look == waiting.look {
                    waiting.take(landed.answer);
                }
            }
        }
    }
}

impl App {
    /// Restore `asked` once its folders have answered: at once if they do, else
    /// from [`Self::apply_places_looked`] or a key.
    pub(super) fn restore_once_looked(&mut self, asked: Asked) -> Vec<Effect> {
        self.begin_look(asked);
        self.runtime.disks.restores.wait_a_moment();
        let waiting = self.runtime.disks.restores.waiting.as_ref();
        if waiting.is_none_or(Waiting::is_over) {
            return self.restore_what_answered();
        }
        self.show_the_wait();
        Vec::new()
    }

    /// Ask about each folder of `asked`'s projects, each on its own worker.
    fn begin_look(&mut self, asked: Asked) {
        self.runtime.disks.restores.begun += 1;
        let look = self.runtime.disks.restores.begun;
        #[cfg(test)]
        let began = crate::fs::read_watch::mark();
        let mut paths = BTreeSet::new();
        let mut projects: Vec<(Of, SavedProject)> = Vec::new();
        for saved in &asked.manifest.projects {
            paths.extend(paths_of(saved));
            let of = Of::project(saved);
            if !projects.iter().any(|(other, _)| *other == of) {
                projects.push((of, saved.clone()));
            }
        }
        let waits_for = projects.iter().map(|(of, _)| of.clone()).collect();
        for path in paths.clone() {
            let stopped = path.clone();
            let work = move || {
                let at = At::look(&path);
                Answer::Path(path, at)
            };
            self.look_off_loop(look, work, move || Answer::Path(stopped, At::NoAnswer));
        }
        for (of, saved) in projects {
            let (reader, stopped) = (self.state.reader(), of.clone());
            let work = move || Answer::Project(of, Some(Box::new(reader.read(&saved))));
            self.look_off_loop(look, work, move || Answer::Project(stopped, None));
        }
        self.runtime.disks.restores.waiting = Some(Waiting {
            look,
            asked,
            places: Places::default(),
            paths,
            projects: waits_for,
            #[cfg(test)]
            began,
        });
    }

    fn look_off_loop(
        &self,
        look: u64,
        work: impl FnOnce() -> Answer + Send + 'static,
        stopped: impl FnOnce() -> Answer + Send + 'static,
    ) {
        let results = self
            .runtime
            .disks
            .restores
            .landed
            .sender_waking(self.loop_waker(Wake::SessionsJudged));
        let landed = move |answer| Landed { look, answer };
        spawn_worker(
            results,
            crate::state::on_this_root(move || landed(work())),
            move |_| landed(stopped()),
        );
    }

    /// Take in what the disks answered. Whether the frame changed, and the
    /// effects of a restore that waited for the last of them.
    pub(in crate::app) fn apply_places_looked(&mut self) -> (bool, Vec<Effect>) {
        let landed = self.runtime.disks.restores.landed.drain();
        if landed.is_empty() {
            return (false, Vec::new());
        }
        let mut changed = false;
        for Landed { look, answer } in landed {
            let waiting = self.runtime.disks.restores.waiting.as_mut();
            if let Some(waiting) = waiting.filter(|waiting| waiting.look == look) {
                waiting.take(answer);
                changed = true;
            } else if let Answer::Project(of, read) = answer {
                let new = read.and_then(|read| read.new);
                changed |= self.adopt_owed_config(&(of.start, of.anchor), new);
            }
        }
        match &self.runtime.disks.restores.waiting {
            Some(waiting) if waiting.is_over() => (true, self.restore_what_answered()),
            Some(_) if changed => {
                self.show_the_wait();
                (true, Vec::new())
            }
            _ => (changed, Vec::new()),
        }
    }

    /// Begin the restore that waits, by what is known of its folders.
    fn restore_what_answered(&mut self) -> Vec<Effect> {
        let Some(mut waiting) = self.runtime.disks.restores.waiting.take() else {
            return Vec::new();
        };
        waiting.stop();
        let shown = self.wait_is_shown();
        if shown {
            self.state.pending_sessions = None;
            self.state.session_verdicts.clear();
            self.clear_pager();
            self.view.needs_full_repaint = true;
        }
        let named = waiting.asked.named.take();
        let effects = self.by_places(waiting.places, |app| app.restore_looked(waiting.asked));
        if let Some(name) = named {
            self.name_once_restored(name);
        }
        if shown {
            self.keep_through_a_late_esc();
        }
        effects
    }

    /// Have the picker in which a restore that waited now asks its session's
    /// jars stay at a key meant for the wait.
    fn keep_through_a_late_esc(&mut self) {
        let view = self.view.project_mut().pager.as_mut();
        if let Some(view) = view.filter(|v| v.list_keys == Some(ListKeys::SESSION_COMING)) {
            view.list_keys = Some(ListKeys::SESSION_GOES_ON);
        }
    }

    /// Whether the picker that [`Self::keep_through_a_late_esc`] kept is open, in
    /// view or under its help: a restore that waited asks its session's jars.
    pub(in crate::app) fn restore_goes_on(&self) -> bool {
        self.state.pending_sessions.is_some()
            && self.is_open_under(|view| view.list_keys == Some(ListKeys::SESSION_GOES_ON))
    }

    /// Run `restore` with `places` for what the disks say.
    pub(in crate::app) fn by_places<T>(
        &mut self,
        places: Places,
        restore: impl FnOnce(&mut Self) -> T,
    ) -> T {
        self.runtime.disks.restores.places = places;
        let done = restore(self);
        let places = std::mem::take(&mut self.runtime.disks.restores.places);
        self.note_real_dirs(|dir| places.known(dir));
        done
    }

    /// Note what each open project's folders are on disk, where `real` knows.
    pub(super) fn note_real_dirs(&mut self, real: impl Fn(&Path) -> Option<PathBuf>) {
        let mut known = Vec::new();
        for project in self.state.open_projects() {
            for dir in [project.anchor(), project.start_dir.as_path()] {
                known.extend(real(dir).map(|real| (dir.to_path_buf(), real)));
            }
        }
        for (dir, real) in known {
            self.state.note_real_dir(&dir, real);
        }
    }

    /// Have the session a restore was just asked for go by `name` once it is
    /// back: a restore that waits hasn't taken it yet.
    pub(in crate::app) fn name_once_restored(&mut self, name: String) {
        match self.runtime.disks.restores.waiting.as_mut() {
            Some(waiting) => waiting.asked.named = Some(name),
            None => self.state.session_name = Some(name),
        }
    }

    fn wait_is_shown(&mut self) -> bool {
        self.state.pending_sessions.is_some()
            && (self.view.project_mut())
                .view_that(|view| view.picker == Some(PickerKind::Sessions))
                .is_some()
    }

    /// Say on the screen which folders the restore waits for, and what goes on
    /// without them.
    fn show_the_wait(&mut self) {
        let Some(waiting) = &self.runtime.disks.restores.waiting else {
            return;
        };
        let manifest = waiting.asked.manifest.clone();
        let judged = waiting.asked.judged.clone();
        let mut says = vec![String::new(), "  waiting for a disk to answer:".to_owned()];
        says.extend(waiting.unanswered().into_iter().map(|path| {
            let path = crate::paths::display_tilde(path);
            format!("    {}", spyc_jar::clean::shown_path(&path, NAME_COLS))
        }));
        says.push(String::new());
        says.push("  Esc goes on without it: its list fills once it answers, and a tab".to_owned());
        says.push("  there that no longer runs stays saved, unopened".to_owned());
        if !self.wait_is_shown() {
            let name = spyc_jar::clean::shown(&manifest.name, NAME_COLS);
            let title = format!("restoring {name}");
            self.open_session_picker(&title, vec![manifest], vec![Some(judged)]);
        }
        let picker =
            (self.view.project_mut()).view_that(|view| view.picker == Some(PickerKind::Sessions));
        if let Some(view) = picker {
            // The session's own row, under the one for a new session.
            view.lines.truncate(Self::SESSION_PICKER_HEADER_ROWS + 1);
            view.lines.extend(PagerView::new_plain("", says).lines);
            view.list_keys = Some(ListKeys::SESSION_WAITS);
            self.view.needs_full_repaint = true;
        }
    }

    /// A key while a restore waits for a disk: `Esc` and `^C` go on without it,
    /// and what picks a session does nothing. Once it has gone on and asks the
    /// session's jars, the first two only say which key drops it. `None` for any
    /// other key, and for one typed into a search.
    pub(in crate::app) fn handle_waiting_restore(&mut self, key: KeyEvent) -> Option<Vec<Effect>> {
        let waits = self.runtime.disks.restores.waits();
        if !(waits || self.restore_goes_on()) || !self.picker_in_view(PickerKind::Sessions) {
            return None;
        }
        let view = self.view.project_mut().pager.as_mut()?;
        if view.is_typing_search() {
            return None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let goes_on = match key.code {
            KeyCode::Esc => true,
            KeyCode::Char('c') => ctrl,
            _ => false,
        };
        if goes_on && waits {
            return Some(self.restore_what_answered());
        }
        if goes_on {
            view.flash = Some("still checking its jars: q drops the restore".into());
            return Some(Vec::new());
        }
        matches!(
            key.code,
            KeyCode::Enter | KeyCode::Char('n' | 'N' | '1'..='9')
        )
        .then(Vec::new)
    }

    /// Give up a restore that waits for a disk, its session left as saved.
    /// Whether one did.
    pub(in crate::app) fn drop_waiting_restore(&mut self) -> bool {
        let Some(waiting) = self.runtime.disks.restores.waiting.take() else {
            return false;
        };
        let name = spyc_jar::clean::shown(&waiting.asked.manifest.name, NAME_COLS);
        if let Some(named) = waiting.asked.named {
            self.state.session_name = Some(named);
        }
        self.state.flash_info(format!(
            "{name} wasn't restored: it stays saved, and `spyc -r` offers it"
        ));
        true
    }
}
