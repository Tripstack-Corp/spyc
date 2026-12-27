//! A jarred tab's start, off the loop. Starting a jar, or taking a restored
//! tab's back, waits on it: the store's check of the first jar, a jar's first
//! run, an upgrade it's parked in. So the tab opens at once on a stand-in that
//! says so, a worker launches its pane, and the pane takes the stand-in's place
//! when it lands ([`App::apply_pane_starts`], in the pre-recv drain). A jar
//! that never started its program leaves the tab `[not started]`, why on its
//! screen, and `^a R` starts it again, unless the start had run: then nothing
//! names what it started (#1792), and `^a x` closes the tab. One refused beside
//! what the tab's program left started nothing, and `^a R` starts the tab once
//! that has gone (#1910); one that failed before it looked leaves the program
//! for `^a R` to look for (#2494).
//!
//! A live tab whose jar ended this spyc's lease, as a spyc stopped past its
//! jars' deadline finds, is taken back the same way: it stays labelled
//! `[detached]` on a stand-in while a worker takes the jar back, and the pane
//! starts from the jar's snapshot and replay, losing nothing the jar's ring
//! held.
//!
//! Every start whose record names a jar (a restored tab's saved one, the
//! one a restart replaces) asks that jar first ([`jar::held`], SPYC-TRAP
//! `jar-never-twice`). One that may still hold the program takes it back,
//! or, for a restart, ends it there and sees the jar go before anything
//! starts; with jars off, a restored tab whose jar runs comes back
//! `[detached]`, saying why and what to do. A retake closes the tab's old
//! connection before it asks for the lease.
//!
//! What's typed into a starting tab is dropped: nothing runs to read it, and
//! keys held back would reach a program that has drawn a prompt they weren't
//! typed for. A tab closed or restarted while it starts takes nothing: the
//! pane that lands for it is ended at once. A quit waits for every start in
//! flight and ends what it started (`in_flight`). A landing lands only on the
//! stand-in of the start that launched it, never on a later start that took the
//! tab's id back, as a restore does (#1792).

use std::path::{Path, PathBuf};

use crate::pane::earlier::Earlier;
use crate::pane::jar;
use crate::pane::tabs::{AsGiven, StartEnv};
use crate::state::sessions::SavedTab;

use super::landing::spawn_worker;
use super::state::ProjectId;
use super::{App, Pane, Wake};

mod codex;
mod far;
mod held;
mod in_flight;
mod left;
mod left_running;
mod still_there;
mod store_wait;
mod taking;
mod unseen;

pub(super) use codex::note_codex_launch;
use held::held_by_its_saves_jar;
use taking::{SeesItsExit, Taking, carry_over};
use unseen::{
    LastJar, failed_start, left_behind, refused_at, refused_beside, restored_beside_survivors,
    said, unended_refusal, unseen_refusal,
};

/// A jarred tab's pane, launched on a worker, or why it wasn't.
pub(super) struct PaneStart {
    project: ProjectId,
    /// The tab's id (`TabInfo::id`): a tab restarted meanwhile has a new one.
    tab: String,
    /// The start that launched it, as its stand-in's watch: it lands only on
    /// that stand-in (`Pane::stands_in_for`), never on a later start that
    /// took its tab's id back (#1792). In memory only, never saved.
    start: jar::Watch,
    pane: anyhow::Result<Pane>,
    retake: bool,
    /// The jar a restored or lapsed tab takes back.
    socket: Option<std::path::PathBuf>,
    /// That jar as a process, when the record names it.
    process: Option<jar::JarProcess>,
    /// What the tab had, for a start that fails before it looks to leave to
    /// the next (#2494).
    kept: Earlier,
    /// The jar it was to take back or end first, whose program ends with a
    /// tab that wants the start no more (`in_flight`); `None` for a new tab.
    left: Option<(String, jar::LeftJar)>,
}

/// What a tab's start knows of a jar that may still hold its program: the
/// record it asks that jar by.
#[derive(Clone, Copy)]
pub(super) enum Record<'a> {
    /// A new tab: no jar ran its program.
    None,
    /// A restored tab, whose saved jar is taken back while it runs.
    Restoring(&'a SavedTab),
    /// A restored tab whose program is only taken back from its saved jar,
    /// never started in its place (`session_restore::unsent`).
    TakingBack(&'a SavedTab),
    /// A tab for a jar no spyc owned, taken back from the pop-up that offers
    /// it: a program that ended there, killed or not, is shown at its end
    /// (#2131), never taken for one a quit ended.
    Orphan(&'a SavedTab),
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
            Self::Restoring(saved) | Self::TakingBack(saved) | Self::Orphan(saved) => {
                saved.jar_socket.as_deref()
            }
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

    /// That jar as a process, when the record names it.
    pub(super) const fn process(self) -> Option<jar::JarProcess> {
        match self {
            Self::None | Self::Lost(..) => None,
            Self::Restoring(saved) | Self::TakingBack(saved) | Self::Orphan(saved) => {
                saved.jar_process
            }
            Self::Replacing(_, process) => process,
        }
    }

    pub(super) const fn restoring(self) -> Option<&'a SavedTab> {
        match self {
            Self::Restoring(saved) | Self::TakingBack(saved) | Self::Orphan(saved) => Some(saved),
            Self::None | Self::Replacing(..) | Self::Lost(..) => None,
        }
    }

    /// Whether the record says a kill went to the program, its end unseen.
    const fn told(self) -> bool {
        use crate::state::sessions::SavedProgramState as State;
        match self {
            Self::Restoring(saved) | Self::TakingBack(saved) | Self::Orphan(saved) => {
                matches!(saved.program_state, State::ToldToEnd | State::StartingTold)
            }
            Self::Lost(_, facts) => facts.told_to_end,
            Self::None | Self::Replacing(..) => false,
        }
    }
}

/// What a worker launches a jarred tab's pane from: [`crate::pane::Launch`],
/// owned.
struct JarredLaunch {
    /// The program the tab had before (`crate::pane::earlier`).
    earlier: Earlier,
    /// What this start leaves the tab to look for, should it fail before it
    /// looks: the tab's, unless a jar was found running that may run a program
    /// another spyc started since, that nothing names (#2494): any but the
    /// process a restored tab's save names (#2553).
    kept: Earlier,
    /// What the tab knows of what this start starts.
    forget: crate::pane::earlier::Forget,
    command: String,
    rows: u16,
    cols: u16,
    cwd: std::path::PathBuf,
    context_path: std::path::PathBuf,
    extra_env: Vec<(String, String)>,
    project_env: Vec<(String, String)>,
    /// The shell that runs the command in place of the project's `$SHELL`
    /// (`crate::pane::Launch::shell`).
    shell: Option<String>,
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
        // The jar a refusal tells of, as its process or its lock now says.
        let jar_process = taking.last_process();
        // Whether the program the restart replaces was seen to end.
        let end_replaced = |old: &Path| -> anyhow::Result<bool> {
            let place = place_while(place.as_ref(), watch)?;
            let seen = match jar::end_held(&place, old, taking.process(), taking.own(), Some(watch))
            {
                Err(e) if e.downcast_ref::<jar::GoneUnseen>().is_some() => {
                    let jar = LastJar::at(Some(old), jar_process);
                    left_behind(program, watch.unended(), true, jar)?;
                    false
                }
                Err(e) if e.downcast_ref::<jar::GoneFirst>().is_some() => {
                    let jar = LastJar::at(Some(old), jar_process);
                    left_behind(program, watch.unended(), false, jar)?;
                    false
                }
                ended => {
                    ended?;
                    true
                }
            };
            self.forget.saw_its_end();
            // A tab closed as its old program ended wants nothing started.
            anyhow::ensure!(watch.wanted(), "its tab closed, so nothing was started");
            Ok(seen)
        };
        // One whose end wasn't seen is named while it runs (#2025).
        let end_replaced = |old: &Path| {
            end_replaced(old).inspect_err(|_| {
                if let Some(program) = program {
                    watch.end_unseen(program);
                }
            })
        };
        let mut earlier = self.earlier;
        // The jar this start asks for, which a refusal names.
        let asked = taking
            .socket()
            .map(Path::to_path_buf)
            .or_else(|| place.as_ref().map(|p| p.socket(tab)));
        // SPYC-TRAP(jar-never-twice): a start in the place of a program whose
        // end nothing saw looks for what it left before anything else can
        // refuse the start: one refused first would read as a tab that never
        // ran a program (#1851).
        match taking {
            Taking::Start {
                replacing: Some(old),
                ..
            }
            | Taking::Native(old, ..) => {
                if end_replaced(old)? {
                    earlier = Earlier::Ended;
                }
            }
            Taking::Start {
                lost: Some(lost), ..
            } => {
                let jar = LastJar::at(Some(&lost.0), lost.1.process);
                left_behind(program, watch.unended(), lost.1.told_to_end, jar)?;
            }
            Taking::Start { .. } | Taking::Retake(..) => {}
        }
        if !taking.takes_back(tab, place.as_ref()) {
            earlier
                .shown_ended()
                .map_err(|e| said(e.into(), LastJar::at(asked.as_deref(), jar_process)))?;
            watch.found_ended();
        }
        let spec = jar_spec(taking, place.as_ref(), tab, watch)?;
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
                shell: self.shell.as_deref(),
                ssh_agent: self.ssh_agent.as_deref(),
                jar: spec,
                record: taking.socket(),
                record_process: taking.process(),
                earlier,
                forget: self.forget.clone(),
            },
            wake,
        )
        .map_err(|e| said(e, LastJar::at(asked.as_deref(), jar_process)))
    }
}

/// `place`, or this user's once the store has checked its `spyc-jar`, waited
/// for while the tab `watch` watches wants its start: one closed lands at
/// once, however slow that `spyc-jar` is.
pub(super) fn place_while(
    place: Option<&jar::Place>,
    watch: &jar::Watch,
) -> anyhow::Result<jar::Place> {
    place.map_or_else(
        || jar::Place::for_this_user_while(|| watch.wanted()),
        |place| Ok(place.clone()),
    )
}

/// What `taking` asks of `tab`'s jar, in `place` (this user's when `None`);
/// `None` for a program on a PTY of spyc's.
fn jar_spec(
    taking: &Taking,
    place: Option<&jar::Place>,
    tab: &str,
    watch: &jar::Watch,
) -> anyhow::Result<Option<jar::Spec>> {
    // SPYC-TRAP(jar-off-the-loop): a jar's spec is made only on this start's
    // worker; with one, the launch waits on the jar.
    let place = || place_while(place, watch).map(Some);
    let spec = match taking {
        Taking::Start {
            restoring,
            back_only,
            after_quit,
            ..
        } => {
            let mut spec =
                jar::spec_for(place()?, tab, restoring.as_deref())?.after_a_quit(*after_quit);
            spec.only_back = *back_only;
            spec
        }
        Taking::Native(..) => return Ok(None),
        Taking::Retake(socket, process, marked) => {
            watch.knew_pastes_marked(*marked);
            jar::spec_for(place()?, tab, None)?.retaking(socket.clone(), *process)
        }
    };
    Ok(Some(spec.watched(Some(watch.clone()))))
}

impl JarredLaunch {
    /// `launch`, owned for a worker.
    fn from(launch: &crate::pane::Launch) -> Self {
        Self {
            earlier: launch.earlier,
            kept: launch.earlier,
            forget: launch.forget.clone(),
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
            shell: launch.shell.map(str::to_owned),
            ssh_agent: launch.ssh_agent.map(Path::to_path_buf),
        }
    }
}

impl App {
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
        let held = jar::held(record.socket(), record.process())
            .or_else(|| match record {
                // The replaced tab's own connection holds its program (#1825).
                Record::Replacing(socket, _) => self.own_link_to(socket).map(|_| socket),
                Record::None
                | Record::Restoring(_)
                | Record::TakingBack(_)
                | Record::Orphan(_)
                | Record::Lost(..) => None,
            })
            .map(Path::to_path_buf);
        // #1582: a restored tab whose jar has gone while what its program
        // left still runs is left [detached], naming no pid.
        let size = (launch.rows, launch.cols);
        if held.is_none()
            && let Some(left) = restored_beside_survivors(record, size, &wake)
        {
            return left;
        }
        let mut owned = JarredLaunch::from(&launch);
        if held.is_some() && !held_by_its_saves_jar(record, &self.own_socket(tab)) {
            owned.kept = Earlier::Unknown {
                told: launch.earlier.told(),
                saved: false,
                jarred: true,
            };
            // SPYC-TRAP(jar-never-twice): nor does a restore whose jar, not
            // the process its save names, goes before its start looks go by
            // the program that save names.
            if record.restoring().is_some() {
                owned.earlier = owned.kept;
            }
        }
        // Without a jar to ask, there is no program to take back.
        anyhow::ensure!(
            jarred || held.is_some() || !matches!(record, Record::TakingBack(_)),
            "its jar has gone, so nothing was started"
        );
        let taking = match (jarred, held, record) {
            (false, None, _) => {
                if let Record::Lost(socket, facts) = record {
                    let jar = LastJar::at(Some(socket), facts.process);
                    let left = (facts.looks_for(), facts.unended());
                    if let Err(e) = left_behind(left.0, left.1, facts.told_to_end, jar) {
                        return refused_beside(&e, socket, facts, size, wake);
                    }
                }
                let (socket, earlier) = (record.socket(), launch.earlier);
                let forget = launch.forget.clone();
                let (record, record_process) = (record.socket(), record.process());
                return match Pane::launch(
                    crate::pane::Launch {
                        record,
                        record_process,
                        ..launch
                    },
                    wake.clone(),
                ) {
                    Err(e) if crate::pane::earlier::refused(&e).is_some() => {
                        let e = said(e, LastJar::at(socket, record_process));
                        let jar = (socket, record_process);
                        refused_at(&e, jar, earlier, &forget, size, wake)
                    }
                    launched => launched,
                };
            }
            // With jars off, a restored tab whose jar runs is left to it,
            // keeping what the tab knew of its program (#1792).
            (
                false,
                Some(socket),
                Record::Restoring(_)
                | Record::TakingBack(_)
                | Record::Orphan(_)
                | Record::None
                | Record::Lost(..),
            ) => {
                let why = self.left_in_its_jar(jars, &socket, record.told());
                let left = jar::detached(&socket, &why, size).or_process(record.process());
                let mut pane = Pane::standing_in(left, false, size, wake)?;
                pane.host.set_told_to_end(record.told());
                return Ok(pane);
            }
            (false, Some(socket), Record::Replacing(_, process)) => {
                let own = self.own_link_to(&socket);
                Taking::Native(socket, process, own)
            }
            (true, held, record) => {
                let ends = self.ends_its_jar_first(record, held.as_deref());
                let replacing = held.filter(|_| ends);
                Taking::Start {
                    restoring: record.restoring().cloned().map(Box::new),
                    back_only: matches!(record, Record::TakingBack(_)),
                    after_quit: matches!(record, Record::Restoring(_)).then_some(launch.earlier),
                    own: replacing.as_deref().and_then(|s| self.own_link_to(s)),
                    replacing,
                    replacing_process: record.process().filter(|_| ends),
                    lost: match record {
                        Record::Lost(socket, facts) => {
                            Some(Box::new((socket.to_path_buf(), facts)))
                        }
                        _ => None,
                    },
                }
            }
        };
        self.start_jarred_pane(self.state.active, owned, tab, taking, wake)
    }

    /// What a restored tab whose jar at `socket` runs says when this spyc
    /// runs tabs without jars: why it wasn't started, and what to do; `told`
    /// once a kill went to its program, its end unseen (#1792).
    fn left_in_its_jar(&self, jars: bool, socket: &Path, told: bool) -> String {
        let cause = if jars {
            "this session runs tabs without jars, as you chose"
        } else {
            "`[pane] jars = false` runs tabs without jars"
        };
        let ends = if told { " if it hasn't ended," } else { "" };
        format!(
            "{}, so it wasn't started again here: {cause}.\n^a R ends it in its jar{ends} and \
             starts it here. To take it back instead, turn jars on (`[pane] jars = true`) and \
             restore the session again (spyc -r).",
            jar::held_says(socket, told)
        )
    }

    /// Take back each live tab whose jar ended this spyc's lease
    /// (`JAR_PROTOCOL.md`, decision G), and each whose jar, running where it
    /// couldn't be reached, has ended since, which the take-back then says
    /// (#1800): its pane in a stand-in's hands while a worker does. Whether
    /// any.
    pub(crate) fn retake_lapsed_tabs(&mut self) -> bool {
        let lapsed: Vec<_> = self
            .runtime
            .every_tab_set()
            .flat_map(|(project, tabs)| {
                tabs.tabs()
                    .iter()
                    .filter(|e| e.pane.lease_lapsed() || e.pane.host.unreached_jar_ended())
                    .filter(|e| e.pane.jar_socket().is_some())
                    .map(move |e| (project, e.info.id.clone()))
            })
            .collect();
        for (project, tab) in &lapsed {
            self.retake_tab(*project, tab);
        }
        self.retake_stalled_tabs() || !lapsed.is_empty()
    }

    /// Take back the jar of `project`'s tab `tab`, its pane in a stand-in's
    /// hands while a worker does: a tab whose jar ended its lease, or one
    /// detached because its jar couldn't be reached.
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
        let had = entry.pane.earlier();
        let forget = crate::pane::earlier::Forget::default();
        // A save made meanwhile names what the tab ran (#2585).
        forget.goes_by(had);
        // A tab whose own jar couldn't be reached names what that ran, for
        // `^a R` once it has gone (#2553). One whose jar ended its lease
        // doesn't: another spyc may have had that jar since.
        let unreached = entry.pane.host.jar_facts().unreached;
        let kept = Some(had).filter(|had| unreached && matches!(had, Earlier::Ran { .. }));
        // The old connection closes before the lease is asked for.
        entry.pane.host.sever_jar();
        let (rows, cols) = entry.pane.host.last_size;
        let launch = JarredLaunch {
            forget,
            // A retake starts nothing: with its jar gone, it ends.
            earlier: Earlier::Unknown {
                told: false,
                saved: false,
                jarred: true,
            },
            kept: kept.unwrap_or(Earlier::None),
            command: entry.info.command.clone(),
            rows,
            cols,
            cwd: entry.info.cwd.clone(),
            context_path: self.view.project().context_path.clone(),
            extra_env: Vec::new(),
            // A retake starts nothing.
            project_env: Vec::new(),
            shell: None,
            ssh_agent: None,
        };
        let process = entry.pane.host.jar_facts().process;
        let taking = Taking::Retake(socket, process, entry.pane.known_paste_mode());
        let wake = self.make_pane_wake();
        let Ok(stand_in) = self.start_jarred_pane(project, launch, tab, taking, wake) else {
            return;
        };
        let entry = self
            .runtime
            .every_tab_set_mut()
            .find(|(p, _)| *p == project)
            .and_then(|(_, tabs)| tabs.tabs_mut().iter_mut().find(|e| e.info.id == tab));
        if let Some(entry) = entry {
            // Its connection is over; ending the pane signals nothing.
            // What it held for its jar's answer goes on to the stand-in, and
            // from it to the pane taken back.
            stand_in
                .host
                .forget
                .replacing(entry.pane.host.forget.replaced());
            let mut lapsed = std::mem::replace(&mut entry.pane, stand_in);
            let told = lapsed.host.jar_facts().told_to_end;
            entry.pane.host.set_told_to_end(told);
            entry.pane.hold_input(lapsed.take_undelivered_input());
            // The input that waited on the connection has been tried by now, so
            // what the jar refused of it is among these notes.
            self.say_last(lapsed.take_jar_notes());
            lapsed.shutdown_detached(END_WAIT, A_LAPSED_TAB.into(), self.closes());
        }
    }

    /// Say the last of `notes`, what a pane just replaced had to say.
    fn say_last(&mut self, mut notes: Vec<String>) {
        if let Some(note) = notes.pop() {
            self.state.flash_error(note);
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
            .or_else(|| lost.as_ref().map(|l| l.0.clone()));
        // The jar a start asks for, which the tab keeps once the start has made
        // it forget its program (#1792): a save taken meanwhile says it.
        if matches!(taking, Taking::Start { .. }) {
            launch
                .forget
                .asks(socket.clone().unwrap_or_else(|| self.own_socket(tab)));
            launch.forget.goes_by(launch.earlier);
        }
        // The jar as the record names it, or as the replaced tab's own
        // connection reaches it, read as the restart takes that connection
        // over: the stand-in names it, so a restart in its place finds the jar
        // while it runs, and a refused start says so (#1825).
        let process = taking
            .process()
            .or_else(|| taking.own().and_then(jar::OwnLink::jar_process));
        let retake = matches!(taking, Taking::Retake(..));
        let kept = launch.kept;
        let (jarred, watch) = jar::starting_watched(taking.note(), socket.as_deref(), size);
        self.may_keep_its_agents_size(&watch, &launch.command);
        // What the tab knew of its program (#1582). A retake's tab keeps its own.
        let replaced = match &taking {
            Taking::Start {
                replacing: Some(s), ..
            }
            | Taking::Native(s, ..) => self.facts_of(s),
            _ => lost.map(|l| l.1),
        };
        let program = taking.program(launch.earlier, replaced);
        let left = self.left_by(&taking, tab, &launch.command, (process, program));
        let left_again = left.clone();
        carry_over(&watch, replaced, socket.as_deref(), launch.earlier);
        let mut stand_in = Pane::standing_in(jarred.or_process(process), true, size, wake.clone())?
            .started_by(watch.clone());
        stand_in.host.forget = launch.forget.clone();
        // A restore of a save whose kill went keeps it, as the start says it.
        if let Taking::Start {
            restoring: Some(saved),
            replacing,
            ..
        } = &taking
            && (replacing.is_some() || Record::Restoring(saved).told())
        {
            stand_in.host.set_told_to_end(true);
            watch.told_before();
            if let Some(socket) = replacing {
                watch.told_to_end(socket);
            }
        }
        // The replaced tab's connection is the start's from here: its pane,
        // replaced next, signals nothing through it (#1792).
        taking.hand_over();
        // A startup tab starts before `run()`: its landing wakes the loop
        // once it runs.
        let results = self
            .runtime
            .pane_starts
            .sender_awaited(self.loop_waker(Wake::PaneStart));
        let place = self.runtime.jar_place.clone();
        let (tab, again) = (tab.to_string(), tab.to_string());
        let socket_again = socket.clone();
        let (start, start_again) = (watch.clone(), watch.clone());
        spawn_worker(
            results,
            move || {
                let _exit = SeesItsExit(&taking, &watch);
                before_launch(&tab, socket.as_deref());
                let pane = launch.run(&tab, place, &taking, program, &watch, wake);
                // A test holds a start here, its jar owned and its program
                // running, the pane not yet landed on the loop.
                if !retake && pane.is_ok() {
                    crate::pause::at("tab.jar-started");
                }
                PaneStart {
                    project,
                    tab,
                    start,
                    pane,
                    retake,
                    socket,
                    process,
                    kept,
                    left,
                }
            },
            move |panic| PaneStart {
                project,
                tab: again,
                start: start_again,
                pane: Err(anyhow::anyhow!("the tab's start stopped: {panic}")),
                retake,
                socket: socket_again,
                process,
                kept,
                left: left_again,
            },
        );
        Ok(stand_in)
    }

    /// Put each landed pane in its tab's place. Whether any landed.
    pub(crate) fn apply_pane_starts(&mut self) -> bool {
        let left = self.runtime.left_running.drain();
        let said = self.say_what_was_left(left);
        let landed = self.runtime.pane_starts.drain();
        if landed.is_empty() {
            return said;
        }
        let tabs: Vec<String> = landed.iter().map(|start| start.tab.clone()).collect();
        for start in landed {
            let origin = Some(self.tab_origin(&start.tab));
            if start.project == self.state.active {
                self.noting_from(origin, |app| app.land_pane_start(start));
            } else if self.state.has_project(start.project) {
                self.noting_from(origin, |app| {
                    app.land_in(start.project, |app| app.land_pane_start(start));
                });
            } else {
                self.end_unwanted_start(start.pane, start.left);
            }
        }
        self.far_question_outdated(&tabs);
        self.remake_links(&tabs);
        for note in crate::pane::jar::take_token_notes() {
            self.state.flash_info(note);
        }
        self.runtime.autosave.start_landed = true;
        true
    }

    /// `pane` in the place of the tab `tab`'s stand-in, or, when it never
    /// started its program, a stand-in saying why; one for want of a usable
    /// jar is offered to run without one (`app::jarless`). It lands only on
    /// the stand-in of the start that launched it: one that finds none, its
    /// tab closed, restarted or put back by a restore since, is ended.
    fn land_pane_start(&mut self, start: PaneStart) {
        let PaneStart {
            project,
            tab,
            start,
            pane,
            retake,
            socket,
            process,
            kept,
            left,
        } = start;
        let wake = self.make_pane_wake();
        let exit_wake = wake.clone();
        let tokenless = self.tokenless_at_its_own(pane.as_ref().ok(), socket.as_deref());
        let Some(entry) = self
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .and_then(|tabs| stand_in_of(tabs, &tab, &start))
        else {
            self.end_unwanted_start(pane, left);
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
            // A tab left detached runs nothing here: what its start started,
            // nothing named.
            Ok(pane) if pane.detached() && pane.host.jar_facts().program().is_none() => {
                held::left_detached(pane, &entry.pane, kept, tokenless)
            }
            Ok(pane) => pane,
            Err(e) => {
                self.state.note_error(&format!(
                    "tab {} didn't start: {e:#}",
                    entry.info.shown_label()
                ));
                let stand_in = if let Some(far) = &entry.info.far {
                    far::failed(&e, far, size, wake)
                } else {
                    let had = (socket.as_deref(), process, retake);
                    failed_start(e, &entry.pane, kept, had, size, wake)
                };
                match stand_in {
                    Ok(pane) => pane,
                    Err(e) => {
                        self.state.flash_error(format!("pane: {e:#}"));
                        return;
                    }
                }
            }
        };
        let has = pane.host.last_size;
        entry.info.size_kept = pane.adopted() && has != size && start.keeps(has);
        if entry.info.size_kept {
            super::shell_agents::schedule_look(&mut entry.info, std::time::Instant::now());
        } else {
            let _ = pane.resize(size.0, size.1);
        }
        // What the tab's start says once it has started the program.
        let ran = started
            && !pane.detached()
            && !pane.adopted()
            && (entry.info.far.is_none() || pane.jarred());
        let notes = std::mem::take(&mut entry.info.when_started);
        let last = entry.info.last_program.take().filter(|_| ran);
        let adopted = pane.adopted();
        if adopted {
            self.state.note_event(&format!(
                "{}: taken back from its jar",
                crate::pane::tabs::shown_label(&crate::pane::tabs::strip_exit_suffix(
                    entry.info.label.as_given(AsGiven::TakenBackNote)
                ))
            ));
        }
        settle_landed_tab(&mut entry.info, &pane, started);
        super::project_move::land_carried_status(&mut entry.info, adopted);
        let mut pane = pane;
        // SPYC-TRAP(jar-unreached-exit): nothing else says that this jar ended.
        pane.host.watch_unreached_jar(exit_wake);
        if entry.info.far.is_none() || pane.jarred() {
            pane.carry_held_input(entry.pane.take_held_input());
        } else if let Some(said) = far::not_sent(&entry.pane, &pane) {
            self.state.flash_error(said);
        }
        let stand_in = std::mem::replace(&mut entry.pane, pane);
        stand_in.shutdown_detached(END_WAIT, A_CLOSED_TAB.into(), self.closes());
        self.runtime.autosave.jar_takes += u64::from(adopted);
        self.view.needs_full_repaint = true;
        for (note, flash) in notes.into_iter().filter(|_| ran) {
            if flash {
                if let Some(last) = last.clone() {
                    self.look_for_what_it_left(last, &tab, &note);
                }
                self.state.flash_info(note);
            } else {
                self.state.note_event(&note);
            }
        }
        if let Some(why) = unusable
            && !retake
        {
            self.tab_has_no_usable_jar(project, tab, (socket, process), &why);
        }
    }
}

/// What a test holds the start of the tab it names on, once, or the start
/// that asks the jar at the socket it names first: the start's worker runs it
/// before anything else, so a landing from an earlier start meets this one in
/// flight (#1792).
#[cfg(test)]
pub(super) static BEFORE_LAUNCH: std::sync::Mutex<Vec<(String, super::pane_tabs::Between)>> =
    std::sync::Mutex::new(Vec::new());

/// Run what a test listed for the tab `tab`, or for the jar at `socket`, once.
#[cfg(test)]
fn before_launch(tab: &str, socket: Option<&Path>) {
    let listed = {
        let mut at = BEFORE_LAUNCH
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        at.iter()
            .position(|(t, _)| t == tab || socket.is_some_and(|s| s == Path::new(t)))
            .map(|i| at.remove(i).1)
    };
    if let Some(run) = listed {
        run();
    }
}

#[cfg(not(test))]
const fn before_launch(_: &str, _: Option<&Path>) {}

/// How long `^a R` waits for a jar to say who owns it, or for one on its way
/// out to go, before it asks: a bound only, since the restart's worker asks
/// again when it gets no answer.
const ASK_OWNER: std::time::Duration = std::time::Duration::from_millis(200);

/// How long a stand-in, or a pane nothing will show, has to end.
const END_WAIT: std::time::Duration = std::time::Duration::from_millis(250);

/// A tab closed while its program started, as a wait for its end names it.
const A_CLOSED_TAB: &str = "a tab closed as it started";
/// A tab whose jar ended spyc's lease, its old connection put away.
const A_LAPSED_TAB: &str = "a tab taken back";

/// The tab in `tabs` that the start `start` of tab `tab` lands in: its
/// stand-in, never just the first of that id, or a start another tab of its id
/// comes before would be ended as a closed tab's.
fn stand_in_of<'a>(
    tabs: &'a mut crate::pane::PaneTabs,
    tab: &str,
    start: &jar::Watch,
) -> Option<&'a mut crate::pane::TabEntry> {
    (tabs.tabs_mut().iter_mut()).find(|e| e.info.id == tab && e.pane.stands_in_for(start))
}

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
    /// Note in the session's log that the active project's tab `tab`
    /// started `cmd`, once it has: a stand-in's start keeps the note until
    /// it lands having started the program ([`TabInfo::when_started`]), and
    /// a stand-in that refused started nothing. A restored tab is noted as
    /// it's taken back or started, so not here.
    ///
    /// [`TabInfo::when_started`]: crate::pane::tabs::TabInfo::when_started
    pub(super) fn note_tab_start(&mut self, tab: &str, cmd: &str, restoring: bool) {
        let tabs = self.runtime.project_mut().pane_tabs.as_mut();
        let Some(entry) = tabs.and_then(|t| t.tabs_mut().iter_mut().find(|e| e.info.id == tab))
        else {
            return;
        };
        if restoring {
            return;
        }
        if entry.pane.starting() {
            let shown =
                spyc_jar::clean::shown_name(&crate::shell::assignments::without_values(cmd));
            entry
                .info
                .when_started
                .push((format!("tab started: {shown}"), false));
        } else if entry.pane.process_id().is_some() {
            let origin = Some(self.tab_origin(tab));
            self.noting_from(origin, |app| app.state.note_tab_started(cmd, false));
        }
    }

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
        self.spawn_tab_for(cmd, cwd, slot, home, record, hint, StartEnv::Project)
    }
}

#[cfg(test)]
mod tests {
    /// #2061: a restart whose old jar has gone names it to a refusal, and to
    /// nothing else: the start has a jar of its own, which a record naming
    /// the old jar's process would call ended.
    #[test]
    fn a_start_with_its_own_jar_names_the_gone_one_only_to_a_refusal() {
        let gone = crate::pane::jar::test_dir::gone_jar();
        let taking = super::Taking::Start {
            restoring: None,
            back_only: false,
            replacing: None,
            replacing_process: Some(gone),
            own: None,
            lost: None,
            after_quit: None,
        };
        assert_eq!(
            (taking.process(), taking.last_process()),
            (None, Some(gone)),
            "(the start's record, what a refusal tells of)"
        );
    }

    /// A retake closes the tab's old connection before it asks for the lease,
    /// so the jar it asks has let that connection go or is letting it. No test
    /// can see the order from outside (the worker's request and the loop's
    /// close race), so this reads it in `retake_lapsed_tabs`. Fails closed.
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
    /// with why it starts no tab's program. The primitives: `native::spawn`,
    /// which starts a program on a PTY of spyc's, the jar's `Spawn::new`,
    /// and `CommandExt`, which gives a `Command` its `exec` and its
    /// `pre_exec`. A plain `std::process::Command` spawn
    /// (the clipboard, `open`) starts no program on a PTY and isn't counted.
    /// Read in each file's production half. Fails closed: the one function
    /// and every listed count must be found.
    #[test]
    fn one_function_starts_a_tabs_program_and_checks_first() {
        const PRIMITIVES: [&str; 3] = ["native::spawn(", "Spawn::new(", "CommandExt"];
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
                    let n = src.matches(primitive).count();
                    if n > 0 {
                        found.insert((file.clone(), primitive), n);
                    }
                }
            }
        }
        let expected: std::collections::BTreeMap<(String, &str), usize> = [
            // `start_program`'s own.
            ("pane/earlier.rs", "native::spawn(", 1),
            ("pane/earlier.rs", "Spawn::new(", 1),
            // `native::spawn`'s `pre_exec`, which only `start_program` calls.
            ("pane/pty_host/native.rs", "CommandExt", 1),
            // The `^d` session's own jar: it runs spyc, no tab's program.
            ("pane/jar/session.rs", "Spawn::new(", 1),
            // `^d` and `:upgrade` `exec` spyc itself.
            ("app/detach.rs", "CommandExt", 1),
            // The foreground `$` and `!`: a program in spyc's own terminal,
            // which spyc waits on, never a tab's; and the `pre_exec` in which
            // that program takes the terminal (#2136).
            ("app/proc.rs", "CommandExt", 3),
            // An `ssh` of spyc's own to a remote host, in a session of its own,
            // and the `pre_exec` that gives it back the signals its start held.
            ("remote/own_session.rs", "CommandExt", 2),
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
        for primitive in ["native::spawn(", "Spawn::new("] {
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
            first.starts_with("earlier.shown_ended()?;\n    forget.forget();\n"),
            "start_program looks at the tab's program, forgets it once that has ended, then \
             spawns: {body}"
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
