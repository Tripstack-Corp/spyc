//! `:detach project [name]`: a project leaves this spyc for a session of its
//! own, its tabs running on in their jars. spyc saves the project as a session
//! under a new name, synced to disk before any jar is let go, so a crash at any
//! point leaves the project's tabs running and a file that says where they are.
//! Then, as `^d` does (SPYC-TRAP `handover-ready-before-release`), it starts
//! the session's own jar with a spyc in it at once, keys dropped meanwhile;
//! only once that jar runs does it end its connection to each of the project's
//! jars as a crash would and drop the project without signalling a program.
//! That spyc restores the save made here, by its id, and takes each jar back as
//! this spyc lets it go (`detach::restore_own_session`, `pane::jar::take`), and
//! `spyc attach NAME` reaches it. It is started as a `^d`'s is
//! (`detach::handover_argv`), told this spyc's pid: a jar that still names this
//! spyc, which has ended its connection but runs on, is waited for until it
//! lets go, never taken for another spyc's and left detached (#2133). When the
//! jar doesn't start, the project stays, every jar still this spyc's, and the
//! moved session's file goes (#2037).
//!
//! What a save doesn't keep goes with the project too: its tabs' scope claims,
//! and each tab's last status report (`SavedTab::live`), since an agent
//! blocked on a prompt reports nothing until it's answered. An agent's MCP
//! proxy follows its jar to the new spyc (`JAR_PROTOCOL.md` R30a): this spyc
//! answers the moved panes' next request "not run" and closes their connections
//! (`mcp::panes_moved`), and the proxy sends that request on (#2107). It does
//! so from the moment the move starts, so no call is answered here as a moving
//! tab's own while the new session's jar starts; when that jar doesn't start,
//! it answers them again (#2037).
//!
//! `:attach project NAME` is the way back: another running session's projects
//! come into this spyc. `:attach` lists the sessions there are. This spyc asks
//! that session's spyc to let its session go (`spyc/release`), once the user
//! has agreed where a terminal has it (`take_ask`). That spyc saves its session
//! as no running spyc's, synced to disk, before it lets any jar go, answers
//! with the file, and quits without saving again or signalling a program. This
//! spyc then opens each of the file's projects beside its own, taking their
//! jars back as `spyc -r` does, with their claims and last reports, saves its
//! own session, and only then removes the other's file. A project it couldn't
//! open stays in that file for `spyc -r`. An agent's MCP proxy follows its jar
//! once the spyc it reached has gone.
//!
//! `:detach tab [N]` and `:attach tab NAME` do the same for one tab. The
//! session a tab moves into holds a copy of its project, with that tab alone
//! and its claims; the project stays here. `:attach tab NAME` brings every
//! tab of a session with one project into the project in view, its jars
//! taken back as a restore takes them, and that session ends as it does for
//! `:attach project`.

mod moved_tab;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::landing::{Landing, spawn_worker};

mod moved_start;
mod take_ask;
use super::detach::{Unjarred, not_in_its_conversation, unread_tab};
use super::message::Wake;
use super::state::ProjectId;
use super::{App, Effect};
use crate::handover_fault::{self, Point};
use crate::pane::jar::attach::who_has;
use crate::pane::{AgentActivity, ReportedStatus, TabInfo};
use crate::state::handover_lock;
use crate::state::scope_registry::ScopeClaim;
use crate::state::sessions::{AgentKind, Held, MANIFEST_VERSION, Manifest, SavedLive};
pub(super) use moved_start::{MovedStart, MovedWait, Moving};

/// `:detach`, `:detach project [name]` and `:detach tab [N]`.
pub(super) fn cmd_detach(app: &mut App, args: &str) -> Vec<Effect> {
    if app.runtime.handover_state.held() {
        app.state
            .flash_info("detach: the session's own jar is starting");
        return Vec::new();
    }
    match super::command_table::split_name_args(args.trim()) {
        ("", _) => app.detach(),
        ("project", name) => app.detach_project(name),
        ("tab", n) => app.detach_tab(n),
        _ => app.state.flash_error(format!(
            "detach {}: `:detach`, `:detach project [name]` or `:detach tab [N]`",
            crate::shell::assignments::without_values(args.trim())
        )),
    }
    Vec::new()
}

impl App {
    /// `:detach project [name]`: the project in view, or the open one named.
    pub(super) fn detach_project(&mut self, named: &str) {
        let _step = crate::handover_fault::step();
        let Some(id) = self.project_to_move(named) else {
            return;
        };
        let label = self.state.label_of(id).unwrap_or_default();
        if let Some(what) = self.what_cant_move(id) {
            self.state
                .flash_error(format!("can't detach {label}: {what}"));
            return;
        }
        let name = match unused_session_name(self.runtime.sessions_dir.as_deref()) {
            Ok(name) => name,
            Err(e) => {
                self.state
                    .flash_error(format!("can't detach {label}: {e:#}"));
                return;
            }
        };
        let manifest = self.moved_manifest(id, &name);
        self.hold_handover(manifest.id);
        // SPYC-TRAP(move-saved-before-release): the session is on disk before
        // any jar is let go; a spyc that dies in between strands nothing.
        if let Err(e) = crate::state::sessions::save_session_durably(&manifest) {
            self.let_go_handover();
            self.state.flash_error(format!(
                "detach {label}: it wasn't saved, so it stays: {e:#}"
            ));
            return;
        }
        handover_fault::reached(Point::MoveSaved);
        let cwd = manifest
            .projects
            .first()
            .map_or_default(|p| p.anchor().to_path_buf());
        self.state
            .note_event(&format!("detaching project {label} into session {name}"));
        self.start_moved_session(Moving::Project(id), label, name, manifest.id, cwd);
    }

    /// The project `named` names, the one in view for none, unless it is the
    /// only one open; flashed when there's none to move.
    fn project_to_move(&mut self, named: &str) -> Option<ProjectId> {
        let id = if named.is_empty() {
            Some(self.state.active)
        } else {
            self.state
                .open_projects()
                .find(|p| p.label() == named)
                .map(|p| p.id)
        };
        let Some(id) = id else {
            let shown = crate::shell::assignments::without_values(named);
            self.state
                .flash_error(format!("detach project: no open project is named {shown}"));
            return None;
        };
        if self.state.open_projects().nth(1).is_none() {
            self.state.flash_error(
                "detach project: it's the only project open, and ^d detaches all of spyc",
            );
            return None;
        }
        Some(id)
    }

    /// What in project `id` would end, or not come along, if it moved: an
    /// editor, a tab that runs outside a jar, or may, or hasn't started yet here, one
    /// not back in its conversation, or what a tab's program hasn't read.
    pub(super) fn what_cant_move(&mut self, id: ProjectId) -> Option<String> {
        self.in_project(id, |app| {
            if let Some(open) = app.open_in_front_of(id) {
                return Some(open);
            }
            let tabs = app.runtime.project_mut().pane_tabs.as_mut()?.tabs_mut();
            if let Some(e) = tabs
                .iter()
                .find(|e| e.pane.starting() && !e.waits_for_its_host())
            {
                return Some(format!(
                    "the tab {} is still starting",
                    e.info.shown_label()
                ));
            }
            Unjarred::tab_in(tabs)
                .map(|what| what.said(" and would end", ""))
                .or_else(|| not_in_its_conversation(tabs.iter()))
                .or_else(|| unread_tab(tabs))
        })
    }

    /// Project `id` as a session of its own named `name`: as a save writes it,
    /// with its tabs' scope claims and last status reports, and no running
    /// spyc's, so the spyc its jar starts restores it whole.
    pub(super) fn moved_manifest(&mut self, id: ProjectId, name: &str) -> Manifest {
        let project = self.closed_snapshot(id).project;
        let owners: HashSet<String> = self.in_project(id, |app| {
            let tabs = app.runtime.project().pane_tabs.as_ref();
            tabs.map_or(&[][..], |t| t.tabs())
                .iter()
                .map(|e| e.info.claim_owner.clone())
                .collect()
        });
        self.session_of(project, &owners, name)
    }

    /// `project` as a session of its own named `name`, no running spyc's,
    /// with the scope claims `owners` hold and its tabs' last reports.
    pub(super) fn session_of(
        &self,
        project: crate::state::sessions::SavedProject,
        owners: &HashSet<String>,
        name: &str,
    ) -> Manifest {
        let mut manifest = Manifest {
            version: MANIFEST_VERSION,
            id: crate::state::sessions::new_id(),
            epoch_secs: crate::sysinfo::epoch_secs(),
            saved_at: crate::sysinfo::format_now(),
            name: name.to_string(),
            pid: None,
            process_started: None,
            process_exact: crate::state::sessions::ProcessExact::default(),
            process_table: crate::proc_group::table::here(),
            active_project: Some(project.id),
            scope_claims: self
                .state
                .scope_registry
                .iter()
                .filter(|c| !c.owner.is_empty() && owners.contains(&c.owner))
                .cloned()
                .collect(),
            projects: vec![project],
            closed_projects: Vec::new(),
            tasks: Vec::new(),
        };
        self.carry_live(&mut manifest);
        manifest
    }

    /// Give each tab `manifest` saves the status its agent last reported here.
    pub(super) fn carry_live(&self, manifest: &mut Manifest) {
        let now = Instant::now();
        let live: HashMap<String, SavedLive> = self
            .runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter_map(|e| Some((e.info.id.clone(), saved_live(&e.info, now)?)))
            .collect();
        for tab in manifest.projects.iter_mut().flat_map(|p| &mut p.tabs) {
            tab.live = live.get(&tab.pane_id).cloned();
        }
    }

    /// Let project `id` go, its programs running on: end the connection to
    /// each of its jars, close its agents' MCP connections as they next speak,
    /// and drop it, its claims gone with it, and save this session without it.
    pub(super) fn let_project_go(&mut self, id: ProjectId, name: &str) {
        let _step = crate::handover_fault::step();
        if id == self.state.active
            && let Some(to) = self.landing_after(id)
        {
            self.switch_project(to);
        }
        let panes: Vec<String> = self.in_project(id, |app| {
            let tabs = app.runtime.project().pane_tabs.as_ref();
            tabs.map_or(&[][..], |t| t.tabs())
                .iter()
                .map(|e| {
                    if e.lets_far_go() {
                        handover_fault::reached(Point::MoveReleased);
                    }
                    e.pane.host.sever_jar();
                    handover_fault::reached(Point::MoveReleased);
                    e.info.id.clone()
                })
                .collect()
        });
        crate::mcp::panes_moved(panes);
        // Severed first, so what dropping a tab sends its jar goes nowhere.
        self.forget_project(id, &format!("this agent's project moved to session {name}"));
        self.autosave_now();
        crate::pause::at("move.resaved");
        handover_fault::reached(Point::MoveResaved);
    }
}

/// `:attach`, `:attach project NAME` and `:attach tab NAME`.
pub(super) fn cmd_attach(app: &mut App, args: &str) -> Vec<Effect> {
    if app.runtime.handover_state.held() {
        app.state
            .flash_info("attach: the session's own jar is starting");
        return Vec::new();
    }
    match super::command_table::split_name_args(args.trim()) {
        ("", _) => app.list_sessions(),
        ("project", name) if !name.is_empty() => app.attach_project(name),
        ("tab", name) if !name.is_empty() => app.attach_tab(name),
        _ => app.state.flash_error(format!(
            "attach {}: `:attach`, `:attach project NAME` or `:attach tab NAME`",
            crate::shell::assignments::without_values(args.trim())
        )),
    }
    Vec::new()
}

/// What `:attach` takes from the session it names.
#[derive(Clone, Copy)]
enum Taking {
    /// Its projects, opened beside this spyc's.
    Projects,
    /// Its tabs, into the project in view.
    Tabs,
}

impl Taking {
    const fn word(self) -> &'static str {
        match self {
            Self::Projects => "project",
            Self::Tabs => "tab",
        }
    }
}

/// What came of asking another session's spyc to let its session go, or why
/// nothing did.
pub(super) struct Released {
    name: String,
    taking: Taking,
    session: Result<Outcome, String>,
}

/// What came of looking at another session, to take it.
enum Outcome {
    /// Its spyc let it go: the file it saved, and that session's handover lock.
    LetGo(u64, Option<handover_lock::Taking>),
    /// Its spyc wasn't asked: the user is, first.
    Asks(take_ask::Question),
}

/// What sessions' spycs, asked to let them go, answered ([`Released`]).
#[derive(Default)]
pub(super) struct Releases {
    landing: Landing<Released>,
    /// The sessions so asked, by name, until their answers are taken in, or
    /// the user leaves one where it is.
    asked: Vec<String>,
    /// Those the user is asked about first, the one in question at the front.
    questions: VecDeque<take_ask::Asked>,
}

impl Releases {
    /// Session `name` is asked for no more.
    fn answered(&mut self, name: &str) {
        self.asked.retain(|asked| asked != name);
    }
}

impl App {
    /// The sessions running in the directory spyc runs with
    /// (`Runtime::sessions_dir`); none in the test harness, which has none, so
    /// a test never reads the user's own (#1567).
    fn running_sessions(&self) -> Vec<crate::pane::jar::attach::Running> {
        self.runtime
            .sessions_dir
            .as_deref()
            .map_or_default(crate::pane::jar::attach::running)
    }

    /// The name of another session that runs and whose last save has a tab that
    /// `holds` says is the one sought.
    pub(super) fn running_session_with(
        &self,
        holds: &dyn Fn(&crate::state::sessions::SavedTab) -> bool,
    ) -> Option<String> {
        let running = self.running_sessions();
        let saved = crate::state::sessions::load_manifests();
        let has = |name: &str| {
            let last = saved.iter().filter(|m| m.name == name);
            (last.max_by_key(|m| m.epoch_secs))
                .is_some_and(|m| m.projects.iter().flat_map(|p| &p.tabs).any(holds))
        };
        (running.into_iter())
            .find(|r| has(&r.name) && !self.is_this_session(r))
            .map(|r| r.name)
    }

    /// `:attach`: the other sessions running, each with its projects.
    fn list_sessions(&mut self) {
        let others: Vec<_> = self
            .running_sessions()
            .into_iter()
            .filter(|r| !self.is_this_session(r))
            .collect();
        if others.is_empty() {
            self.state.flash_info("attach: no other session runs");
            return;
        }
        let saved = crate::state::sessions::load_manifests();
        let mut lines: Vec<String> = others
            .iter()
            .map(|r| {
                let projects = saved
                    .iter()
                    .filter(|m| [&r.name, &r.address].contains(&&m.name))
                    .max_by_key(|m| m.epoch_secs)
                    .map_or_else(
                        || "(not saved yet)".to_string(),
                        |m| crate::state::sessions::project_list_label(&m.projects),
                    );
                // As the question before it is taken has it (`take_ask`).
                let terminal = match who_has::terminal(&r.socket) {
                    who_has::Terminal::Gone => "detached",
                    who_has::Terminal::Client(_) | who_has::Terminal::Unnamed => "attached",
                    who_has::Terminal::Untold => "can't tell",
                };
                format!("{:<24} {terminal:<10} {projects}", r.name)
            })
            .collect();
        lines.push(String::new());
        lines.push("`:attach project NAME` brings a session's projects into this spyc".into());
        lines.push("`:attach tab NAME` brings its tabs into the project in view".into());
        self.view.project_mut().pager =
            Some(crate::ui::pager::PagerView::new_plain("sessions", lines));
    }

    /// `:attach project NAME`: ask session `name`'s spyc to let its session
    /// go, for its projects to open here.
    fn attach_project(&mut self, name: &str) {
        let Some((name, socket)) = self.session_to_take(name, Taking::Projects) else {
            return;
        };
        if !self.refused_as_open_here(&name) {
            self.ask_release(&name, socket, Taking::Projects);
        }
    }

    /// Whether session `name`'s projects can't come here, one being open here
    /// too; flashed when so.
    fn refused_as_open_here(&mut self, name: &str) -> bool {
        let Some(open) = self.open_here_too(name) else {
            return false;
        };
        self.state.flash_error(format!(
            "attach project: {name}'s project {open} is open here too; \
             `:attach tab {name}` brings its tabs into the project in view"
        ));
        true
    }

    /// `:attach tab NAME`: ask session `name`'s spyc to let its session go,
    /// for its tabs to join the project in view. A session with more than one
    /// project is refused: `:attach project` takes those.
    pub(super) fn attach_tab(&mut self, name: &str) {
        let Some((name, socket)) = self.session_to_take(name, Taking::Tabs) else {
            return;
        };
        let name = name.as_str();
        let projects = crate::state::sessions::load_manifests()
            .into_iter()
            .filter(|m| m.name == name)
            .max_by_key(|m| m.epoch_secs)
            .map(|m| m.projects.len());
        match projects {
            Some(1) => self.ask_release(name, socket, Taking::Tabs),
            None => self.state.flash_error(format!(
                "attach tab: {name} hasn't saved its session yet; try again in a moment"
            )),
            Some(n) => self.state.flash_error(format!(
                "attach tab: {name} holds {n} projects; `:attach project {name}` brings them"
            )),
        }
    }

    /// The name session `name` goes by and its jar's socket, when it's
    /// another session that runs, found by that name or its address; flashed
    /// when it isn't.
    fn session_to_take(&mut self, name: &str, taking: Taking) -> Option<(String, PathBuf)> {
        let word = taking.word();
        let session = self
            .running_sessions()
            .into_iter()
            .find(|r| r.name == name || r.address == name);
        // A running session that answers to the name is this one only when
        // it is: a plain spyc going by the name of a session another spyc
        // bound first takes it for that session (#1742).
        let own = session.as_ref().map_or_else(
            || self.state.session_name.as_deref() == Some(name),
            |r| self.is_this_session(r),
        );
        if own {
            self.state
                .flash_error(format!("attach {word}: {name} is this session"));
            return None;
        }
        if session.is_none() {
            let shown = crate::shell::assignments::without_values(name);
            self.state.flash_error(format!(
                "attach {word}: no session named {shown} runs; `:attach` lists them"
            ));
        }
        session.map(|s| (s.name, s.socket))
    }

    /// Whether `running` is this spyc's session: its own jar's, else one whose
    /// jar runs this spyc as its program. A name says nothing: a plain spyc
    /// can go by the name of one another spyc bound (#1742).
    fn is_this_session(&self, running: &crate::pane::jar::attach::Running) -> bool {
        match &self.runtime.own_jar {
            Some(jar) => running.address == jar.address(),
            None => crate::pane::jar::place::describe(&running.socket).is_ok_and(|fields| {
                fields
                    .iter()
                    .any(|(k, v)| k == "program_pid" && v.parse() == Ok(std::process::id()))
            }),
        }
    }

    /// Ask session `name`'s spyc to let its session go for this one to take, the
    /// user first where a terminal has it: once, as this spyc's own request
    /// holds the session's handover lock, and a second would be told another
    /// spyc is taking it.
    fn ask_release(&mut self, name: &str, socket: PathBuf, taking: Taking) {
        let word = taking.word();
        let asked = &mut self.runtime.attach_releases.asked;
        if asked.iter().any(|asked| asked == name) {
            self.state
                .flash_info(format!("attach {word}: {name} is already on its way here"));
            return;
        }
        asked.push(name.to_string());
        self.state
            .note_event(&format!("attaching {name}'s {word}s"));
        self.send_release(name, socket, taking, None);
    }

    /// Look at the session `name`, on a worker, and ask its spyc to let it go
    /// ([`release`]). `agreed` is what the user said yes to, if asked.
    fn send_release(
        &self,
        name: &str,
        socket: PathBuf,
        taking: Taking,
        agreed: Option<take_ask::Seen>,
    ) {
        let results = self
            .runtime
            .attach_releases
            .landing
            .sender_waking(self.loop_waker(Wake::PaneStart));
        let (for_work, named) = (name.to_string(), name.to_string());
        let saved = crate::state::sessions::sessions_dir();
        spawn_worker(
            results,
            crate::state::on_this_root(move || Released {
                name: for_work,
                taking,
                session: release(socket, saved.as_deref(), agreed.as_ref()),
            }),
            move |why| Released {
                name: named,
                taking,
                session: Err(why),
            },
        );
    }

    /// A project session `name` last saved that is open here as well, which
    /// two spycs can't both have: its label.
    fn open_here_too(&self, name: &str) -> Option<String> {
        let saved = crate::state::sessions::load_manifests()
            .into_iter()
            .filter(|m| m.name == name)
            .max_by_key(|m| m.epoch_secs)?;
        saved
            .projects
            .iter()
            .find(|p| self.project_at_saved(p).is_some())
            .map(|p| p.label.clone())
    }

    /// What the asked spycs let go. Whether there is anything to draw.
    pub(crate) fn apply_attach_releases(&mut self) -> bool {
        // Taken in, a session would be saved here as this spyc's: while `^d`'s
        // jar starts it waits, and one let go after stays saved for `spyc -r`.
        if self.session_out_of_hand() {
            return false;
        }
        let landed = self.runtime.attach_releases.landing.drain();
        let drawn = !landed.is_empty();
        for Released {
            name,
            taking,
            session,
        } in landed
        {
            let releases = &mut self.runtime.attach_releases;
            let session = match session {
                Ok(Outcome::Asks(question)) => {
                    releases.questions.push_back(take_ask::Asked {
                        name,
                        taking,
                        question,
                    });
                    continue;
                }
                Ok(Outcome::LetGo(id, held)) => Ok((id, held)),
                Err(why) => Err(why),
            };
            releases.answered(&name);
            // Held until its jars are taken and its file is gone (#2102).
            let (manifest, _held) = match session {
                Ok((id, held)) => {
                    let saved = crate::state::sessions::load_manifests()
                        .into_iter()
                        .find(|m| m.id == id)
                        .ok_or_else(|| format!("the session it saved ({id}) isn't there"));
                    (saved, held)
                }
                Err(why) => (Err(why), None),
            };
            match (manifest, taking) {
                // Let go with a second project its last save didn't name yet, its
                // tabs aren't one project's to join the one in view.
                (Ok(manifest), Taking::Tabs) if manifest.projects.len() < 2 => {
                    self.take_tabs(&name, &manifest);
                }
                (Ok(manifest), _) => self.take_session(&name, &manifest),
                (Err(why), _) => self
                    .state
                    .flash_error(format!("attach {} {name}: {why}", taking.word())),
            }
        }
        drawn
    }

    /// Open each of `manifest`'s projects beside this spyc's, their jars taken
    /// back, with their claims and tasks; save this session, then remove that
    /// one's file, unless a project of it couldn't open.
    pub(super) fn take_session(&mut self, name: &str, manifest: &Manifest) {
        let _step = crate::handover_fault::step();
        let held = Held::by_running(&crate::state::sessions::load_manifests());
        // A tab that moved away from this spyc and comes back is answered here.
        let panes: Vec<String> = manifest
            .projects
            .iter()
            .flat_map(|p| &p.tabs)
            .map(|t| t.pane_id.clone())
            .collect();
        crate::mcp::panes_returned(&panes);
        let (mut opened, mut stayed) = (Vec::new(), Vec::new());
        for saved in &manifest.projects {
            match self.restore_handed_over(saved, &held) {
                Some(project) => opened.push((project.id, saved.label.clone())),
                None => stayed.push(saved.label.clone()),
            }
        }
        self.take_claims(&manifest.scope_claims);
        self.restore_tasks(&manifest.tasks);
        self.record_open_roots();
        if let Some((first, _)) = opened.first() {
            self.switch_project(*first);
        }
        // SPYC-TRAP(move-saved-before-release): this session holds the
        // projects on disk before the file that held them goes.
        let mut own = self.build_manifest();
        self.carry_live(&mut own);
        let kept = crate::state::sessions::save_session_durably(&own);
        if kept.is_ok() {
            self.note_session_saved();
            handover_fault::reached(Point::TakeSaved);
        }
        if kept.is_ok()
            && stayed.is_empty()
            && let Err(e) = crate::state::sessions::remove_session(manifest.id)
        {
            crate::spyc_debug!("attach: {name}'s file stays: {e:#}");
        }
        handover_fault::reached(Point::TakeRemoved);
        let labels: Vec<&str> = opened.iter().map(|(_, l)| l.as_str()).collect();
        if stayed.is_empty() {
            let line = format!("attached {name}'s projects: {}", labels.join(", "));
            let line = self.with_fresh_starts(line);
            self.state.flash_info(line);
        } else {
            let line = self.with_fresh_starts(format!(
                "attached {name}'s projects but {}, which stayed in its saved session: \
                 `spyc -r` takes them back",
                stayed.join(", ")
            ));
            self.state.flash_error(line);
        }
    }

    /// Bring `manifest`'s tabs into the project in view, their jars taken
    /// back, with their claims and tasks; save this session, then remove that
    /// one's file. A tab that can't open stays saved, unopened, in this
    /// project, as a restore keeps one.
    pub(super) fn take_tabs(&mut self, name: &str, manifest: &Manifest) {
        let _step = crate::handover_fault::step();
        let held = Held::by_running(&crate::state::sessions::load_manifests());
        // A tab that moved away from this spyc and comes back is answered here.
        let panes: Vec<String> = manifest
            .projects
            .iter()
            .flat_map(|p| &p.tabs)
            .map(|t| t.pane_id.clone())
            .collect();
        crate::mcp::panes_returned(&panes);
        let (mut opened, mut unopened) = (Vec::new(), Vec::new());
        for saved in &manifest.projects {
            let (o, u) = self.restore_tabs_here(saved, &held);
            opened.extend(o);
            unopened.extend(u);
        }
        self.take_claims(&manifest.scope_claims);
        self.restore_tasks(&manifest.tasks);
        // What it takes was another session's, its file gone after this.
        self.state.keeps_session = true;
        // SPYC-TRAP(move-saved-before-release): this session holds the tabs,
        // or keeps them unopened, on disk before the file that held them goes.
        let mut own = self.build_manifest();
        self.carry_live(&mut own);
        if crate::state::sessions::save_session_durably(&own).is_ok() {
            self.note_session_saved();
            handover_fault::reached(Point::TakeTabsSaved);
            if let Err(e) = crate::state::sessions::remove_session(manifest.id) {
                crate::spyc_debug!("attach: {name}'s file stays: {e:#}");
            }
        }
        handover_fault::reached(Point::TakeTabsRemoved);
        if unopened.is_empty() {
            let line = format!("attached {name}'s tabs: {}", opened.join(", "));
            let line = self.with_fresh_starts(line);
            self.state.flash_info(line);
        } else {
            let line = self.with_fresh_starts(format!(
                "attached {name}'s tabs but {}, kept unopened in this project",
                unopened.join(", ")
            ));
            self.state.flash_error(line);
        }
    }

    /// Take `claims` into this spyc's registry, each keeping its id unless a
    /// claim here has it.
    fn take_claims(&mut self, claims: &[ScopeClaim]) {
        for claim in claims {
            let mut claim = claim.clone();
            let registry = &self.state.scope_registry;
            if registry.iter().any(|c| c.id == claim.id) {
                claim.id = registry.iter().map(|c| c.id).max().unwrap_or(0) + 1;
            }
            self.state.scope_registry.push(claim);
        }
    }

    /// `spyc/release`, from `:attach project` in another spyc: save the
    /// session as no running spyc's, synced, answer, and quit without saving
    /// again or signalling a program, letting every jar go on the way out
    /// (`let_released_jars_go`) once `answer` says the answer was written:
    /// sending a jar its queue can take the asker's whole wait. Refused while
    /// something would end with this spyc.
    pub(super) fn release_session(
        &mut self,
        mut answer: crate::mcp_cmd::ReleaseAnswer,
    ) -> crate::mcp_cmd::McpResponse {
        let _step = crate::handover_fault::step();
        use crate::mcp_cmd::McpResponse;
        // Taken up after the socket thread stopped waiting: no answer can
        // reach the spyc that asked, so nothing is saved or let go.
        if let Some(why) = answer.gave_up() {
            self.say_release_unconfirmed(&why, "");
            return McpResponse::Error {
                message: format!("the spyc that asked has stopped waiting ({why}), so it stays"),
            };
        }
        if let Some(what) = self.what_cant_be_released() {
            return McpResponse::Error {
                message: format!("{what}, so it stays"),
            };
        }
        // SPYC-TRAP(move-saved-before-release): saved, synced, before any jar
        // is let go; `release_jars` takes the `SavedReleased` this returns.
        let saved = match self.save_released(Point::ReleaseSaved) {
            Ok(saved) => saved,
            Err(e) => {
                return McpResponse::Error {
                    message: format!("its session wasn't saved, so it stays: {e:#}"),
                };
            }
        };
        self.runtime.released = true;
        let id = saved.id();
        self.runtime.release_on_quit = Some((saved, answer));
        self.state
            .note_event("released: another spyc takes this session's projects");
        self.state.should_quit = true;
        McpResponse::Ok {
            message: serde_json::json!({ "session": id }).to_string(),
        }
    }

    /// What would end, or not come along, if this spyc let its session go.
    fn what_cant_be_released(&mut self) -> Option<String> {
        if let Some(open) = self.open_in_front() {
            return Some(open);
        }
        if let Some(what) = self.unjarred() {
            return Some(what.said(" and would end", ""));
        }
        // Collected first: each look goes into its project, which needs `self`.
        let ids: Vec<ProjectId> = self.state.open_projects().map(|p| p.id).collect();
        for id in ids {
            if let Some(what) = self.what_cant_move(id) {
                return Some(what);
            }
        }
        // No one need be at this spyc's terminal to answer a question.
        (self.closed_start_goes())
            .or_else(|| self.unwritten_archives())
            .or_else(|| self.work_cut_short())
            .or_else(|| self.unread_in_jars())
    }
}

/// Ask the spyc session jar `socket` runs to let its session go: the file it
/// saved, in `saved`, and that session's handover lock. One a terminal has, or
/// may have, is the user's to say first ([`take_ask`]): with nothing `agreed`,
/// it comes back as the question, and one that has changed since they agreed is
/// left where it is.
///
/// The lock is held from before the ask (#2102): once it has answered, that
/// spyc lets its jars go and quits, and only the lock then says to a
/// `spyc -r` that the session is this spyc's to take. A session it hadn't
/// saved yet is locked as soon as its answer names it.
fn release(
    socket: PathBuf,
    saved: Option<&std::path::Path>,
    agreed: Option<&take_ask::Seen>,
) -> Result<Outcome, String> {
    if agreed.is_some() && who_has::unanswered(&socket) {
        return Err(take_ask::GONE.into());
    }
    let pid = crate::pane::jar::shutdown::program_pid(&socket)
        .and_then(|p| u32::try_from(p).ok())
        .ok_or_else(|| match agreed {
            Some(_) => take_ask::stays("its jar stopped naming its spyc"),
            None => "its jar names no spyc".into(),
        })?;
    let token =
        crate::pane::jar::session::token_of(&socket).ok_or("no token is kept for it here")?;
    let its_own = saved.and_then(|dir| {
        crate::state::sessions::load_manifests_in(dir)
            .into_iter()
            .find(|m| m.pid == Some(pid))
    });
    let held = (its_own.as_ref()).map_or(Ok(None), |m| hold_handover_of(saved, m.id))?;
    // The last thing before its spyc is asked: a terminal can attach meanwhile.
    let seen = take_ask::Seen::at(&socket, pid, its_own.as_ref(), agreed.is_some());
    match agreed {
        None if !seen.is_free() => {
            return Ok(Outcome::Asks(take_ask::Question { socket, seen }));
        }
        Some(agreed) if let Some(what) = agreed.changed(&seen) => {
            return Err(take_ask::stays(what));
        }
        _ => {}
    }
    // Its jars may still name it a moment after it answers: they are waited
    // for, not taken for another spyc's (#1549).
    crate::pane::jar::took_over_from(pid);
    let id = crate::mcp::ask_release(pid, &token).map_err(|e| format!("{e:#}"))?;
    let held = match held.filter(|held| held.id() == id) {
        None => hold_handover_of(saved, id)?,
        held => held,
    };
    Ok(Outcome::LetGo(id, held))
}

/// The handover lock of the session saved under `id` in `saved`, or why
/// not: another spyc is taking it. A lock that can't be made leaves the
/// session taken without one, as `:detach`'s `hold_handover` does.
fn hold_handover_of(
    saved: Option<&std::path::Path>,
    id: u64,
) -> Result<Option<handover_lock::Taking>, String> {
    let Some(dir) = saved else {
        return Ok(None);
    };
    match handover_lock::Taking::hold(dir, id) {
        Ok(None) => Err("another spyc is taking it".into()),
        Ok(held) => Ok(held),
        Err(e) => {
            crate::spyc_debug!("attach: no handover lock for {id}: {e:#}");
            Ok(None)
        }
    }
}

/// A session name no running session in `sessions` and no saved one has,
/// whose jar's socket there can be bound; an error when none can. `sessions`
/// is the directory spyc runs with (`Runtime::sessions_dir`), never one read
/// from the environment here: the test harness has none, and checks saved
/// sessions alone (#1567).
fn unused_session_name(sessions: Option<&std::path::Path>) -> anyhow::Result<String> {
    let name = unused_name(sessions);
    if let Some(sessions) = sessions {
        crate::pane::jar::session::socket_in(sessions, &name)?;
    }
    Ok(name)
}

/// A session name no running session in `sessions` and no saved one has, nor one
/// whose jar holds the name yet, only its spyc's exit left in it.
fn unused_name(sessions: Option<&std::path::Path>) -> String {
    let saved: HashSet<String> = crate::state::sessions::load_manifests()
        .into_iter()
        .map(|m| m.name)
        .collect();
    let held = |name: &str| {
        sessions.is_some_and(|s| crate::pane::jar::attach::named_elsewhere(s, name, None))
    };
    (0..64)
        .map(|_| crate::state::session_names::generate())
        .find(|n| !saved.contains(n) && !held(n))
        .unwrap_or_else(|| {
            format!(
                "{}_{}",
                crate::state::session_names::generate(),
                crate::sysinfo::epoch_secs()
            )
        })
}

/// The status `info`'s agent last reported, as a moved project carries it.
fn saved_live(info: &TabInfo, now: Instant) -> Option<SavedLive> {
    let live = info.reported.as_ref()?;
    Some(SavedLive {
        status: live.status.name().to_string(),
        note: live.note.clone(),
        blocked_on: live.blocked_on.clone(),
        left_ms: u64::try_from(live.expiry.saturating_duration_since(now).as_millis())
            .unwrap_or(u64::MAX),
    })
}

/// A tab of a moved project, landed: one taken back from its jar takes the
/// status its agent last reported in the spyc it came from; one started again
/// drops it.
pub(super) fn land_carried_status(info: &mut TabInfo, adopted: bool) {
    let Some(live) = info.carried_live.take().filter(|_| adopted) else {
        return;
    };
    // A state a later spyc knows and this one doesn't lands as working, as a
    // report of it would (#1449).
    let Some(status) =
        crate::mcp_cmd::applied_status(&live.status).and_then(AgentActivity::reportable)
    else {
        return;
    };
    let now = Instant::now();
    let mut report = ReportedStatus::new(status, now, now + Duration::from_millis(live.left_ms));
    report.note = live.note;
    report.blocked_on = live.blocked_on;
    info.last_reported = Some(report.clone());
    info.reported = Some(report);
    info.activity = status;
}

/// A restored tab, landed: one taken back from its jar is still in the
/// conversation its save names, so a save taken before its agent reports
/// again names it too (#2680). What its command pinned stays; its agent's
/// next report corrects either. One started again drops it.
pub(super) fn land_carried_session(info: &mut TabInfo, adopted: bool) {
    let Some(session) = info.carried_session.take().filter(|_| adopted) else {
        return;
    };
    let pin = match info.agent().kind() {
        AgentKind::Codex => &mut info.codex_session_id,
        AgentKind::Claude | AgentKind::Agy => &mut info.live_session_id,
        _ => return,
    };
    pin.get_or_insert(session);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1742, with #2037's held keys: a detached session's jar that hasn't
    /// answered is said so, with how to stop waiting; `^d`, typed while keys
    /// are held, stops it, its worker ends that jar by its pid, and the detach
    /// says it stopped. A `^d` before that note is dropped like any key. The
    /// jar here is held at `lock-taken`, so it never answers, and writes its
    /// pid only after that note shows, as a jar slow to start on a loaded
    /// machine does (#2322).
    #[test]
    fn a_detached_sessions_jar_that_hasnt_answered_is_stopped_by_ctrl_d() {
        let tmp = tempfile::Builder::new()
            .prefix("ms")
            .tempdir_in("/tmp")
            .unwrap();
        let dir = tmp.path();
        crate::state::with_state_root(&dir.join("state"), || {
            let mut app = App::test_app(dir.to_path_buf());
            app.runtime.jar_place = Some(held_jar_place(dir, true));
            let moving = Moving::Tab {
                project: app.state.active,
                pane_id: "MOVED_PANE".into(),
                owner: String::new(),
            };
            app.start_moved_session(
                moving,
                "ANISE".into(),
                "MOVE_NAME".into(),
                0,
                dir.to_path_buf(),
            );
            ctrl_d(&mut app);
            let shown = shown_once(&mut app, &["hasn't answered", "didn't start", "runs on as"]);
            assert!(
                shown.contains("MOVE_NAME's jar hasn't answered")
                    && shown.contains("^d stops waiting"),
                "the status line didn't say how to stop waiting, or the ^d before it stopped it: \
                 {shown:?}"
            );
            let_the_pid_be_written(dir);
            let jar = crate::pane::jar::test_dir::written_pid(dir);
            ctrl_d(&mut app);
            let shown = shown_once(&mut app, &["didn't start", "runs on as"]);
            assert!(
                shown.contains("stopped waiting for MOVE_NAME's jar"),
                "the detach didn't say it stopped waiting: {shown:?}"
            );
            assert!(
                !crate::proc_group::alive(jar),
                "the detached session's jar {jar} runs on after the stop"
            );
        });
    }

    /// A session whose spyc has quit holds its name for as long as its jar keeps
    /// that exit: a detached project is given another, or its session couldn't
    /// start.
    #[test]
    fn a_name_an_ended_sessions_jar_holds_isnt_given_to_a_detached_project() {
        let dir = crate::pane::jar::test_dir::TestDir::new("jen");
        let place = crate::pane::jar::Place {
            binary: crate::pane::jar::test_dir::built_jar(),
            dirs: vec![dir.path().join("spyc"), dir.path().join("spyc/jars")],
            tokens: dir.path().join("tokens"),
            hold: Duration::from_secs(1),
            repaint_hold: Duration::from_secs(1),
        };
        let argv = vec!["true".into()];
        let started =
            crate::pane::jar::session::start(Some(place), "ENDED_NAME", argv, dir.path(), (24, 80));
        let socket = started.expect("a session's jar");
        crate::patience::until("its spyc to end", Duration::from_millis(20), || {
            spyc_jar::client::describe(&socket)
                .is_ok_and(|said| said.iter().any(|(k, _)| k == "exit"))
        });
        let sessions = socket.parent().unwrap();
        assert!(
            crate::pane::jar::attach::running(sessions).is_empty(),
            "premise: no session runs"
        );
        let name = crate::state::with_state_root(&dir.path().join("state"), || {
            crate::state::session_names::FORCED.with(|f| {
                (f.borrow_mut()).extend(["ENDED_NAME", "FREE_NAME"].map(String::from));
            });
            let name = unused_session_name(Some(sessions)).expect("a name");
            crate::state::session_names::FORCED.with(|f| f.borrow_mut().clear());
            name
        });
        assert_eq!(name, "FREE_NAME");
    }

    /// A place for jars in `dir` whose jar stops at its `lock-taken` pause
    /// point, its lock taken and its socket unbound, until a test opens and
    /// closes the FIFO there, which none here does: it never answers. Its
    /// pid goes to `dir/jar-pid`; with `pid_gated`, only once
    /// [`let_the_pid_be_written`] opens the FIFO `dir/pid-go`.
    fn held_jar_place(dir: &std::path::Path, pid_gated: bool) -> crate::pane::jar::Place {
        use crate::fork_lock::Fork as _;
        let fifos: &[&str] = if pid_gated {
            &["lock-taken", "pid-go"]
        } else {
            &["lock-taken"]
        };
        for fifo in fifos {
            assert!(
                std::process::Command::new("mkfifo")
                    .arg(dir.join(fifo))
                    .fork_status()
                    .unwrap()
                    .success()
            );
        }
        let gate = if pid_gated {
            format!(": < '{}/pid-go'\n", dir.display())
        } else {
            String::new()
        };
        let held = dir.join("held-jar");
        crate::fork_lock::write_program(
            &held,
            format!(
                "#!/bin/sh\n{gate}echo $$ > '{d}/jar-pid'\nSPYC_JAR_PAUSE=lock-taken SPYC_JAR_PAUSE_DIR='{d}' exec '{jar}' \"$@\"\n",
                d = dir.display(),
                jar = crate::pane::jar::test_dir::built_jar().display()
            ),
        )
        .unwrap();
        crate::pane::jar::Place {
            binary: held,
            dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
            tokens: dir.join("tokens"),
            hold: Duration::from_secs(1),
            repaint_hold: Duration::from_secs(1),
        }
    }

    /// Let a `pid_gated` held jar in `dir` go on to write its pid: open
    /// and close the FIFO `dir/pid-go` once the jar's `sh` has it open: a
    /// writer's open that doesn't wait succeeds only while a reader has it
    /// open, and its close is the reader's end of file.
    fn let_the_pid_be_written(dir: &std::path::Path) {
        use std::os::unix::fs::OpenOptionsExt;
        let go = dir.join("pid-go");
        crate::patience::until(
            "the held jar to wait to write its pid",
            Duration::from_millis(20),
            || {
                std::fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(&go)
                    .is_ok()
            },
        );
    }

    /// At `:detach project`, the detached session's name holds a crash's
    /// leftovers, a socket nothing listens at, with a lock file nothing holds
    /// or with none. Its jar starts there; held at `lock-taken`, it then hasn't
    /// answered, and `^d` stops it.
    fn detach_project_at_a_dead_socket(lock_file: bool) {
        let tmp = tempfile::Builder::new()
            .prefix("md")
            .tempdir_in("/tmp")
            .unwrap();
        let dir = tmp.path();
        crate::state::with_state_root(&dir.join("state"), || {
            let mut app = App::test_app(dir.to_path_buf());
            let place = held_jar_place(dir, false);
            let socket = place.prepare_sessions().unwrap().join("MOVE_NAME.sock");
            crate::pane::jar::test_dir::dead_socket(&socket);
            if lock_file {
                std::fs::write(spyc_jar::lock::path(&socket), b"").unwrap();
            }
            app.runtime.jar_place = Some(place);
            let moving = Moving::Tab {
                project: app.state.active,
                pane_id: "MOVED_PANE".into(),
                owner: String::new(),
            };
            app.start_moved_session(
                moving,
                "ANISE".into(),
                "MOVE_NAME".into(),
                0,
                dir.to_path_buf(),
            );
            let shown = shown_once(&mut app, &["hasn't answered", "didn't start", "runs on as"]);
            if shown.contains("hasn't answered") {
                ctrl_d(&mut app);
                let _ = shown_once(&mut app, &["didn't start", "runs on as"]);
            }
            assert!(
                shown.contains("MOVE_NAME's jar hasn't answered"),
                "a :detach project at a dead socket (its lock file there: {lock_file}) didn't start its jar: {shown:?}"
            );
        });
    }

    #[test]
    fn a_detached_project_at_a_dead_socket_with_no_lock_file_starts_its_jar() {
        detach_project_at_a_dead_socket(false);
    }

    #[test]
    fn a_detached_project_at_a_dead_socket_whose_lock_is_free_starts_its_jar() {
        detach_project_at_a_dead_socket(true);
    }

    /// #2534: a session asked for again while this spyc waits for it to be let
    /// go is said to be on its way, and not asked a second time, which its spyc
    /// would answer as if another had it. Once that wait has ended it can be
    /// asked again.
    #[test]
    fn a_session_asked_for_twice_is_said_to_be_on_its_way() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let ask = |app: &mut App, taking| {
                app.state.flash = None;
                app.ask_release("SAGE", tmp.path().join("SAGE.sock"), taking);
                app.flash_text().unwrap_or_default().to_string()
            };
            assert_eq!(ask(&mut app, Taking::Projects), "", "premise: it is asked");
            for taking in [Taking::Projects, Taking::Tabs] {
                let said = ask(&mut app, taking);
                assert!(said.contains("SAGE is already on its way"), "{said:?}");
            }
            let said = shown_by_a_release(&mut app);
            assert!(said.contains("attach project SAGE: "), "premise: {said:?}");
            assert!(!app.apply_attach_releases(), "asked again");
            assert_eq!(ask(&mut app, Taking::Tabs), "", "never asked again");
        });
    }

    /// The status line once what a session was asked has landed.
    fn shown_by_a_release(app: &mut App) -> String {
        app.state.flash = None;
        crate::patience::until("the release to land", Duration::from_millis(20), || {
            app.apply_attach_releases()
        });
        app.flash_text().unwrap_or_default().to_string()
    }

    /// `^d` typed while a detached session's jar starts: held, as every key
    /// is then.
    fn ctrl_d(app: &mut App) {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert!(
            app.input_held_for_handover(Some(&ctrl_d)),
            "a ^d reached spyc while a detached session's jar started"
        );
    }

    /// The status line once it shows any of `said`, as the detached
    /// session's start lands.
    fn shown_once(app: &mut App, said: &[&str]) -> String {
        let mut patience = crate::patience::Patience::new("the detach to say what its start did");
        loop {
            app.apply_moved_starts();
            let shown = app.flash_text().unwrap_or_default().to_string();
            if said.iter().any(|s| shown.contains(s)) {
                return shown;
            }
            patience.tick(String::new);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn carrying(status: &str) -> TabInfo {
        let mut info = TabInfo::new("claude", std::path::Path::new("/"));
        info.carried_live = Some(SavedLive {
            status: status.into(),
            note: Some("Bash".into()),
            blocked_on: None,
            left_ms: 60_000,
        });
        info
    }

    #[test]
    fn a_tab_taken_back_from_its_jar_takes_the_report_it_carried() {
        let mut info = carrying("blocked");
        land_carried_status(&mut info, true);
        assert_eq!(info.activity, AgentActivity::Blocked);
        let live = info.reported.as_ref().unwrap();
        assert_eq!(live.note.as_deref(), Some("Bash"));
        assert!(info.carried_live.is_none());
    }

    #[test]
    fn a_tab_started_again_drops_the_report_it_carried() {
        let mut info = carrying("blocked");
        land_carried_status(&mut info, false);
        assert_eq!(info.activity, AgentActivity::Unknown);
        assert!(info.reported.is_none());
        assert!(info.carried_live.is_none());
    }

    /// #1449 on the move path: a project moved from a later spyc carries a
    /// state this spyc doesn't know, and it lands as working.
    #[test]
    fn a_carried_state_this_spyc_doesnt_know_lands_as_working() {
        let mut info = carrying("a-later-state");
        land_carried_status(&mut info, true);
        assert_eq!(
            info.activity,
            AgentActivity::Working,
            "the carried state was dropped"
        );
    }
}
