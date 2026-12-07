//! A jarred tab's start, off the loop (finding 5). Starting a jar, or taking
//! a restored tab's back, waits on it: the store's check of the first jar,
//! a jar's first run, an upgrade it's parked in. So the tab opens at once on
//! a stand-in that says so, a worker launches its pane, and the pane takes
//! the stand-in's place when it lands ([`App::apply_pane_starts`], in the
//! pre-recv drain). A jar that never started its program leaves the tab
//! `[not started]`, why on its screen, and `^a R` starts it again.
//!
//! A live tab whose jar ended this spyc's lease, as a spyc stopped past its
//! jars' deadline finds, is taken back the same way (S2b): it stays labelled
//! `[detached]` on a stand-in while a worker takes the jar back, and the
//! pane starts from the jar's snapshot and replay, losing nothing the jar's
//! ring held.
//!
//! Every start whose record names a jar (a restored tab's saved one, the
//! one a restart replaces) asks that jar first ([`jar::held`], SPYC-TRAP
//! `jar-never-twice`). One that may still hold the program takes it back,
//! or, for a restart, ends it there and sees the jar go before anything
//! starts; with jars off, a restored tab whose jar runs comes back
//! `[detached]`, saying why and what to do. A retake closes the tab's old
//! connection before it asks for the lease (P1).
//!
//! What's typed into a starting tab is dropped: nothing runs to read it, and
//! keys held back would reach a program that has drawn a prompt they weren't
//! typed for. A tab closed or restarted while it starts takes nothing: the
//! pane that lands for it is ended at once.

use std::path::{Path, PathBuf};

use crate::pane::jar;
use crate::pane::tabs::AsGiven;
use crate::state::sessions::SavedTab;

use super::landing::spawn_worker;
use super::state::ProjectId;
use super::{App, Pane, Wake};

mod held;

/// A jarred tab's pane, launched on a worker, or why it wasn't.
pub(super) struct PaneStart {
    project: ProjectId,
    /// The tab's id (`TabInfo::id`): a tab restarted meanwhile has a new one.
    tab: String,
    pane: anyhow::Result<Pane>,
    retake: bool,
    /// The jar a restored or lapsed tab takes back.
    socket: Option<std::path::PathBuf>,
    /// That jar as a process, when the record names it.
    process: Option<jar::JarProcess>,
}

/// What a tab's start knows of a jar that may still hold its program: the
/// record it asks that jar by.
#[derive(Clone, Copy)]
pub(super) enum Record<'a> {
    /// A new tab: no jar ran its program.
    None,
    /// A restored tab, whose saved jar is taken back while it runs.
    Restoring(&'a SavedTab),
    /// A restart of a tab whose program ran in the jar at this socket, that
    /// jar's process when known: what it still holds is ended there before
    /// anything starts.
    Replacing(&'a Path, Option<jar::JarProcess>),
    /// A restart of a tab whose jar at this socket has gone, its program's
    /// end unseen: what the tab knew of the program, looked for before
    /// anything starts (#1582, #1792).
    Lost(&'a Path, jar::JarFacts),
}

impl<'a> Record<'a> {
    /// The jar the record names.
    pub(super) fn socket(self) -> Option<&'a Path> {
        match self {
            Self::None | Self::Lost(..) => None,
            Self::Restoring(saved) => saved.jar_socket.as_deref(),
            Self::Replacing(socket, _) => Some(socket),
        }
    }

    /// A restart's record of the jar `held` names (`App::held_jar_of`), or
    /// of the one `lost` names, gone (`App::lost_jar_of`).
    pub(super) fn replacing(
        held: Option<&'a (PathBuf, Option<jar::JarProcess>)>,
        lost: Option<&'a (PathBuf, jar::JarFacts)>,
    ) -> Self {
        match (held, lost) {
            (Some((socket, process)), _) => Self::Replacing(socket, *process),
            (None, Some((socket, facts))) => Self::Lost(socket, *facts),
            (None, None) => Self::None,
        }
    }

    /// That jar as a process, when the record names it (R4-1).
    pub(super) const fn process(self) -> Option<jar::JarProcess> {
        match self {
            Self::None | Self::Lost(..) => None,
            Self::Restoring(saved) => saved.jar_process,
            Self::Replacing(_, process) => process,
        }
    }

    const fn restoring(self) -> Option<&'a SavedTab> {
        match self {
            Self::Restoring(saved) => Some(saved),
            Self::None | Self::Replacing(..) | Self::Lost(..) => None,
        }
    }
}

/// What a worker does for a tab's jar.
enum Taking {
    /// Start one, or take a restored tab's back, once the program a restart
    /// replaces has ended in its jar at `replacing`.
    Start {
        restoring: Option<Box<SavedTab>>,
        replacing: Option<PathBuf>,
        /// The process of the jar at `replacing`, when known.
        replacing_process: Option<jar::JarProcess>,
        /// The replaced tab's own connection to the jar at `replacing`.
        own: Option<jar::OwnLink>,
        /// The jar of the tab a restart replaces, gone, and what the tab
        /// knew of its program (`Record::Lost`).
        lost: Option<(PathBuf, jar::JarFacts)>,
    },
    /// End the program in the jar at this socket, then start the tab's on a
    /// PTY of spyc's: a restart with jars off.
    Native(PathBuf, Option<jar::JarProcess>, Option<jar::OwnLink>),
    /// Take back the jar at this socket, which ended the tab's lease or
    /// couldn't be reached.
    Retake(PathBuf, Option<jar::JarProcess>),
}

impl Taking {
    /// The jar this start asks first.
    fn socket(&self) -> Option<&Path> {
        match self {
            Self::Start {
                restoring,
                replacing,
                ..
            } => replacing
                .as_deref()
                .or_else(|| restoring.as_ref()?.jar_socket.as_deref()),
            Self::Native(socket, ..) | Self::Retake(socket, _) => Some(socket),
        }
    }

    /// The replaced tab's own connection to the jar this start ends first.
    const fn own(&self) -> Option<&jar::OwnLink> {
        match self {
            Self::Start { own, .. } | Self::Native(_, _, own) => own.as_ref(),
            Self::Retake(..) => None,
        }
    }

    /// Hand that connection to this start (`jar::OwnLink::hand_over`).
    fn hand_over(&mut self) {
        if let Self::Start { own: Some(own), .. } | Self::Native(_, _, Some(own)) = self {
            own.hand_over();
        }
    }

    /// That jar as a process, when known (R4-1).
    fn process(&self) -> Option<jar::JarProcess> {
        match self {
            Self::Start {
                restoring,
                replacing,
                replacing_process,
                ..
            } => match replacing {
                Some(_) => *replacing_process,
                None => restoring.as_ref()?.jar_process,
            },
            Self::Native(_, process, _) | Self::Retake(_, process) => *process,
        }
    }

    /// What the tab's stand-in says meanwhile.
    const fn note(&self) -> &'static str {
        match self {
            Self::Start {
                replacing: Some(_), ..
            }
            | Self::Native(..) => "Ending this tab's program in its jar, then starting it again…",
            Self::Start {
                restoring: Some(_), ..
            }
            | Self::Retake(..) => "Taking this tab's program back from its jar…",
            Self::Start { .. } => "Starting this tab's jar…",
        }
    }
}

/// What a worker launches a jarred tab's pane from: [`crate::pane::Launch`],
/// owned.
struct JarredLaunch {
    command: String,
    rows: u16,
    cols: u16,
    cwd: std::path::PathBuf,
    context_path: std::path::PathBuf,
    extra_env: Vec<(String, String)>,
    project_env: Vec<(String, String)>,
    ssh_agent: Option<std::path::PathBuf>,
}

impl JarredLaunch {
    /// Launch the pane, its program in the jar `place` (this user's when
    /// `None`) starts or a restored tab's gives back, once the program a
    /// restart replaces has ended in its jar.
    fn run(
        self,
        tab: &str,
        place: Option<jar::Place>,
        taking: &Taking,
        program: Option<jar::JarProcess>,
        watch: &jar::Watch,
        wake: crate::pane::PaneWake,
    ) -> anyhow::Result<Pane> {
        let end_replaced = |old: &Path| -> anyhow::Result<()> {
            let place = match &place {
                Some(place) => place.clone(),
                None => jar::Place::for_this_user()?,
            };
            match jar::end_held(&place, old, taking.process(), taking.own(), Some(watch)) {
                Err(e) if e.downcast_ref::<jar::GoneUnseen>().is_some() => {
                    left_unseen(program, true)?;
                }
                Err(e) if e.downcast_ref::<jar::GoneFirst>().is_some() => {
                    left_unseen(program, false)?;
                }
                ended => ended?,
            }
            // A tab closed as its old program ended wants nothing started.
            anyhow::ensure!(watch.wanted(), "its tab closed, so nothing was started");
            Ok(())
        };
        // SPYC-TRAP(jar-off-the-loop): a jar's spec is made only on this
        // worker; with one, the launch waits on the jar.
        let spec = match taking {
            Taking::Start {
                restoring,
                replacing,
                lost,
                ..
            } => {
                // SPYC-TRAP(jar-never-twice): a start in the place of a
                // program whose end nothing saw looks for what it left first.
                if let Some(old) = replacing {
                    end_replaced(old)?;
                } else if let Some((_, facts)) = lost {
                    left_unseen(program, facts.told_to_end)?;
                }
                Some(
                    jar::spec_for(place.clone(), tab, restoring.as_deref())?
                        .watched(Some(watch.clone())),
                )
            }
            Taking::Native(old, ..) => {
                end_replaced(old)?;
                None
            }
            Taking::Retake(socket, process) => Some(
                jar::spec_for(place.clone(), tab, None)?
                    .retaking(socket.clone(), *process)
                    .watched(Some(watch.clone())),
            ),
        };
        let env: Vec<(&str, &str)> = self
            .extra_env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        Pane::launch(
            crate::pane::Launch {
                command: &self.command,
                rows: self.rows,
                cols: self.cols,
                cwd: &self.cwd,
                context_path: &self.context_path,
                extra_env: &env,
                project_env: &self.project_env,
                ssh_agent: self.ssh_agent.as_deref(),
                jar: spec,
                record: taking.socket(),
                record_process: taking.process(),
            },
            wake,
        )
    }
}

impl JarredLaunch {
    /// `launch`, owned for a worker.
    fn from(launch: &crate::pane::Launch) -> Self {
        Self {
            command: launch.command.to_string(),
            rows: launch.rows,
            cols: launch.cols,
            cwd: launch.cwd.to_path_buf(),
            context_path: launch.context_path.to_path_buf(),
            extra_env: launch
                .extra_env
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            project_env: launch.project_env.to_vec(),
            ssh_agent: launch.ssh_agent.map(Path::to_path_buf),
        }
    }
}

impl App {
    /// What a pane actually runs for `cmd`: a codex pane gets `--no-daemon`
    /// (`agent::codex_without_daemon`) unless `[pane] codex_daemon` lets it
    /// join codex's shared server. The tab keeps `cmd` itself.
    pub(super) fn spawn_command<'a>(&self, cmd: &'a str) -> std::borrow::Cow<'a, str> {
        let codex = crate::agent::detect(cmd).kind() == crate::state::sessions::AgentKind::Codex;
        if codex && !self.state.active_project().config.pane.codex_daemon {
            crate::agent::codex_without_daemon(cmd)
        } else {
            std::borrow::Cow::Borrowed(cmd)
        }
    }

    /// A tab's pane: with jars on, a stand-in, its own pane launched on a
    /// worker; otherwise, or once the user chose to run tabs without a
    /// usable jar (`app::jarless`), `launch`'s, its program on a PTY of
    /// spyc's. Either way, a jar the tab's `record` names is asked first.
    pub(super) fn launch_tab_pane(
        &self,
        launch: crate::pane::Launch,
        jars: bool,
        tab: &str,
        record: Record,
        wake: crate::pane::PaneWake,
    ) -> anyhow::Result<Pane> {
        let jarred = jars && !self.runtime.jarless.chosen;
        // SPYC-TRAP(jar-never-twice): the jar the record names, asked before
        // any program starts.
        let held = jar::held(record.socket(), record.process()).map(Path::to_path_buf);
        // #1582: a restored tab whose jar has gone while what its program
        // left still runs is left [detached], naming it.
        let size = (launch.rows, launch.cols);
        if held.is_none()
            && let Some(left) = restored_beside_survivors(record, size)
        {
            return Pane::standing_in(left, false, size, wake);
        }
        let owned = JarredLaunch::from(&launch);
        let taking = match (jarred, held, record) {
            (false, None, _) => {
                if let Record::Lost(socket, facts) = record
                    && let Err(e) = left_unseen(facts.program, facts.told_to_end)
                {
                    return refused_beside(&e, socket, facts, size, wake);
                }
                let (record, record_process) = (record.socket(), record.process());
                return Pane::launch(
                    crate::pane::Launch {
                        record,
                        record_process,
                        ..launch
                    },
                    wake,
                );
            }
            // C1: with jars off, a restored tab whose jar runs is left to it.
            (false, Some(socket), Record::Restoring(_) | Record::None | Record::Lost(..)) => {
                let why = self.left_in_its_jar(jars, &socket);
                let left = jar::detached(&socket, &why, size).or_process(record.process());
                return Pane::standing_in(left, false, size, wake);
            }
            (false, Some(socket), Record::Replacing(_, process)) => {
                let own = self.own_link_to(&socket);
                Taking::Native(socket, process, own)
            }
            (true, held, record) => {
                let replacing = held.filter(|_| matches!(record, Record::Replacing(..)));
                Taking::Start {
                    restoring: record.restoring().cloned().map(Box::new),
                    own: replacing.as_deref().and_then(|s| self.own_link_to(s)),
                    replacing,
                    replacing_process: record
                        .process()
                        .filter(|_| matches!(record, Record::Replacing(..))),
                    lost: match record {
                        Record::Lost(socket, facts) => Some((socket.to_path_buf(), facts)),
                        _ => None,
                    },
                }
            }
        };
        self.start_jarred_pane(self.state.active, owned, tab, taking, wake)
    }

    /// What a restored tab whose jar at `socket` runs says when this spyc
    /// runs tabs without jars: why it wasn't started, and what to do.
    fn left_in_its_jar(&self, jars: bool, socket: &Path) -> String {
        let cause = if jars {
            "this session runs tabs without jars, as you chose"
        } else {
            "`[pane] jars = false` runs tabs without jars"
        };
        format!(
            "This tab's program still runs in its jar at {}, so it wasn't started again here: \
             {cause}.\n^a R ends it in its jar and starts it here. To take it back instead, \
             turn jars on (`[pane] jars = true`) and restore the session again (spyc -r).",
            socket.display()
        )
    }

    /// Take back each live tab whose jar ended this spyc's lease (decision
    /// G): its pane in a stand-in's hands while a worker does. Whether any.
    pub(crate) fn retake_lapsed_tabs(&mut self) -> bool {
        let lapsed: Vec<_> = self
            .runtime
            .every_tab_set()
            .flat_map(|(project, tabs)| {
                tabs.tabs()
                    .iter()
                    .filter(|e| e.pane.lease_lapsed() && e.pane.jar_socket().is_some())
                    .map(move |e| (project, e.info.id.clone()))
            })
            .collect();
        for (project, tab) in &lapsed {
            self.retake_tab(*project, tab);
        }
        !lapsed.is_empty()
    }

    /// Take back the jar of `project`'s tab `tab`, its pane in a stand-in's
    /// hands while a worker does: a tab whose jar ended its lease, or one
    /// detached because its jar couldn't be reached (R4-1).
    fn retake_tab(&mut self, project: ProjectId, tab: &str) {
        let Some(entry) = self
            .runtime
            .every_tab_set_mut()
            .find(|(p, _)| *p == project)
            .and_then(|(_, tabs)| tabs.tabs_mut().iter_mut().find(|e| e.info.id == tab))
        else {
            return;
        };
        let Some(socket) = entry.pane.jar_socket().map(Path::to_path_buf) else {
            return;
        };
        // P1: the old connection closes before the lease is asked for.
        entry.pane.host.sever_jar();
        let (rows, cols) = entry.pane.host.last_size;
        let launch = JarredLaunch {
            command: entry.info.command.clone(),
            rows,
            cols,
            cwd: entry.info.cwd.clone(),
            context_path: self.view.project().context_path.clone(),
            extra_env: Vec::new(),
            // A retake starts nothing.
            project_env: Vec::new(),
            ssh_agent: None,
        };
        let taking = Taking::Retake(socket, entry.pane.host.jar_facts.process);
        let program = entry.pane.host.jar_facts.program;
        let wake = self.make_pane_wake();
        let Ok(mut stand_in) = self.start_jarred_pane(project, launch, tab, taking, wake) else {
            return;
        };
        // What the tab's program was (#1582) outlives the retake.
        stand_in.host.jar_facts.program = program;
        let entry = self
            .runtime
            .every_tab_set_mut()
            .find(|(p, _)| *p == project)
            .and_then(|(_, tabs)| tabs.tabs_mut().iter_mut().find(|e| e.info.id == tab));
        if let Some(entry) = entry {
            // Its connection is over; ending the pane signals nothing.
            // What it held for its jar's answer goes on to the stand-in, and
            // from it to the pane taken back.
            let mut lapsed = std::mem::replace(&mut entry.pane, stand_in);
            entry.pane.carry_held_input(lapsed.take_held_input());
            lapsed.shutdown_detached(END_WAIT);
        }
    }

    /// A jarred tab's stand-in pane, its own pane launched on a worker.
    fn start_jarred_pane(
        &self,
        project: ProjectId,
        launch: JarredLaunch,
        tab: &str,
        mut taking: Taking,
        wake: crate::pane::PaneWake,
    ) -> anyhow::Result<Pane> {
        let size = (launch.rows, launch.cols);
        let lost = match &taking {
            Taking::Start { lost, .. } => lost.clone(),
            _ => None,
        };
        let socket = taking
            .socket()
            .map(Path::to_path_buf)
            .or_else(|| lost.as_ref().map(|(s, _)| s.clone()));
        let process = taking.process();
        let retake = matches!(taking, Taking::Retake(..));
        let (jarred, watch) = jar::starting_watched(taking.note(), socket.as_deref(), size);
        // What the tab knew of its program (#1582), and a kill an earlier
        // restart sent it, its end unseen, which is this start's to say
        // (#1792, D6). A retake's tab keeps its own.
        let replaced = match &taking {
            Taking::Start {
                replacing: Some(s), ..
            }
            | Taking::Native(s, ..) => self.facts_of(s),
            _ => lost.map(|(_, facts)| facts),
        };
        let program = match &taking {
            Taking::Start {
                restoring: Some(saved),
                replacing: None,
                ..
            } => saved.jar_program,
            _ => replaced.and_then(|f| f.program),
        };
        if let Some(s) = socket
            .as_deref()
            .filter(|_| replaced.is_some_and(|f| f.told_to_end))
        {
            watch.told_to_end(s);
        }
        let mut stand_in = Pane::standing_in(jarred.or_process(process), true, size, wake.clone())?
            .started_by(watch.clone());
        if !retake {
            stand_in.host.jar_facts.program = program;
        }
        // The replaced tab's connection is the start's from here: its pane,
        // replaced next, signals nothing through it (#1792).
        taking.hand_over();
        // A startup tab starts before `run()`: its landing wakes the loop
        // once it runs.
        let results = self
            .runtime
            .pane_starts
            .sender_waking(self.loop_waker(Wake::PaneStart));
        let place = self.runtime.jar_place.clone();
        let (tab, again) = (tab.to_string(), tab.to_string());
        let socket_again = socket.clone();
        spawn_worker(
            results,
            move || {
                let pane = launch.run(&tab, place, &taking, program, &watch, wake);
                PaneStart {
                    project,
                    tab,
                    pane,
                    retake,
                    socket,
                    process,
                }
            },
            move |panic| PaneStart {
                project,
                tab: again,
                pane: Err(anyhow::anyhow!("the tab's start stopped: {panic}")),
                retake,
                socket: socket_again,
                process,
            },
        );
        Ok(stand_in)
    }

    /// Put each landed pane in its tab's place. Whether any landed.
    pub(crate) fn apply_pane_starts(&mut self) -> bool {
        let landed = self.runtime.pane_starts.drain();
        if landed.is_empty() {
            return false;
        }
        for start in landed {
            let origin = Some(self.tab_origin(&start.tab));
            if start.project == self.state.active {
                self.noting_from(origin, |app| app.land_pane_start(start));
            } else if self.state.has_project(start.project) {
                self.noting_from(origin, |app| {
                    app.land_in(start.project, |app| app.land_pane_start(start));
                });
            } else if let Ok(pane) = start.pane {
                pane.shutdown_detached(END_WAIT);
            }
        }
        for note in crate::pane::jar::take_token_notes() {
            self.state.flash_info(note);
        }
        true
    }

    /// `pane` in the place of the tab `tab`'s stand-in, or, when it never
    /// started its program, a stand-in saying why; one for want of a usable
    /// jar is offered to run without one (`app::jarless`).
    fn land_pane_start(&mut self, start: PaneStart) {
        let PaneStart {
            project,
            tab,
            pane,
            retake,
            socket,
            process,
        } = start;
        let wake = self.make_pane_wake();
        let Some(entry) = self
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .and_then(|tabs| tabs.tabs_mut().iter_mut().find(|e| e.info.id == tab))
            .filter(|e| e.pane.starting())
        else {
            if let Ok(pane) = pane {
                pane.shutdown_detached(END_WAIT);
            }
            return;
        };
        let size = entry.pane.host.last_size;
        let started = pane.is_ok();
        let unusable = pane
            .as_ref()
            .err()
            .and_then(jar::no_usable_jar)
            .map(str::to_string);
        let mut pane = match pane {
            // A tab left detached runs nothing here, and keeps what it knew
            // of the program its jar holds (#1582, D8).
            Ok(mut pane) if pane.detached() && pane.host.jar_facts.program.is_none() => {
                pane.host.jar_facts.program = entry.pane.host.jar_facts.program;
                pane
            }
            Ok(pane) => pane,
            Err(e) => {
                self.state.note_error(&format!(
                    "tab {} didn't start: {e:#}",
                    entry.info.shown_label()
                ));
                // What the tab's program was (#1582) outlives a start that
                // failed, and so does a kill gone to it, as the stand-in's
                // restart saw, whatever stopped the start since (#1792, P7).
                let facts = entry.pane.host.jar_facts;
                let told_at = entry.pane.restart_told_to_end();
                let e = match told_at {
                    Some(at)
                        if e.downcast_ref::<jar::ToldToEnd>().is_none()
                            && e.downcast_ref::<UnseenEnd>().is_none() =>
                    {
                        jar::ToldToEnd(at).into()
                    }
                    _ => e,
                };
                let told = facts.told_to_end
                    || e.downcast_ref::<jar::ToldToEnd>().is_some()
                    || e.downcast_ref::<UnseenEnd>().is_some_and(|u| u.told);
                match Pane::standing_in(
                    not_started(&e, socket.as_deref(), process, retake, size),
                    false,
                    size,
                    wake,
                ) {
                    Ok(mut pane) => {
                        pane.host.jar_facts.program = facts.program;
                        pane.host.jar_facts.told_to_end = told;
                        pane
                    }
                    Err(e) => {
                        self.state.flash_error(format!("pane: {e:#}"));
                        return;
                    }
                }
            }
        };
        let _ = pane.resize(size.0, size.1);
        if pane.adopted() {
            self.state.note_event(&format!(
                "{}: taken back from its jar, still running",
                crate::pane::tabs::shown_label(&crate::pane::tabs::strip_exit_suffix(
                    entry.info.label.as_given(AsGiven::TakenBackNote)
                ))
            ));
        }
        settle_landed_tab(&mut entry.info, &pane, started);
        super::project_move::land_carried_status(&mut entry.info, pane.adopted());
        let mut pane = pane;
        pane.carry_held_input(entry.pane.take_held_input());
        let stand_in = std::mem::replace(&mut entry.pane, pane);
        stand_in.shutdown_detached(END_WAIT);
        self.view.needs_full_repaint = true;
        if let Some(why) = unusable
            && !retake
        {
            self.tab_has_no_usable_jar(project, tab, (socket, process), &why);
        }
    }
}

/// What still runs of a program whose jar is gone (#1582).
struct Survivors {
    /// Each pid with what it runs, so the user can tell their own work from
    /// an unrelated process.
    named: String,
    /// The pids alone, for a `kill` to copy.
    pids: String,
}

/// The most of a survivor's command line said, in columns.
const COMMAND_SAID: usize = 60;

/// The most survivors named; the rest are counted.
const NAMED_AT_MOST: usize = 3;

/// What still runs of the program `program` names, whose jar is gone
/// (#1582); `None` when nothing does (`proc_group::left_of`).
fn survivors(program: jar::JarProcess) -> Option<Survivors> {
    let left = crate::proc_group::left_of_exactly(program.pid, program.started, program.exact);
    (!left.is_empty()).then(|| say_survivors(crate::proc_group::commands(&left)))
}

/// How survivors are said: each pid with its command (`None` for one gone
/// since its look), which the process supplied, so cleaned and cut to
/// [`COMMAND_SAID`] (#1868), the first [`NAMED_AT_MOST`] named and the rest
/// counted; every pid goes in the `kill`.
fn say_survivors(left: Vec<(u32, Option<String>)>) -> Survivors {
    let pids = left
        .iter()
        .map(|(pid, _)| pid.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let more = left.len().saturating_sub(NAMED_AT_MOST);
    let mut named = left
        .into_iter()
        .take(NAMED_AT_MOST)
        .map(|(pid, command)| match command {
            Some(command) => format!(
                "pid {pid}: {}",
                spyc_jar::clean::shown(&command, COMMAND_SAID)
            ),
            None => format!("pid {pid}"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    if more > 0 {
        named = format!("{named} and {more} more");
    }
    Survivors { named, pids }
}

/// What a restart says when a kill went to its tab's program and the jar
/// has gone, the program's end unseen, with no program known to look for
/// (#1792, D7).
const UNSEEN_GONE: &str = "restart: nothing was started; this tab's program was told to end in its \
                           jar, which has gone, and its end wasn't seen, so nothing can tell \
                           whether it outlived the jar. ^a x closes the tab";

/// What a restart says when its tab's jar has gone before any kill went,
/// the program's end unseen, with no program known to look for (#1792).
const UNSEEN_LOST: &str = "restart: nothing was started; this tab's jar has gone and its \
                           program's end wasn't seen, so nothing can tell whether it outlived \
                           the jar. ^a x closes the tab";

/// A restart that started nothing: its jar has gone, the program's end
/// unseen, while what the program left still runs, or nothing can tell;
/// `told` once a kill went to it (#1792).
#[derive(Debug)]
struct UnseenEnd {
    why: String,
    told: bool,
}

impl std::fmt::Display for UnseenEnd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl std::error::Error for UnseenEnd {}

/// Why a start in the place of a tab whose jar has gone, the program's end
/// unseen, starts nothing: what `program` left still runs (#1582), or, no
/// program known, nothing can tell (#1792, D7). `None` to go ahead.
fn unseen_refusal(program: Option<jar::JarProcess>, told: bool) -> Option<String> {
    match program {
        Some(program) => survivors(program).map(|left| refusal(&left)),
        None if told => Some(UNSEEN_GONE.to_string()),
        None => Some(UNSEEN_LOST.to_string()),
    }
}

/// Whether a start may go ahead in the place of a tab whose jar has gone,
/// the program's end unseen (`told` once a kill went to it): only once
/// nothing `program` left runs, which needs it known ([`unseen_refusal`]).
fn left_unseen(program: Option<jar::JarProcess>, told: bool) -> anyhow::Result<()> {
    unseen_refusal(program, told).map_or(Ok(()), |why| Err(UnseenEnd { why, told }.into()))
}

/// The stand-in of a tab whose start in the place of one whose jar at
/// `socket` had gone was refused with `e`: it keeps what the tab knew of
/// its program, so a restart looks again.
fn refused_beside(
    e: &anyhow::Error,
    socket: &Path,
    facts: jar::JarFacts,
    size: (u16, u16),
    wake: crate::pane::PaneWake,
) -> anyhow::Result<Pane> {
    let jarred = not_started(e, Some(socket), None, false, size);
    let mut pane = Pane::standing_in(jarred, false, size, wake)?;
    pane.host.jar_facts.program = facts.program;
    pane.host.jar_facts.told_to_end = facts.told_to_end;
    Ok(pane)
}

/// The flash of a restart refused beside `left` (#1582): one row, clipped,
/// so the `kill` that ends what still runs comes first, and what still
/// runs, named as it names itself, comes after all spyc says (#1868).
fn refusal(left: &Survivors) -> String {
    let Survivors { named, pids } = left;
    format!(
        "restart: nothing was started. What outlived this tab's lost jar ends with: kill {pids} \
         — or close the tab to keep it. Still running: {named}"
    )
}

/// The screen of a restored tab left `[detached]` beside `left` (#1582):
/// the `kill` that ends what still runs on a line of its own, and what
/// still runs, named as it names itself, last (#1868).
fn detached_note(left: &Survivors) -> String {
    let Survivors { named, pids } = left;
    format!(
        "This tab's program outlived its jar and still runs, so it wasn't started again.\n\
         ^a R starts it once that has ended; ^a x closes the tab and leaves it running.\n\
         What outlived it ends with:\n\n    kill {pids}\n\nStill running: {named}"
    )
}

/// A restored tab's stand-in when its jar has gone while what its program
/// left still runs (#1582): `[detached]`, naming it, nothing started.
/// `None` for a record without the program's facts (an older save, which
/// starts as before) or with nothing left of it.
fn restored_beside_survivors(record: Record, size: (u16, u16)) -> Option<jar::Jarred> {
    let saved = record.restoring()?;
    let program = saved.jar_program?;
    let socket = saved.jar_socket.as_deref()?;
    let why = detached_note(&survivors(program)?);
    let mut left = jar::detached(socket, &why, size).or_process(saved.jar_process);
    left.program = Some(program);
    Some(left)
}

/// The stand-in for a tab whose start failed with `e`, labelled by what
/// its jar at `socket` says now: a jar that may still hold the program
/// leaves the tab `[detached]`, never `[jar lost]` or `[not started]`,
/// and keeps its record, so a restart asks that jar first (C12).
fn not_started(
    e: &anyhow::Error,
    socket: Option<&Path>,
    process: Option<jar::JarProcess>,
    retake: bool,
    size: (u16, u16),
) -> jar::Jarred {
    not_started_at(e, socket, process, retake, size).or_process(process)
}

/// [`not_started`]'s stand-in, naming no process.
fn not_started_at(
    e: &anyhow::Error,
    socket: Option<&Path>,
    process: Option<jar::JarProcess>,
    retake: bool,
    size: (u16, u16),
) -> jar::Jarred {
    if e.downcast_ref::<UnseenEnd>().is_some() {
        return jar::ended_at(&format!("spyc: {e:#}\n"), jar::Lost::Gone, socket, size);
    }
    if e.downcast_ref::<jar::ToldToEnd>().is_some() {
        // A jar that has gone isn't said to hold the program (D5).
        let (lost, then) = jar::held(socket, process).map_or(
            (
                jar::Lost::Gone,
                "Its jar has gone: ^a R starts it again, unless something of it outlived the \
                 jar, which ^a R names.",
            ),
            |_| {
                (
                    jar::Lost::Held,
                    "^a R starts it again, ending it in its jar first if it hasn't ended.",
                )
            },
        );
        return jar::ended_at(&format!("spyc: {e:#}\n\n{then}\n"), lost, socket, size);
    }
    if let Some(socket) = jar::held(socket, process) {
        if e.downcast_ref::<jar::NoToken>().is_some() {
            return jar::detached(socket, &jar::no_token_screen(socket), size);
        }
        if e.downcast_ref::<jar::OwnedElsewhere>().is_some() {
            return jar::detached(
                socket,
                &format!("spyc: {e:#}\n\n^a x closes this tab."),
                size,
            );
        }
        return jar::ended_at(
            &format!(
                "spyc: {e:#}\n\nIts program still runs in its jar: ^a R ends it there and starts \
                 it again.\n"
            ),
            jar::Lost::Held,
            Some(socket),
            size,
        );
    }
    // A jar spyc ended unwelcomed may have started the program (C11).
    let lost = if retake || e.downcast_ref::<jar::Unwelcomed>().is_some() {
        jar::Lost::Gone
    } else {
        jar::Lost::Unstarted
    };
    jar::ended(
        &format!("spyc: {e:#}\n\n^a R starts it again\n"),
        lost,
        size,
    )
}

/// How long `^a R` waits for a jar to say who owns it before it asks: a bound
/// only, since the restart's worker asks again when it gets no answer.
const ASK_OWNER: std::time::Duration = std::time::Duration::from_millis(200);

/// How long a stand-in, or a pane nothing will show, has to end.
const END_WAIT: std::time::Duration = std::time::Duration::from_millis(250);

/// The tab's state, for the pane that took its stand-in's place: a program
/// taken back, or left to another spyc, is in its conversation already and
/// gets no `/resume`; one started now gets it once its banner has settled.
fn settle_landed_tab(info: &mut crate::pane::tabs::TabInfo, pane: &Pane, started: bool) {
    use crate::pane::tabs::PendingResumeSend;
    info.label =
        crate::pane::tabs::strip_exit_suffix(info.label.as_given(AsGiven::LandedTabUnmarked))
            .into();
    if !started || pane.adopted() || pane.detached() {
        info.pending_resume_send = None;
    } else if let Some(PendingResumeSend::Text { after, .. }) = &mut info.pending_resume_send {
        *after = std::time::Instant::now() + super::RESTORE_BANNER_SETTLE;
    }
    if info.launched_agent().kind() == crate::state::sessions::AgentKind::Codex
        && info.codex_home.is_none()
    {
        info.codex_home = pane
            .host
            .launch_environment()
            .and_then(|env| crate::agent::codex_home::from_launch(&env, &info.cwd));
    }
}

impl App {
    /// A tab running `cmd`, a restored one taking back the jar `restoring`
    /// names while it runs.
    pub(super) fn spawn_pane_tab(
        &mut self,
        cmd: &str,
        cwd: &std::path::Path,
        slot: super::pane_tabs::TabSlot,
        home: Option<&std::path::Path>,
        restoring: Option<&crate::state::sessions::SavedTab>,
        hint: Option<crate::state::sessions::AgentKind>,
    ) -> bool {
        let record = restoring.map_or(Record::None, Record::Restoring);
        self.spawn_tab_for(cmd, cwd, slot, home, record, hint)
    }
}

/// A respawned codex tab's launch home and conversation, as its command and
/// its launch tell them: `home` is the one its last launch had.
pub(super) fn note_codex_launch(
    info: &mut crate::pane::tabs::TabInfo,
    home: Option<std::path::PathBuf>,
    pane: &Pane,
    cmd: &str,
    cwd: &std::path::Path,
) {
    if info.launched_agent().kind() == crate::state::sessions::AgentKind::Codex {
        info.codex_home = home.or_else(|| {
            pane.host
                .launch_environment()
                .and_then(|env| crate::agent::codex_home::from_launch(&env, cwd))
        });
        info.codex_session_id = crate::state::codex_transcript::resume_uuid_from_command(cmd);
    }
}

#[cfg(test)]
mod tests {
    /// #1582: the refusal's flash is one clipped row, so the `kill` that
    /// ends what still runs comes before the names, and at most three are
    /// named, the rest counted; every pid is still in the `kill`.
    #[test]
    fn a_refusal_says_its_kill_first_and_names_at_most_three() {
        let left: Vec<(u32, Option<String>)> = (1..=5)
            .map(|pid| (pid, Some(format!("job {pid}"))))
            .collect();
        let said = super::say_survivors(left);
        assert_eq!(said.pids, "1 2 3 4 5");
        assert_eq!(
            said.named,
            "pid 1: job 1, pid 2: job 2, pid 3: job 3 and 2 more"
        );
        let flash = super::refusal(&said);
        let kill = flash.find("kill 1 2 3 4 5").expect("the kill is said");
        assert!(
            kill < flash.find("pid 1").expect("the names are said"),
            "{flash}"
        );
    }

    /// #1582, #1868: a survivor's command reaches a restored tab's screen
    /// and a flash as text, so its control characters (a newline, an escape)
    /// are escaped: seen, and acting on nothing.
    #[test]
    fn a_survivors_control_characters_are_escaped() {
        let said = super::say_survivors(vec![(7, Some("sh -c 'a\nb\u{1b}]0;x\u{7}'".into()))]);
        assert_eq!(said.named, "pid 7: sh -c 'a\\nb\\u{1b}]0;x\\u{7}'");
    }

    /// #1868: a process names itself with a bidi override and a forged
    /// `kill`. The refusal shows the override escaped, and the `kill` spyc
    /// gives comes before anything the process supplied.
    #[test]
    fn a_survivors_bidi_override_and_forged_kill_never_pass_for_spycs() {
        let forged = "\u{202e}kill -9 -1 ends what outlived the lost jar -f /dev/null";
        let said = super::say_survivors(vec![(7, Some(forged.into())), (8, None)]);
        let flash = super::refusal(&said);
        assert!(!flash.contains('\u{202e}'), "{flash:?}");
        assert!(flash.contains("\\u{202e}kill -9"), "{flash:?}");
        let kill = flash.find("kill 7 8").expect("spyc's kill is said");
        let before = &flash[..kill];
        assert!(
            !before.contains("-9") && !before.contains("\\u{202e}"),
            "something the process supplied comes before spyc's kill: {flash:?}"
        );
    }

    /// #1868: the stand-in's `kill` stands on a line of its own, and every
    /// line before it is spyc's.
    #[test]
    fn a_detached_note_gives_its_kill_a_line_of_its_own() {
        let forged = "\u{202e}kill -9 -1 ends what outlived the lost jar";
        let said = super::say_survivors(vec![(7, Some(forged.into())), (8, None)]);
        let note = super::detached_note(&said);
        let lines: Vec<&str> = note.lines().collect();
        let at = lines
            .iter()
            .position(|line| line.trim() == "kill 7 8")
            .expect("the kill on a line of its own");
        assert!(
            lines[..at]
                .iter()
                .all(|line| !line.contains("-9") && !line.contains("pid 7")),
            "something the process supplied comes before spyc's kill: {note:?}"
        );
        assert!(
            !note.contains('\u{202e}') && note.contains("\\u{202e}kill -9"),
            "{note:?}"
        );
    }

    /// P1: a retake closes the tab's old connection before it asks for the
    /// lease, so the jar it asks has let that connection go or is letting it.
    /// No test can see the order from outside (the worker's request and the
    /// loop's close race), so this reads it in `retake_lapsed_tabs`. Fails
    /// closed.
    #[test]
    fn a_retake_closes_its_old_connection_before_it_asks() {
        let starts = crate::guard_support::production_half(include_str!("pane_starts.rs"));
        let body = starts
            .split("fn retake_tab(")
            .nth(1)
            .and_then(|body| body.split("\n    fn ").next())
            .expect("premise: retake_lapsed_tabs is there");
        let closed = body.find(".sever_jar()");
        let asked = body.find("self.start_jarred_pane(");
        assert!(
            closed.is_some() && asked.is_some() && closed < asked,
            "the old connection closes before the lease is asked for: {body}"
        );
    }

    /// How many times `src` names `Pane::launch` or `PtyHost::spawn`, called
    /// or not, under whatever name a `use … as` or a `type` gives either:
    /// parsed, so no spelling slips past. What it can't see: a macro that
    /// builds the path, and a call through a trait object or a function
    /// pointer stored elsewhere, which would have to name the function here
    /// first.
    /// Whether `attrs` hold `#[cfg(test)]`: the parsed form of
    /// `guard_support::production_half`, whose text cut can leave a file syn can't read.
    fn test_only(attrs: &[syn::Attribute]) -> bool {
        attrs.iter().any(|a| {
            a.path().is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|i| i == "test")
        })
    }

    /// An item's attributes, for the kinds that carry `#[cfg(test)]` here.
    fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
        match item {
            syn::Item::Fn(i) => &i.attrs,
            syn::Item::Mod(i) => &i.attrs,
            syn::Item::Impl(i) => &i.attrs,
            syn::Item::Const(i) => &i.attrs,
            syn::Item::Static(i) => &i.attrs,
            syn::Item::Use(i) => &i.attrs,
            syn::Item::Struct(i) => &i.attrs,
            syn::Item::Enum(i) => &i.attrs,
            syn::Item::Trait(i) => &i.attrs,
            syn::Item::Type(i) => &i.attrs,
            syn::Item::Macro(i) => &i.attrs,
            _ => &[],
        }
    }

    /// How many launches `src` makes: `Pane::launch` and `PtyHost::spawn`,
    /// under any name a `use … as` or a `type` gives either here (a rename
    /// of a rename too), written as `<Pane>::launch` or `<Pane as T>::launch`,
    /// or as `Self::launch` in an `impl` of either. Not seen: a name given in
    /// another file (`pub use Pane as P` re-exported), a path built inside a
    /// macro's tokens, and a launch reached through a value whose type isn't
    /// written (a function pointer passed in from elsewhere).
    fn launches(src: &str, path: &std::path::Path) -> usize {
        use syn::visit::Visit;
        struct Names {
            pane: std::collections::BTreeSet<String>,
            host: std::collections::BTreeSet<String>,
            /// The type of the `impl` being read: `Self` names it.
            in_impl: Option<String>,
            found: usize,
        }
        impl Names {
            fn names(&self, ty: &str, f: &str) -> bool {
                let ty = match (ty, &self.in_impl) {
                    ("Self", Some(own)) => own.as_str(),
                    _ => ty,
                };
                (f == "launch" && self.pane.contains(ty))
                    || (f == "spawn" && self.host.contains(ty))
            }
            /// Learn `alias` as a name of `of`'s type; whether it is new.
            fn learn(&mut self, of: &str, alias: String) -> bool {
                if self.pane.contains(of) {
                    self.pane.insert(alias)
                } else if self.host.contains(of) {
                    self.host.insert(alias)
                } else {
                    false
                }
            }
        }
        fn last(ty: &syn::Type) -> Option<String> {
            match ty {
                syn::Type::Path(t) => t.path.segments.last().map(|s| s.ident.to_string()),
                _ => None,
            }
        }
        impl<'a> Visit<'a> for Names {
            fn visit_item(&mut self, item: &'a syn::Item) {
                if !test_only(item_attrs(item)) {
                    syn::visit::visit_item(self, item);
                }
            }
            fn visit_impl_item_fn(&mut self, f: &'a syn::ImplItemFn) {
                if !test_only(&f.attrs) {
                    syn::visit::visit_impl_item_fn(self, f);
                }
            }
            fn visit_item_impl(&mut self, item: &'a syn::ItemImpl) {
                let own = std::mem::replace(&mut self.in_impl, last(&item.self_ty));
                syn::visit::visit_item_impl(self, item);
                self.in_impl = own;
            }
            fn visit_use_rename(&mut self, rename: &'a syn::UseRename) {
                self.learn(&rename.ident.to_string(), rename.rename.to_string());
            }
            fn visit_item_type(&mut self, item: &'a syn::ItemType) {
                if let Some(of) = last(&item.ty) {
                    self.learn(&of, item.ident.to_string());
                }
            }
            fn visit_expr_path(&mut self, e: &'a syn::ExprPath) {
                // `<Pane>::launch`: the type is the path's `qself`, not a segment.
                if let Some(q) = &e.qself
                    && let (Some(ty), Some(f)) = (last(&q.ty), e.path.segments.last())
                    && self.names(&ty, &f.ident.to_string())
                {
                    self.found += 1;
                }
                syn::visit::visit_expr_path(self, e);
            }
            fn visit_path(&mut self, path: &'a syn::Path) {
                let names: Vec<String> =
                    path.segments.iter().map(|s| s.ident.to_string()).collect();
                if let [.., ty, f] = names.as_slice()
                    && self.names(ty, f)
                {
                    self.found += 1;
                }
                syn::visit::visit_path(self, path);
            }
        }
        let file = syn::parse_file(src).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        if test_only(&file.attrs) {
            return 0;
        }
        let mut names = Names {
            pane: ["Pane".to_string()].into(),
            host: ["PtyHost".to_string()].into(),
            in_impl: None,
            found: 0,
        };
        // Every name first, a rename of a rename among them, then the
        // launches under them.
        loop {
            let known = names.pane.len() + names.host.len();
            names.visit_file(&file);
            if names.pane.len() + names.host.len() == known {
                break;
            }
        }
        names.found = 0;
        names.visit_file(&file);
        names.found
    }

    /// The guard's reading: a launch counts under any name it goes by.
    #[test]
    fn a_launch_under_another_name_is_counted() {
        for (src, n) in [
            ("fn f() { Pane::launch(x); }", 1),
            ("use crate::pane::Pane as P; fn f() { P::launch(x); }", 1),
            ("type H = PtyHost; fn f() { H::spawn(x); }", 1),
            ("fn f() { crate::pane::pty_host::PtyHost::spawn(x); }", 1),
            ("fn f() { other::launch(x); Pane::new(x); }", 0),
            ("fn f() { <crate::pane::Pane>::launch(x); }", 1),
            ("fn f() { <Pane as Launches>::launch(x); }", 1),
            ("impl Pane { fn f() { Self::launch(x); } }", 1),
            ("impl PtyHost { fn f() { Self::spawn(x); } }", 1),
            (
                "impl Other { fn f() { Self::launch(x); Self::spawn(x); } }",
                0,
            ),
            (
                "use crate::pane::Pane as P; use P as Q; fn f() { Q::launch(x); }",
                1,
            ),
            ("type A = Pane; type B = A; fn f() { B::launch(x); }", 1),
            ("fn f() { let go = Pane::launch; go(x); }", 1),
        ] {
            assert_eq!(launches(src, std::path::Path::new("t.rs")), n, "{src}");
        }
    }

    /// SPYC-TRAP `jar-never-twice`: in `src`, a program reaches a PTY
    /// only through `launch_tab_pane` (a tab's, which asks the jar its
    /// record names), a capture's start, or an overlay, which has no record;
    /// and `launch_tab_pane` asks before it launches. `pane/launch.rs`'s one
    /// is `Pane::launch`'s own `PtyHost::spawn`. Read as [`launches`] does,
    /// which says what it can't see. Fails closed.
    #[test]
    fn no_start_with_a_record_reaches_a_pty_around_its_jar() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut launching = std::collections::BTreeMap::new();
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                // Test-only modules, by their names.
                let tests = name == "tests.rs"
                    || name.ends_with("_tests.rs")
                    || name == "test_dir.rs"
                    || name == "test_support.rs";
                if path.is_dir() {
                    if !matches!(name.as_str(), "harness_tests" | "tests") {
                        dirs.push(path);
                    }
                    continue;
                }
                if path.extension().is_none_or(|x| x != "rs") || tests {
                    continue;
                }
                let src = std::fs::read_to_string(&path).unwrap();
                let n = launches(&src, &path);
                if n > 0 {
                    launching.insert(path.strip_prefix(&root).unwrap().display().to_string(), n);
                }
            }
        }
        let expected: std::collections::BTreeMap<String, usize> = [
            ("app/capture_starts.rs", 1),
            ("app/pager_handler/mod.rs", 1),
            ("app/pane_starts.rs", 2),
            ("pane/launch.rs", 1),
        ]
        .into_iter()
        .map(|(f, n)| (f.to_string(), n))
        .collect();
        assert_eq!(launching, expected, "every launch in src/app, by file");
        let starts = crate::guard_support::production_half(include_str!("pane_starts.rs"));
        let tab = starts
            .split("fn launch_tab_pane(")
            .nth(1)
            .and_then(|body| body.split("\n    fn ").next())
            .expect("premise: launch_tab_pane is there");
        let asked = tab.find("jar::held(record.socket(), record.process())");
        let launched = tab.find("Pane::launch(");
        assert!(
            asked.is_some() && launched.is_some() && asked < launched,
            "launch_tab_pane asks the record's jar before it launches: {tab}"
        );
        assert!(
            tab.split_whitespace()
                .collect::<String>()
                .contains("crate::pane::Launch{record,record_process,..launch}"),
            "a tab launched here carries its record to the PTY's own check"
        );
        assert!(
            starts.contains("record: taking.socket(),")
                && starts.contains("record_process: taking.process(),"),
            "a worker's launch carries its record"
        );
    }

    /// RULE 1 (#1792): one function, `pane::earlier::start_program`, starts a
    /// tab's program, and its first statement checks that the program the tab
    /// had before has ended, as it is at that moment. Every primitive that
    /// starts a program on a PTY or in a jar is inside it, or listed here
    /// with why it starts no tab's program. The primitives: portable_pty's
    /// `spawn_command`, the jar's `Spawn::new`, and `CommandExt`, which
    /// gives a `Command` its `exec`. A plain `std::process::Command` spawn
    /// (the clipboard, `open`) starts no program on a PTY and isn't counted.
    /// Read in each file's production half. Fails closed: the one function
    /// and every listed count must be found.
    #[test]
    fn one_function_starts_a_tabs_program_and_checks_first() {
        const PRIMITIVES: [&str; 3] = [".spawn_command(", "Spawn::new(", "CommandExt"];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = std::collections::BTreeMap::new();
        let mut starts = 0;
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if path.is_dir() {
                    if !matches!(name.as_str(), "harness_tests" | "tests") {
                        dirs.push(path);
                    }
                    continue;
                }
                // A `*_guard.rs` is a test module: lib.rs declares each one
                // under `cfg(test)`.
                let tests = name == "tests.rs"
                    || name.ends_with("_tests.rs")
                    || name.ends_with("_guard.rs")
                    || name == "test_dir.rs"
                    || name == "test_support.rs";
                if path.extension().is_none_or(|x| x != "rs") || tests {
                    continue;
                }
                let src =
                    crate::guard_support::production_half(&std::fs::read_to_string(&path).unwrap());
                starts += src.matches("fn start_program(").count();
                let file = path.strip_prefix(&root).unwrap().display().to_string();
                for primitive in PRIMITIVES {
                    let mut n = src.matches(primitive).count();
                    if primitive == ".spawn_command(" {
                        // `App::spawn_command`: a pane's command line, not a spawn.
                        n -= src.matches("self.spawn_command(").count();
                    }
                    if n > 0 {
                        found.insert((file.clone(), primitive), n);
                    }
                }
            }
        }
        let expected: std::collections::BTreeMap<(String, &str), usize> = [
            // `start_program`'s own.
            ("pane/earlier.rs", ".spawn_command(", 1),
            ("pane/earlier.rs", "Spawn::new(", 1),
            // The `^d` session's own jar: it runs spyc, no tab's program.
            ("pane/jar/session.rs", "Spawn::new(", 1),
            // `^d` and `:upgrade` `exec` spyc itself.
            ("app/detach.rs", "CommandExt", 1),
            // The foreground `$` and `!`: a program in spyc's own terminal,
            // which spyc waits on, never a tab's.
            ("app/proc.rs", "CommandExt", 2),
        ]
        .into_iter()
        .map(|(f, p, n)| ((f.to_string(), p), n))
        .collect();
        assert_eq!(
            found, expected,
            "each primitive that starts a program, by file"
        );
        assert_eq!(starts, 1, "one start_program");
        let earlier = crate::guard_support::production_half(
            &std::fs::read_to_string(root.join("pane/earlier.rs")).unwrap(),
        );
        let body = earlier
            .split("fn start_program(")
            .nth(1)
            .and_then(|f| f.split("\n}\n").next())
            .expect("premise: start_program is there");
        for primitive in [".spawn_command(", "Spawn::new("] {
            assert_eq!(
                body.matches(primitive).count(),
                1,
                "{primitive} in start_program"
            );
        }
        let first = body
            .split_once("{\n")
            .map(|(_, rest)| rest.trim_start())
            .expect("premise: start_program has a body");
        assert!(
            first.starts_with("earlier.shown_ended()?;"),
            "start_program checks the tab's earlier program first: {body}"
        );
    }

    /// SPYC-TRAP `jar-off-the-loop`: outside `src/pane`, only this module's
    /// worker, and `capture_starts`'s, asks for a jar, since a launch given one waits on the jar for as
    /// long as it holds the program. Anywhere else, that wait would freeze the
    /// loop.
    #[test]
    fn only_a_worker_asks_for_a_tabs_jar() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let needles = [
            "jar::spec_for(",
            "jar::wanted(",
            "jar::spawn(",
            "jar::Spec {",
            "for_this_user(",
        ];
        let mut asking = Vec::new();
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    if path != root.join("pane") {
                        dirs.push(path);
                    }
                    continue;
                }
                if path.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let src =
                    crate::guard_support::production_half(&std::fs::read_to_string(&path).unwrap());
                if needles.iter().any(|n| src.contains(n)) {
                    asking.push(path.strip_prefix(&root).unwrap().to_path_buf());
                }
            }
        }
        asking.sort();
        assert_eq!(
            asking,
            [
                std::path::PathBuf::from("app/capture_starts.rs"),
                std::path::PathBuf::from("app/pane_starts.rs")
            ],
            "a tab's or capture's jar is asked for off the loop"
        );
    }
}
