//! A quit's end of the tabs still starting: `:q`, and `spyc shutdown`, end
//! every tab's program, a tab whose start is still on its worker included, as
//! they end a landed tab's.
//!
//! By then the teardown has ended each tab's stand-in, which tells its start
//! the tab wants nothing (`jar::Watch::wanted`): a start not yet past its
//! jar's welcome gives up and ends that jar itself. The teardown then waits
//! for every start to land, with no clock of its own for one here: each wait
//! a start makes ends once its tab is gone or at that wait's own bound, one
//! for an `ssh` at once (`remote::given_up`), and `landing::spawn_worker` lands
//! what every start returns, a panic's included. A pane that lands is ended as
//! a landed tab's is, and its jar is sent what spyc queued for it. The quit
//! saved the session before any of this, so what a start is then found to have
//! begun is saved after it (`App::save_what_a_quit_ended`).
//!
//! A start that lands no pane may leave a program running: one it was to take
//! back from its old jar, or a restart's to end first, as while it waits for
//! a slow `spyc-jar` (#1926). That program is ended through its own jar
//! (`jar::LeftJar`), for a quit and for a tab closed meanwhile alike, unless
//! an open tab has that jar since. A quit and a handover wait for it, and name
//! one whose jar doesn't answer (`App::see_closes_out`).
//!
//! A `^c`, or the end of the quit's time for other hosts, leaves the starts there
//! once no start here is waited for. With its tab closed none asks its jar for
//! anything more, and one that has asked by then lets its jar go as this process
//! ends: the next spyc takes it.
//!
//! A closed project's tab is saved as it started too, and what its start began
//! is noted for the project to be opened again with (`ClosedStart`): until then
//! nothing says whether a program ran, so the project waits, unless its save
//! names the program the tab had, seen to have ended, and the start has begun
//! nothing in its place: closed, it won't (`Forget::closed`). A tab on another
//! host holds up nothing here (#2764): its start gives up the `ssh` it waits for
//! (`remote::given_up`), and the tab, opened again, asks its host.

use super::{App, Earlier, Pane, PaneStart, ProjectId, Taking, jar};
use crate::app::closes::{AtQuit, FAR_POLL, end_each_at_quit, leaves_far};
use crate::pane::earlier::Forget;
use crate::state::sessions::{SavedProgramState, SavedProject, SavedTab};

/// What a save is to say of a tab whose start has landed since it was made: the
/// jar and program that start had, or none, as it ran nothing.
#[derive(Clone)]
struct Began {
    socket: Option<std::path::PathBuf>,
    process: Option<jar::JarProcess>,
    program: Option<jar::JarProcess>,
    told: bool,
}

impl Began {
    /// `tab`, saved as it started, as it was left; or, saved as taken back and
    /// told to end since, as that. Whether it was either.
    fn name(self, tab: &mut SavedTab) -> bool {
        if !jar::start_mark::mid_start(tab) {
            return self.told && self.program == tab.jar_program && told_to_end(tab);
        }
        // The save names its jar already.
        if self.told && self.program.is_some() && self.program == tab.jar_program {
            tab.program_state = SavedProgramState::ToldToEnd;
            return true;
        }
        tab.jar_socket = self.socket;
        tab.jar_process = self.process;
        tab.jar_program = self.program;
        tab.program_state = match self.program {
            None => SavedProgramState::Ended,
            Some(_) if self.told => SavedProgramState::ToldToEnd,
            Some(_) => SavedProgramState::Running,
        };
        true
    }
}

/// `tab`, saved with a program that ran, as one whose program a quit, or its
/// project's closing, told to end (#2788). Whether it was one.
fn told_to_end(tab: &mut SavedTab) -> bool {
    let ran = tab.program_state == SavedProgramState::Running;
    if ran {
        tab.program_state = SavedProgramState::ToldToEnd;
    }
    ran
}

/// The program `start` was to take back or to end first, still in its own jar,
/// where the caller ends it (`jar::LeftJar`): told to. One that has ended there
/// ended by itself, and the jar has only its exit.
fn left_running(start: &PaneStart) -> Option<Began> {
    let (_, left) = start.left.as_ref()?;
    jar::held(Some(&left.socket), left.process)?;
    let program = left.program.filter(|p| jar::program_runs(*p))?;
    Some(Began {
        socket: Some(left.socket.clone()),
        process: left.process,
        program: Some(program),
        told: true,
    })
}

/// The start of a tab whose project closed meanwhile.
pub(in crate::app) struct ClosedStart {
    /// Which start: a project closed again as its tab starts again has another
    /// under the tab's id, and the earlier one may land first.
    start: Option<jar::Watch>,
    forget: Forget,
    /// What it began, once it has landed.
    began: Option<Began>,
}

impl ClosedStart {
    /// Whether nothing says yet what `tab`, saved as it started, runs.
    fn untold(&self, tab: &SavedTab) -> bool {
        let begun = !self.forget.follows_an_end() || self.forget.still_goes_by().is_none();
        self.began.is_none() && (begun || tab.jar_program.is_none())
    }
}

impl App {
    /// End the program of every tab whose start was in flight at the quit,
    /// once its start lands. How many were ended.
    pub(in crate::app) fn end_starts_in_flight(&mut self) -> usize {
        let mut ended: Vec<(String, Pane)> = Vec::new();
        let mut left: Vec<(String, Began)> = Vec::new();
        let mut said = false;
        loop {
            let far = |start: &PaneStart| start.pane.as_ref().is_ok_and(|p| p.host.runs_far());
            let (far, here): (Vec<_>, Vec<_>) =
                self.runtime.pane_starts.drain().into_iter().partition(far);
            // One here is ended before the next is looked at, those elsewhere at once.
            for starts in here.into_iter().map(|start| vec![start]).chain([far]) {
                let mut landed = Vec::new();
                for mut start in starts {
                    left.extend(self.what_began(&mut start).map(|b| (start.tab.clone(), b)));
                    landed.extend(self.landed_at_quit(start));
                }
                self.end_landed(&mut landed);
                ended.extend(landed);
            }
            let waiting = self.runtime.pane_starts.awaited();
            if waiting == 0 {
                break;
            }
            let far = self.runtime.handover_state.far_starts.hosts();
            if self.far_is_over() && waiting <= far.len() {
                self.runtime.pane_starts.leave();
                break;
            }
            if !std::mem::replace(&mut said, true) {
                let leave = leaves_far(&far);
                let what = format!(
                    "{} still starting, to end {}{leave}",
                    crate::words::counted(waiting, "tab"),
                    crate::words::plural(waiting, "it", "them")
                );
                self.say_it_waits("quit", &what);
            }
            let began = std::time::Instant::now();
            self.wait_for_a_start(!far.is_empty());
            if waiting <= far.len() {
                self.waited_far(began.elapsed());
            }
        }
        self.save_what_a_quit_ended(&left);
        let until = std::time::Instant::now() + crate::pane::jar::WRITE_STALL;
        for (label, pane) in &ended {
            self.send_at_quit(label, &pane.host, until, &mut std::io::stderr());
        }
        ended.len()
    }

    /// Wait for a start to land, or while one is `far`, which a `^c` leaves, for
    /// [`FAR_POLL`] at most.
    fn wait_for_a_start(&mut self, far: bool) {
        if far {
            self.runtime.pane_starts.wait(FAR_POLL);
        } else {
            self.runtime.pane_starts.wait_for_one();
        }
    }

    /// What a restore is to know of the tab `start` is for, whose program the
    /// caller tells to end next: the program its pane runs, told so unless its
    /// end is in already, one a failed start told to end, the one before the
    /// start, told to end and gone, where that began nothing in its place, or that
    /// the start ran nothing in the place of a tab that had nothing before it
    /// either. `None` where nothing says.
    fn what_began(&self, start: &mut PaneStart) -> Option<Began> {
        if self.a_later_start_has_its_tab(start) {
            return None;
        }
        if start.pane.as_ref().is_ok_and(Pane::detached)
            && let Some(left) = left_running(start)
        {
            return Some(left);
        }
        if let Ok(pane) = &mut start.pane {
            let told = pane.has_one_to_end();
            let facts = pane.host.jar_facts();
            return Some(Began {
                socket: pane.jar_socket().map(std::path::Path::to_path_buf),
                process: facts.process,
                program: Some(facts.program()?),
                told,
            });
        }
        let stands = |e: &&crate::pane::TabEntry| e.pane.stands_in_for(&start.start);
        let mut tabs = self.runtime.every_tab_set().flat_map(|(_, t)| t.tabs());
        let closed = || Some(&self.runtime.closed.starts.get(&start.tab)?.forget);
        let forget = (tabs.find(stands).map(|e| &e.pane.host.forget)).or_else(closed)?;
        if let Some(left) = forget.left_to_end().filter(|left| left.program.is_some()) {
            return Some(Began {
                socket: Some(self.own_socket(&start.tab)),
                process: left.jar,
                program: left.program,
                told: true,
            });
        }
        if let Some(left) = left_running(start) {
            return Some(left);
        }
        let had = forget.still_goes_by();
        // Left as starting, the save would be read by that program's own mark, as
        // one that ran and ended by itself.
        if let Some(
            had @ Earlier::Ran {
                program,
                told: true,
                ..
            },
        ) = had
            && had.shown_ended().is_ok()
        {
            let left = start.left.as_ref().map(|(_, left)| left);
            return Some(Began {
                socket: left.map(|left| left.socket.clone()),
                process: left.and_then(|left| left.process),
                program: Some(program),
                told: true,
            });
        }
        let nothing = forget.ran_nothing() || matches!(had, Some(Earlier::None | Earlier::Ended));
        nothing.then_some(Began {
            socket: None,
            process: None,
            program: None,
            told: false,
        })
    }

    /// Whether a later start has the tab of `start`: its open tab stands in for
    /// that one, or its project was closed on it. That one says what the tab had,
    /// whichever lands first.
    fn a_later_start_has_its_tab(&self, start: &PaneStart) -> bool {
        let is_it = |own: Option<&jar::Watch>| own.is_some_and(|own| own.same_start(&start.start));
        let tabs = self.runtime.every_tab_set().flat_map(|(_, t)| t.tabs());
        let open = tabs.filter(|e| e.info.id == start.tab);
        let closed = self.runtime.closed.starts.get(&start.tab);
        let mut its_own = (open.map(|e| is_it(e.pane.watched_by())))
            .chain(closed.map(|c| is_it(c.start.as_ref())))
            .peekable();
        its_own.peek().is_some() && !its_own.any(|own| own)
    }

    /// Note which of project `id`'s tabs still start, as it closes. One on
    /// another host is none: what it sent is kept before it is sent, and only
    /// its host says what became of it (SPYC-TRAP `remote-start-once`), so the
    /// tab, opened again, asks that itself.
    pub(in crate::app) fn note_closed_starts(&mut self, id: ProjectId) {
        let sets = self.runtime.every_tab_set().filter(|(p, _)| *p == id);
        let starting: Vec<_> = (sets.flat_map(|(_, tabs)| tabs.tabs()))
            .filter(|e| e.pane.starting() && e.info.far.is_none())
            .map(|e| {
                let forget = e.pane.host.forget.clone();
                forget.closed();
                (
                    e.info.id.clone(),
                    ClosedStart {
                        start: e.pane.watched_by().cloned(),
                        forget,
                        began: None,
                    },
                )
            })
            .collect();
        self.runtime.closed.starts.extend(starting);
    }

    /// Say in `saved`, project `id` as closing it keeps it, which of its tabs'
    /// programs that tells to end.
    pub(in crate::app) fn say_what_closing_tells(
        &mut self,
        id: ProjectId,
        saved: &mut SavedProject,
    ) {
        let sets = (self.runtime.every_tab_set_mut()).filter(|(p, _)| *p == id);
        for entry in sets.flat_map(|(_, tabs)| tabs.tabs_mut()) {
            if entry.pane.has_one_to_end()
                && let Some(tab) = (saved.tabs.iter_mut()).find(|t| t.pane_id == entry.info.id)
            {
                told_to_end(tab);
            }
        }
    }

    /// `saved`, a project closed here, with each tab it caught starting named
    /// as its start left it. `Err` with one's label while that is still to come.
    pub(in crate::app) fn as_its_starts_left_it(
        &mut self,
        mut saved: SavedProject,
    ) -> Result<SavedProject, String> {
        let starts = &self.runtime.closed.starts;
        let waits = |t: &&SavedTab| starts.get(&t.pane_id).is_some_and(|s| s.untold(t));
        if let Some(tab) = saved.tabs.iter().find(waits) {
            return Err(spyc_jar::clean::shown_name(&tab.label));
        }
        for tab in &mut saved.tabs {
            let far = (tab.remote.as_ref()).and_then(|_| self.closes().reopens_far(&tab.pane_id));
            if let Some(far) = far.filter(|_| jar::start_mark::mid_start(tab)) {
                tab.remote = Some(far.saved());
                tab.program_state = SavedProgramState::Ended;
            }
            if let Some(began) =
                (self.runtime.closed.starts.remove(&tab.pane_id)).and_then(|start| start.began)
            {
                began.name(tab);
            }
        }
        Ok(saved)
    }

    /// End what `start`, which no tab waits for, has, and note what it began
    /// for the project its tab was closed with, unless a later start has the tab.
    pub(super) fn end_closed_start(&mut self, mut start: PaneStart) {
        let later = self.a_later_start_has_its_tab(&start);
        let began = self.what_began(&mut start);
        let closed = self.runtime.closed.starts.get_mut(&start.tab);
        if let Some(closed) = closed.filter(|_| !later) {
            closed.began.clone_from(&began);
            if let Some(began) = began {
                let projects = self.state.closed_projects.iter_mut();
                let mut tabs = projects.flat_map(|c| &mut c.project.tabs);
                if let Some(tab) = tabs.find(|t| t.pane_id == start.tab) {
                    began.name(tab);
                }
            } else {
                self.runtime.closed.starts.remove(&start.tab);
            }
        }
        self.end_unwanted_start(start.pane, start.left);
    }

    /// The quit's save was made with the tabs of `left` still starting, naming
    /// nothing of what those starts began: save what each has said since, or
    /// `spyc -r` could start none of them again.
    fn save_what_a_quit_ended(&mut self, left: &[(String, Began)]) {
        self.save_again_at_quit(|tab| {
            (left.iter().find(|(id, _)| *id == tab.pane_id))
                .is_some_and(|(_, began)| began.clone().name(tab))
        });
    }

    /// The quit's save was made with the tabs `told` running: save that this
    /// quit told them to end, once it has. A spyc killed between the two leaves
    /// them saved as running, so nothing says it ended a program that it never
    /// told, and that may have ended by itself since (#2788).
    pub(in crate::app) fn save_what_a_quit_told(&mut self, told: &[String]) {
        self.save_again_at_quit(|tab| told.contains(&tab.pane_id) && told_to_end(tab));
    }

    /// Save the quit's save again with each tab that `says` changes.
    fn save_again_at_quit(&mut self, mut says: impl FnMut(&mut SavedTab) -> bool) {
        let Some(mut manifest) = self.runtime.autosave.at_quit.take() else {
            return;
        };
        let closed = (manifest.closed_projects.iter_mut()).map(|c| &mut c.project);
        let mut changed = false;
        for tab in (manifest.projects.iter_mut().chain(closed)).flat_map(|p| &mut p.tabs) {
            changed |= says(tab);
        }
        if changed && crate::state::sessions::save_session(&manifest).is_ok() {
            self.listed_in_a_save(&manifest);
        }
        self.runtime.autosave.at_quit = Some(manifest);
    }

    /// Whether a start is under way whose tab has closed, or was restarted.
    pub(in crate::app) fn a_closed_tab_starts(&self) -> bool {
        let starting = (self.runtime.every_tab_set())
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|e| e.pane.starting())
            .count();
        self.runtime.pane_starts.awaited() > starting
    }

    /// End, off the loop, what every tab closed while it started has started:
    /// a handover's, which leaves an open tab's start as it is. The wait is
    /// the start's own, as [`Self::end_starts_in_flight`]'s is.
    pub(in crate::app) fn end_closed_tabs_starts(&mut self, leaving: &str) {
        let mut open = Vec::new();
        let mut said = false;
        loop {
            for start in self.runtime.pane_starts.drain() {
                let stands = |e: &crate::pane::TabEntry| e.pane.stands_in_for(&start.start);
                if (self.runtime.every_tab_set()).any(|(_, tabs)| tabs.tabs().iter().any(stands)) {
                    open.push(start);
                } else {
                    self.end_closed_start(start);
                }
            }
            let mut far = self.runtime.handover_state.far_starts.hosts();
            let mut starting = 0_usize;
            let tabs = (self.runtime.every_tab_set()).flat_map(|(_, tabs)| tabs.tabs());
            for entry in tabs.filter(|e| e.pane.starting()) {
                starting += 1;
                // Under way until its tab has it, so it is among them.
                let on = entry.info.far.as_ref().map(|far| far.host.as_str());
                if let Some(at) = far.iter().position(|host| Some(&**host) == on) {
                    far.swap_remove(at);
                }
            }
            let closed = (self.runtime.pane_starts.awaited())
                .saturating_sub(starting.saturating_sub(open.len()));
            if closed == 0 || (self.far_left() && closed <= far.len()) {
                break;
            }
            if !std::mem::replace(&mut said, true) {
                let leave = leaves_far(&far);
                let what = format!("a closed tab still starting, to end it{leave}");
                self.say_it_waits(leaving, &what);
            }
            self.wait_for_a_start(!far.is_empty());
        }
        self.runtime.pane_starts.put_back(open);
    }

    /// The socket of the jar the tab `tab` starts.
    pub(super) fn own_socket(&self, tab: &str) -> std::path::PathBuf {
        let place = self.runtime.jar_place.as_ref();
        place.map_or_else(|| jar::place::this_users_socket(tab), |p| p.socket(tab))
    }

    /// The jar the start `taking` of the tab `tab`, running `command`, takes
    /// back or ends first, and what names the tab; `known`, that jar as a
    /// process and its program.
    pub(super) fn left_by(
        &self,
        taking: &Taking,
        tab: &str,
        command: &str,
        known: (Option<jar::JarProcess>, Option<jar::JarProcess>),
    ) -> Option<(String, jar::LeftJar)> {
        let (socket, process) = match taking {
            Taking::Start {
                restoring: Some(saved),
                replacing: None,
                ..
            } => jar::jar_of(saved, self.own_socket(tab)),
            _ => (taking.socket()?.to_path_buf(), known.0),
        };
        // The program is that jar's only where the record names both.
        let program = known.1.filter(|_| process.is_some());
        let left = self.left_jar(socket, process, program)?.running(command);
        let command = crate::shell::assignments::without_values(command);
        Some((
            format!("tab {}", spyc_jar::clean::shown_name(&command)),
            left,
        ))
    }

    /// The jar at `socket`, to end what `program` it holds.
    pub(in crate::app) fn left_jar(
        &self,
        socket: std::path::PathBuf,
        process: Option<jar::JarProcess>,
        program: Option<jar::JarProcess>,
    ) -> Option<jar::LeftJar> {
        let tokens = match &self.runtime.jar_place {
            Some(place) => place.tokens.clone(),
            None => jar::place::tokens_dir().ok()?,
        };
        Some(jar::LeftJar::new(socket, process, program, tokens))
    }

    /// End what a start no tab waits for has: the pane it launched, and the
    /// program in the jar it was to take back when it has none, unless an
    /// open tab has that jar, as a restart in the start's place does.
    pub(in crate::app) fn end_unwanted_start(
        &self,
        pane: anyhow::Result<Pane>,
        left: Option<(String, jar::LeftJar)>,
    ) {
        let left = left.filter(|_| pane.as_ref().map_or(true, Pane::detached));
        if let Ok(pane) = pane {
            pane.shutdown_detached(super::END_WAIT, super::A_CLOSED_TAB.into(), self.closes());
        }
        if let Some((what, left)) = left {
            self.end_left_jar(what, left);
        }
    }

    /// End the program in the jar `left` names, off the loop, unless an open
    /// tab has that jar.
    pub(in crate::app) fn end_left_jar(&self, what: String, left: jar::LeftJar) {
        let has = |e: &crate::pane::TabEntry| e.pane.jar_socket() == Some(left.socket.as_path());
        if !(self.runtime.every_tab_set()).any(|(_, tabs)| tabs.tabs().iter().any(has)) {
            self.closes().end_in_its_jar(what, left);
        }
    }

    /// The pane `start` landed with, named for its tab, for [`Self::end_landed`]. A
    /// program it was to take back, and didn't, is ended in its own jar meanwhile.
    fn landed_at_quit(&mut self, start: PaneStart) -> Option<(String, Pane)> {
        let label = self.starting_label(start.project, &start.tab);
        let named = label.as_ref().map(|label| format!("tab {label}"));
        let label = label.unwrap_or_else(|| "a closed tab".to_string());
        if start.pane.as_ref().map_or(true, Pane::detached)
            && let Some((what, left)) = start.left
        {
            self.state.note_event(&format!(
                "quit: ending {label} in its jar at {}",
                left.socket.display()
            ));
            self.closes().end_in_its_jar(named.unwrap_or(what), left);
        }
        Some((label, start.pane.ok()?))
    }

    /// End the programs of `landed`, by their labels, as the teardown ends the tabs'.
    fn end_landed(&mut self, landed: &mut [(String, Pane)]) {
        let ending = (landed.iter_mut())
            .map(|(label, pane)| AtQuit {
                tab: String::new(),
                label: label.clone(),
                pane,
            })
            .collect();
        let end = end_each_at_quit(ending, &self.far_leaver(), self.far_time_left());
        self.waited_far(end.waited);
        for (label, pane) in landed {
            let shown = spyc_jar::clean::shown_name(label);
            let how = pane.exit_status().map_or_else(
                || "no exit came".to_string(),
                |s| crate::pane::pty_host::ProgramEnd::of(s).to_string(),
            );
            self.state
                .note_event(&format!("quit: {shown}, still starting, ended: {how}"));
        }
    }

    /// The label of `project`'s tab `tab`, as the teardown names it; `None`
    /// for one closed.
    fn starting_label(&self, project: ProjectId, tab: &str) -> Option<String> {
        self.runtime
            .every_tab_set()
            .filter(|(p, _)| *p == project)
            .find_map(|(_, tabs)| tabs.tabs().iter().find(|e| e.info.id == tab))
            .map(|e| e.info.shown_label())
    }
}
