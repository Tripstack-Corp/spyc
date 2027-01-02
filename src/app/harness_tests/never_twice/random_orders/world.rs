//! What an order plays in: a spyc, sometimes a second one, and the programs of
//! its tabs, each noting its starts and what it reads in a directory of its
//! own. `super::making` makes the moves; here is what they share.

use super::super::super::{claude_home, jar_signals, jar_start, left_by_a_gone_spyc};
use super::super::*;
use super::moves::Move::{self, *};
use super::promises::{self, Broken};
use crate::app::session_restore::resumes::Kept;
use crate::app::tasks::TaskStatus;
use crate::pane::jar::session::OwnJar;
use crate::pane::pty_host::PtyHost;
use crate::pane::tabs::{PendingResumeSend, TabEntry};
use crate::patience::Patience;
use crate::state::sessions::SavedProgramState;
use crate::test_programs::{jar_held_by, notes_its_starts_and_lines};
use rustix::process::{Pid, Signal, kill_process};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// How often a wait looks: an order is many short ones.
const LOOK: Duration = Duration::from_millis(3);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Plain,
    /// Ignores the hangup, so it outlives its jar.
    Stubborn,
    Claude,
}

/// What a typed line is owed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Owed {
    /// To be read, once, by the program that ran as it was typed.
    Read,
    /// At most once: the user was told, or it is one of the documented losses.
    AtMostOnce,
}

pub(super) struct Typed {
    pub word: String,
    pub owed: Owed,
    /// How many starts there had been.
    pub start: usize,
    /// Held for its program or sent to its jar, and spyc has yet to know that it
    /// got there: what a notice of lost input may be about.
    pub on_its_way: bool,
}

/// One tab the user opened, wherever it is now.
pub(super) struct Slot {
    pub dir: PathBuf,
    pub kind: Kind,
    /// Where its program runs.
    pub cwd: PathBuf,
    /// How many starts there may have been.
    pub may: usize,
    /// How many there were as the user ended it, or as a handover took it ended.
    pub over: Option<usize>,
    pub typed: Vec<Typed>,
    /// Whether the spyc that has its tab has had it other than starting.
    pub landed: bool,
    /// Whether spyc has heard which conversation its claude is in.
    pub told: bool,
    /// The program that outlived its jar: nothing ends it but the user.
    pub outlived: Option<i32>,
    /// The start that is in no conversation, or may be, and that spyc said so of.
    pub adrift: Option<usize>,
}

impl Slot {
    pub fn starts(&self) -> Vec<i32> {
        starts(&self.dir)
    }

    pub fn running(&self) -> Vec<i32> {
        self.starts().into_iter().filter(|&p| runs(p)).collect()
    }

    /// The last start's pid, while it runs.
    pub fn runs(&self) -> Option<i32> {
        self.starts().last().copied().filter(|&p| runs(p))
    }

    /// What start `pid` has read, a line each.
    pub fn read_by(&self, pid: i32) -> Vec<String> {
        std::fs::read_to_string(self.dir.join(format!("heard.{pid}")))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    pub fn args_of(&self, pid: i32) -> String {
        std::fs::read_to_string(self.dir.join(format!("args.{pid}"))).unwrap_or_default()
    }

    /// The conversation slot `n`'s claude is in.
    pub fn conversation(n: usize) -> String {
        format!("c1a0de00-0000-4000-8000-{n:012}")
    }
}

/// The tabs of each project that has some, and the tasks, by slot.
#[derive(Debug, PartialEq, Eq, Clone, Default)]
pub(super) struct Roll {
    pub projects: Vec<Vec<usize>>,
    pub tasks: Vec<usize>,
}

/// The active tab as things stand.
pub(super) struct Front {
    pub slot: usize,
    pub starting: bool,
    pub closed: bool,
    pub suspended: bool,
    pub resume_waits: bool,
    /// Something typed waits here for its jar.
    pub holds_input: bool,
}

pub(super) struct World {
    pub app: Option<App>,
    pub other: Option<App>,
    pub slots: Vec<Slot>,
    /// Nothing started lands until `Release`.
    pub held: bool,
    /// Dropped, it lets a `LateStart` go on.
    pub late: Option<std::sync::mpsc::Sender<()>>,
    /// The last move befell spyc, which has yet to see it.
    pub unseen: bool,
    /// That move was `Lapse`.
    pub lapsed: bool,
    /// Set once the reader of a connection a move cut finds its end.
    pub cut: Option<Arc<AtomicBool>>,
    /// The session that closed a project, and that project's tabs.
    pub closed: Option<(Option<u64>, Vec<usize>)>,
    /// Another session whose file names the tabs.
    pub copy: Option<u64>,
    /// A third session's, which takes its turn after that one.
    pub third: Option<u64>,
    /// The tabs there were as a session was handed over or saved.
    pub same: Option<Roll>,
    /// What a move typed that is none of the lines is on its way.
    pub other_input: bool,
    /// The slots that spyc typed some of a `/resume` at since the last look, ahead of
    /// what their tabs held.
    resumed: Vec<usize>,
    /// The notices of lost input spyc has said since the last move began.
    pub losses: Vec<String>,
    /// One of them that was about nothing on its way.
    pub false_loss: Option<String>,
    /// How many stopped programs outlived their killed jars.
    pub slept_on: u64,
    pub words: usize,
    pub sessions: usize,
    pub said: Vec<String>,
    /// What the spyc has noted since the last report.
    noted: Vec<String>,
    pub dir: PathBuf,
}

/// The slot whose program `command` runs.
pub(super) fn slot_of(command: &str) -> Option<usize> {
    let (_, after) = command.split_once("/slot")?;
    after.split('/').next()?.parse().ok()
}

pub(super) fn entry_slot(e: &TabEntry) -> Option<usize> {
    slot_of(&e.info.command)
}

/// The slots of the tasks whose claude still waits for its `/resume`.
fn waiting_tasks(app: &App) -> Vec<usize> {
    let runtime = &app.runtime;
    let tasks = (runtime.background_tasks.tasks.iter()).map(|t| (t.id, &t.cmd_display));
    let capture =
        (runtime.pending_capture.iter()).filter_map(|c| Some((c.original_id?, &c.cmd_display)));
    (tasks.chain(capture))
        .filter(|(id, _)| (runtime.background_tasks.resumes.get(id)).is_some_and(Kept::waits))
        .filter_map(|(_, command)| slot_of(command))
        .collect()
}

/// The slots whose tab one of the lines `said` names, with the `/resume` of its
/// own conversation to type there.
fn tabs_said_adrift(app: &App, said: &[String]) -> Vec<usize> {
    (app.runtime.every_tab_set().flat_map(|(_, t)| t.tabs()))
        .filter_map(|e| Some((entry_slot(e)?, format!("tab {} ", e.info.shown_label()))))
        .filter(|(n, tab)| {
            let typed = format!(" type /resume {} there", Slot::conversation(*n));
            said.iter()
                .any(|s| s.starts_with(tab) && s.ends_with(&typed))
        })
        .map(|(n, _)| n)
        .collect()
}

/// What the loop does between two keys, for what these orders reach.
fn pass(app: &mut App, held: bool) {
    app.drain_pending_capture();
    app.drain_background_tasks();
    if !held {
        app.apply_pane_starts();
        app.apply_capture_starts();
    }
    app.drain_pane_output();
    app.retake_lapsed_tabs();
    app.snapshot_pane_routing();
    app.settle_jar_info();
    app.settle_stopped_programs();
}

/// Time enough passes in `app` for each landed tab that holds what was typed: spyc
/// types a claude's `/resume` ahead of it, and waits no more for a tool, which never says
/// how it wants its input. The slots that had some of a `/resume`.
fn time_passes(app: &mut App, slots: &[Slot]) -> Vec<usize> {
    let (mut resumed, mut due) = (Vec::new(), None);
    for (_, tabs) in app.runtime.every_tab_set_mut() {
        for e in tabs.tabs_mut() {
            let Some(slot) = entry_slot(e) else { continue };
            if e.pane.starting() || e.pane.is_closed() || !e.pane.holds_input() {
                continue;
            }
            match &e.info.pending_resume_send {
                Some(
                    PendingResumeSend::Text { after, .. }
                    | PendingResumeSend::Enter { after, .. }
                    | PendingResumeSend::Verify { after, .. },
                ) => {
                    resumed.push(slot);
                    due = due.max(Some(*after));
                }
                None if slots[slot].kind != Kind::Claude => e.pane.early_wait_ends(),
                None => {}
            }
        }
    }
    if let Some(due) = due {
        app.send_pending_resumes(due);
    }
    resumed
}

/// What `app` has yet to see, or to hear of a program or a jar.
fn unsettled(app: &mut App, slots: &[Slot], held: bool) -> Option<String> {
    let live = |host: &PtyHost, slot: usize| {
        let slot = &slots[slot];
        if host.awaits_its_jars_word() {
            return Some("its jar's word is awaited");
        }
        let pid = host.process_id().and_then(|p| i32::try_from(p).ok());
        match pid {
            Some(p) if slot.starts().contains(&p) => {
                (!runs(p)).then_some("its end is yet to be seen")
            }
            _ => Some("its program has yet to note its start"),
        }
    };
    for (_, tabs) in app.runtime.every_tab_set_mut() {
        for e in tabs.tabs_mut() {
            let Some(slot) = entry_slot(e) else { continue };
            let shown = e.info.shown_with_end();
            let waits = if e.pane.starting() {
                (!held).then_some("it is starting")
            } else if e.pane.lease_lapsed() {
                Some("its lease lapsed")
            } else if e.pane.is_closed() {
                e.info.ended.is_none().then_some("it has closed, unsaid")
            } else if e.pane.kitty_answer_pending() || e.pane.holds_input() {
                Some("what is typed is held for its jar's answer")
            } else {
                live(&e.pane.host, slot)
            };
            if let Some(waits) = waits {
                return Some(format!("tab {slot} {shown}: {waits}"));
            }
        }
    }
    if !held && app.runtime.pane_starts.awaited() > 0 {
        return Some("a closed tab's start is awaited".into());
    }
    let tasks = (app.runtime.background_tasks.tasks.iter())
        .filter(|t| matches!(t.status, TaskStatus::Running))
        .map(|t| (&t.cmd_display, &t.host, t.jar_start.is_some()));
    let capture = (app.runtime.pending_capture.iter())
        .filter(|c| !c.finished)
        .map(|c| (&c.cmd_display, &c.host, c.jar_start.is_some()));
    for (command, host, starting) in tasks.chain(capture) {
        let Some(slot) = slot_of(command) else {
            continue;
        };
        let waits = if starting {
            (!held).then_some("it is starting")
        } else {
            live(host, slot)
        };
        if let Some(waits) = waits {
            return Some(format!("task {slot}: {waits}"));
        }
    }
    None
}

/// The tabs and tasks `app` has.
pub(super) fn roll(app: &App) -> Roll {
    let tasks = &app.runtime.background_tasks.tasks;
    Roll {
        projects: (app.state.open_projects())
            .filter_map(|p| app.runtime.projects.get(&p.id)?.pane_tabs.as_ref())
            .map(|t| t.tabs().iter().filter_map(entry_slot).collect())
            .collect(),
        tasks: (app.runtime.pending_capture.iter())
            .filter(|c| !c.finished)
            .map(|c| &c.cmd_display)
            .chain(
                (tasks.iter())
                    .filter(|t| matches!(t.status, TaskStatus::Running) || t.status.let_go())
                    .map(|t| &t.cmd_display),
            )
            .filter_map(|c| slot_of(c))
            .collect(),
    }
}

/// Poll until `done`, at the pace of an order.
pub(super) fn wait(what: &str, done: impl FnMut() -> bool) {
    crate::patience::until(what, LOOK, done);
}

impl World {
    /// In `dir`, with two projects open.
    pub fn new(dir: &Path) -> Self {
        for d in ["one", "two", "home"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let tool = format!("#!/bin/sh\n{}\n", notes_its_starts_and_lines());
        crate::fork_lock::write_program(dir.join("tool"), tool).unwrap();
        // An earlier spyc's file, for `:upgrade` to find this one newer.
        std::fs::write(dir.join("old"), "").unwrap();
        let jar = jar_held_by(&dir.join("gate"), &built_jar());
        crate::fork_lock::write_program(dir.join("jar"), jar).unwrap();
        let mut world = Self {
            app: None,
            other: None,
            slots: Vec::new(),
            held: false,
            late: None,
            unseen: false,
            lapsed: false,
            cut: None,
            closed: None,
            copy: None,
            third: None,
            same: None,
            other_input: false,
            resumed: Vec::new(),
            losses: Vec::new(),
            false_loss: None,
            slept_on: 0,
            words: 0,
            sessions: 0,
            said: Vec::new(),
            noted: Vec::new(),
            dir: dir.to_path_buf(),
        };
        let mut app = world.fresh();
        app.state.session_name = Some("OTTER".into());
        app.add_test_project(&world.place("two"));
        world.has_its_claude_home(&mut app);
        world.app = Some(app);
        world.save();
        world
    }

    fn place(&self, name: &str) -> PathBuf {
        std::fs::canonicalize(self.dir.join(name)).unwrap()
    }

    /// Each project of `app` has the order's Claude home, never the developer's.
    fn has_its_claude_home(&self, app: &mut App) {
        for project in &mut app.state.projects {
            project.pane.agent_hud.claude_home = Some(self.dir.join("claude-home"));
        }
    }

    /// A spyc just started.
    pub fn fresh(&self) -> App {
        let one = self.place("one");
        let mut app = App::test_app(one.clone());
        app.ready_test_project(app.state.active, &one);
        app.state.session_id = Some(crate::state::sessions::new_id());
        self.has_its_claude_home(&mut app);
        let jar = self.dir.join("jar");
        jar_start::jars_in(&mut app, &self.dir, jar, crate::pane::jar::place::HOLD);
        // Beside the sessions, where a restore reads the marks.
        let sessions = crate::state::sessions::sessions_dir().expect("a state root");
        let place = app.runtime.jar_place.as_mut().expect("set above");
        place.tokens = sessions.with_file_name("jar-tokens");
        app
    }

    pub const fn app(&mut self) -> &mut App {
        self.app.as_mut().expect("a spyc runs between moves")
    }

    pub fn front(&self) -> Option<Front> {
        let tabs = self.app.as_ref()?.runtime.project().pane_tabs.as_ref()?;
        let e = tabs.tabs().get(tabs.active_index())?;
        Some(Front {
            slot: entry_slot(e)?,
            starting: e.pane.starting(),
            closed: e.pane.is_closed(),
            suspended: e.info.suspended,
            holds_input: e.pane.holds_input(),
            resume_waits: matches!(
                e.info.pending_resume_send,
                Some(PendingResumeSend::Text { .. } | PendingResumeSend::Enter { .. })
            ),
        })
    }

    /// Whether `mv` can be made as things stand: whether there is a tab, a task
    /// or a project to make it of. What spyc refuses can be asked of it.
    pub fn can(&self, mv: Move) -> bool {
        let Some(app) = self.app.as_ref() else {
            return false;
        };
        let front = self.front();
        let live = front.as_ref().is_some_and(|f| !f.starting && !f.closed);
        let seen = !self.unseen && !self.held;
        let reads = live && !front.as_ref().is_some_and(|f| f.suspended);
        let tasks = !app.runtime.background_tasks.tasks.is_empty();
        let two = app.state.open_projects().nth(1).is_some();
        let count =
            (app.runtime.project().pane_tabs.as_ref()).map_or(0, crate::pane::PaneTabs::len);
        let runs = front.as_ref().and_then(|f| self.slots[f.slot].runs());
        // The pager `:fg` opened has the keys.
        if app.runtime.pending_capture.is_some() {
            return matches!(mv, Bg | SpycKilled | Detach | Upgrade);
        }
        match mv {
            Open | OpenStubborn | OpenClaude => self.slots.len() < 5,
            OpenFails => seen && self.slots.len() < 5,
            Type
            | Paste
            | CtrlZ
            | Restart
            | RestartNo
            | Close
            | CloseNo
            | ToTask
            | TaskAndBack
            | TaskAndBackOverACrash
            | LateStart => front.is_some(),
            DetachTab => front.is_some() && self.other.is_none(),
            Exits => reads && runs.is_some(),
            RestartFails | RestartRefused | RestartWithThreads(_) | RestartStops => {
                front.is_some() && seen
            }
            RestartJarDies => live && seen,
            Lapse | JarKilled => live && !self.unseen,
            Killed => runs.is_some(),
            ResumeTyped => front.is_some_and(|f| f.resume_waits && !f.starting),
            NextTab => count > 1,
            ToPane | Pause | Resume | Fg => tasks,
            Bg => false,
            NextProject => two,
            CloseProject => two && self.closed.is_none(),
            // Another spyc here is of this process, so its session, open, would
            // be listed as one that has gone.
            Reopen => {
                (self.closed.as_ref()).is_some_and(|(id, _)| *id == app.state.session_id)
                    && self.other.is_none()
            }
            Detach | Upgrade | SpycKilled => !self.slots.is_empty(),
            Copied => front.is_some() && self.copy.is_none() && self.other.is_none(),
            CopiedAgain => {
                front.is_some()
                    && self.copy.is_some()
                    && self.third.is_none()
                    && self.other.is_none()
            }
            CopyRestored => self.copy_has_every_tab(),
            Attach | SwitchSpyc => self.other.is_some(),
            Hold => !self.held,
            Release => self.held,
        }
    }

    /// Make `mv`, when it can be, and look at every promise.
    pub fn step(&mut self, mv: Move) -> Result<(), Broken> {
        if !self.can(mv) {
            return Ok(());
        }
        if matches!(
            mv,
            Restart
                | RestartStops
                | RestartJarDies
                | TaskAndBackOverACrash
                | Reopen
                | Detach
                | Upgrade
                | SpycKilled
                | CopyRestored
                | Attach
        ) {
            self.leftovers_go();
        }
        for app in self.app.iter_mut().chain(&mut self.other) {
            app.state.flash = None;
        }
        self.losses.clear();
        self.unseen = false;
        self.make(mv);
        self.lapsed = mv == Lapse;
        if self.unseen {
            promises::at_any_time(self)?;
        } else {
            self.settle();
            promises::once_settled(self)?;
            self.input_arrives();
            self.may_start_no_more();
        }
        self.save();
        Ok(())
    }

    /// Note what spyc says since the last look, for a report.
    pub fn listen(&mut self, mv: Move) {
        let app = self.app();
        let mut said = format!("{mv:?}: {}", app.flash_text().unwrap_or_default());
        let later = app.state.events.take_pending().into_iter().map(|e| e.text);
        let later: Vec<String> = later.collect();
        for event in std::mem::take(&mut self.noted).into_iter().chain(later) {
            said.push_str("\n      ");
            said.push_str(&event);
        }
        self.said.push(said);
    }

    /// Until each spyc has seen all that happened, and each program noted its
    /// start.
    pub fn settle(&mut self) {
        // The loop looks at a tab whose connection's end its reader hasn't
        // found and sees nothing wrong.
        if let Some(cut) = self.cut.take() {
            wait("the end of a connection to be found", || {
                cut.load(Ordering::Acquire) || Arc::strong_count(&cut) == 1
            });
        }
        let mut patience = Patience::new("every tab and task to settle");
        while let Some(waits) = self.turn() {
            patience.tick(|| waits);
            std::thread::sleep(LOOK);
        }
        let mut resumed = std::mem::take(&mut self.resumed);
        resumed.sort_unstable();
        resumed.dedup();
        for n in resumed {
            self.other_input = true;
            if self.slots[n].runs().is_some() {
                self.fence(n);
            }
        }
        self.claudes_say_where_they_are();
    }

    /// One pass of each spyc's loop: what is yet to be seen.
    pub fn turn(&mut self) -> Option<String> {
        let (mut waits, mut said) = (None, Vec::new());
        for app in self.app.iter_mut().chain(&mut self.other) {
            pass(app, self.held);
            self.resumed.extend(time_passes(app, &self.slots));
            said.extend(
                (app.flash_text())
                    .filter(|said| said.contains("may not have reached the program"))
                    .map(str::to_string),
            );
            waits = waits.or_else(|| unsettled(app, &self.slots, self.held));
            let noted = app.state.events.take_pending().into_iter().map(|e| e.text);
            let noted: Vec<String> = noted.collect();
            for n in tabs_said_adrift(app, &noted) {
                let slot = &mut self.slots[n];
                assert!(
                    !promises::in_its_conversation(slot, n),
                    "slot {n}'s claude is in its conversation: {noted:?}"
                );
                slot.adrift = Some(slot.starts().len());
            }
            self.noted.extend(noted);
        }
        for said in said {
            self.loss_said(said);
        }
        waits
    }

    /// spyc says that input may be lost: it is only what was on its way, since a
    /// notice says which spyc and not which tab.
    fn loss_said(&mut self, said: String) {
        if self.losses.contains(&said) {
            return;
        }
        let mut any = self.other_input;
        for t in self.slots.iter_mut().flat_map(|s| &mut s.typed) {
            if t.on_its_way {
                t.owed = Owed::AtMostOnce;
                any = true;
            }
        }
        if !any {
            self.false_loss.get_or_insert_with(|| said.clone());
        }
        self.losses.push(said);
    }

    /// What was typed at a tab has got to its jar once spyc writes none of it any
    /// more.
    fn input_arrives(&mut self) {
        let mut any = false;
        let mut named = Vec::new();
        for app in self.app.iter().chain(&self.other) {
            let roll = roll(app);
            named.extend(roll.projects.concat());
            named.extend(roll.tasks);
            for e in app.runtime.every_tab_set().flat_map(|(_, t)| t.tabs()) {
                let Some(n) = entry_slot(e).filter(|_| !e.pane.starting()) else {
                    continue;
                };
                let writing = e.pane.host.input_writing();
                any |= writing;
                for t in &mut self.slots[n].typed {
                    t.on_its_way = writing;
                }
            }
        }
        self.other_input &= any;
        // No notice comes of a tab that has gone.
        for (n, slot) in self.slots.iter_mut().enumerate() {
            if !named.contains(&n) {
                for t in &mut slot.typed {
                    t.on_its_way = false;
                }
            }
        }
    }

    /// Until nothing is left of a program that has ended: a start is refused
    /// beside what its session still has, as the job that caps it is for a
    /// moment.
    fn leftovers_go(&self) {
        for slot in &self.slots {
            for pid in slot.starts().into_iter().filter(|&p| !runs(p)) {
                let noted = std::fs::metadata(slot.dir.join(format!("args.{pid}")));
                let noted = noted.and_then(|m| m.modified()).unwrap();
                let since = (noted.duration_since(std::time::UNIX_EPOCH).unwrap()).as_secs();
                let pid = u32::try_from(pid).unwrap();
                wait("what a program left to go", || {
                    crate::proc_group::left_of(pid, since).is_empty()
                });
            }
        }
    }

    /// The tab of slot `n` as its spyc has it, for a report.
    pub fn shown(&self, n: usize) -> String {
        let apps = self.app.iter().chain(&self.other);
        let tabs = apps.flat_map(|a| a.runtime.every_tab_set().flat_map(|(_, t)| t.tabs()));
        let Some(e) = tabs.into_iter().find(|e| entry_slot(e) == Some(n)) else {
            return "no tab".into();
        };
        format!(
            "{} (starting {}, closed {}, lapsed {}, holds input {}, its jar's answer awaited {}): {}",
            e.info.shown_with_end(),
            e.pane.starting(),
            e.pane.is_closed(),
            e.pane.lease_lapsed(),
            e.pane.holds_input(),
            e.pane.kitty_answer_pending(),
            e.pane.recent_lines(12).join(" / ")
        )
    }

    /// As its hook does: each claude names the conversation it is in.
    fn claudes_say_where_they_are(&mut self) {
        let home = self.dir.join("claude-home");
        for app in self.app.iter_mut().chain(&mut self.other) {
            for (_, tabs) in app.runtime.every_tab_set_mut() {
                for e in tabs.tabs_mut() {
                    let Some(n) = entry_slot(e) else { continue };
                    let slot = &mut self.slots[n];
                    slot.landed |= !e.pane.starting();
                    if slot.kind == Kind::Claude
                        && !e.pane.starting()
                        && !e.pane.is_closed()
                        && promises::in_its_conversation(slot, n)
                    {
                        // A task brought up in another project has its cwd
                        // (`promote_task_to_pane`), where no conversation is.
                        slot.told = e.info.cwd == slot.cwd;
                        e.info.claude_home = Some(home.clone());
                        e.info.live_session_id = Some(Slot::conversation(n));
                    }
                }
            }
        }
    }

    /// As claude does: each that runs as `app` goes has a record of the conversation
    /// it is in, a new one where it was given none.
    fn claudes_record_where_they_are(&self, app: &App) {
        let sessions = self.dir.join("claude-home/sessions");
        let spoken = self.dir.join("claude-home/projects/one");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(&spoken).unwrap();
        for e in app.runtime.every_tab_set().flat_map(|(_, t)| t.tabs()) {
            let Some(n) = entry_slot(e).filter(|&n| self.slots[n].kind == Kind::Claude) else {
                continue;
            };
            let slot = &self.slots[n];
            let transcript = spoken.join(format!("{}.jsonl", Slot::conversation(n)));
            std::fs::write(transcript, "").unwrap();
            let pid = e.pane.process_id().and_then(|p| i32::try_from(p).ok());
            let Some(pid) = pid.filter(|&p| runs(p)) else {
                continue;
            };
            wait("a claude to note its start", || {
                !runs(pid) || slot.starts().contains(&pid)
            });
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            let record = serde_json::json!({
                "startedAt": u64::try_from(now.unwrap().as_millis()).unwrap(),
                "sessionId": if promises::in_its_conversation(slot, n) {
                    Slot::conversation(n)
                } else {
                    format!("f4e50000-0000-4000-8000-{pid:012}")
                },
            });
            std::fs::write(sessions.join(format!("{pid}.json")), record.to_string()).unwrap();
        }
    }

    /// What has settled has started all it will.
    fn may_start_no_more(&mut self) {
        let mut starting = Vec::new();
        for app in self.app.iter().chain(&self.other) {
            for (_, tabs) in app.runtime.every_tab_set() {
                let still = tabs.tabs().iter().filter(|e| e.pane.starting());
                starting.extend(still.filter_map(entry_slot));
            }
        }
        for (n, slot) in self.slots.iter_mut().enumerate() {
            if !starting.contains(&n) {
                slot.may = slot.starts().len();
                slot.adrift = slot.adrift.filter(|&start| start <= slot.may);
            }
        }
    }

    /// Each spyc's session on disk, as the autosave has it once its debounce is
    /// over.
    pub fn save(&mut self) {
        for app in self.app.iter_mut().chain(&mut self.other) {
            app.autosave_now();
        }
    }

    /// `app` goes: what it held in memory with it, its jars left running with no
    /// owner. A start or a close of its in flight comes to its end first, which
    /// the threads of a process that has gone would not.
    pub fn leave(&mut self, mut app: App) {
        for slot in &mut self.slots {
            slot.landed = false;
        }
        for (_, tabs) in app.runtime.every_tab_set_mut() {
            for e in tabs.tabs_mut() {
                drop(e.pane.take_held_input());
            }
        }
        self.release();
        wait("the starts of a spyc that goes to land", || {
            app.apply_pane_starts();
            app.apply_capture_starts();
            let starting = |t: &crate::pane::PaneTabs| t.tabs().iter().any(|e| e.pane.starting());
            !(app.runtime.every_tab_set().any(|(_, t)| starting(t))
                || app.runtime.pane_starts.awaited() > 0
                || (app.runtime.background_tasks.tasks.iter()).any(|t| t.jar_start.is_some()))
        });
        wait("the closes of a spyc that goes to be over", || {
            app.closes().going().is_empty()
        });
        self.claudes_record_where_they_are(&app);
        let mut sockets = Vec::new();
        for (_, host) in app.jar_hosts() {
            host.sever_jar();
            sockets.extend(host.jar_socket().map(Path::to_path_buf));
        }
        drop(app);
        for socket in sockets {
            wait("a jar to have no owner", || {
                spyc_jar::client::describe(&socket).map_or(true, |said| {
                    (said.iter()).any(|(k, v)| k == "owner" && v.starts_with("none"))
                })
            });
        }
    }

    pub fn release(&mut self) {
        let _ = std::fs::remove_file(self.dir.join("gate"));
        self.held = false;
        self.late = None;
    }

    /// The next spyc, in the session's own jar, takes the session handed over by
    /// one that `said` what it leaves.
    pub fn handed_over(&mut self, said: Vec<String>) {
        let name = (self.app().state.session_name.clone()).expect("a session's name");
        let same = roll(self.app());
        // It starts no tab whose program has ended.
        for n in same.projects.concat() {
            let slot = &mut self.slots[n];
            // A start under way lands in its jar.
            if slot.runs().is_none() && slot.may == slot.starts().len() {
                slot.over = Some(slot.may);
            }
        }
        self.same = Some(same);
        let gone = self.app.take().expect("a spyc runs");
        let id = gone.state.session_id;
        // It says that a task's claude is given back no conversation.
        for n in waiting_tasks(&gone) {
            let typed = format!("type /resume {}", Slot::conversation(n));
            if said.iter().any(|s| s.contains(&typed)) {
                self.slots[n].told = false;
            }
        }
        for n in tabs_said_adrift(&gone, &said) {
            self.slots[n].adrift = Some(self.slots[n].may);
        }
        self.said.extend(said);
        self.leave(gone);
        self.leftovers_go();
        self.app = Some(self.takes_own_session(&name, id));
    }

    /// A spyc in the jar of the session `name`, which restores the save `id` it
    /// was handed.
    pub fn takes_own_session(&self, name: &str, id: Option<u64>) -> App {
        let mut next = self.fresh();
        next.set_handed_save(id);
        let socket = self.dir.join(format!("{name}.sock"));
        next.runtime.own_jar = Some(OwnJar::named(name, socket));
        let fx = next.restore_own_session_here();
        jar_signals::run(&mut next, fx);
        next
    }

    /// spyc is killed, and `spyc -r` takes what its last save has: a tab whose
    /// program has ended since starts again, but a command that no quit ended.
    pub fn killed_and_restored(&mut self) {
        let id = self.app().state.session_id;
        self.same = Some(roll(self.app()));
        self.killed();
        self.restores(id);
    }

    /// The session's file again, as another session's, its tabs unopened: that
    /// one's id.
    pub fn copied(&mut self) -> u64 {
        let mut copy = self.app().build_manifest();
        left_by_a_gone_spyc(&mut copy);
        copy.id = crate::state::sessions::new_id();
        copy.name = if self.copy.is_none() { "COPY" } else { "THIRD" }.into();
        copy.tasks.clear();
        copy.closed_projects.clear();
        for tab in copy.projects.iter_mut().flat_map(|p| &mut p.tabs) {
            tab.unopened = true;
        }
        crate::state::sessions::save_session(&copy).unwrap();
        copy.id
    }

    /// Whether the other session names every tab and task spyc has.
    fn copy_has_every_tab(&self) -> bool {
        let (Some(copy), Some(app)) = (self.copy, self.app.as_ref()) else {
            return false;
        };
        let has = roll(app);
        let Some(saved) = crate::state::sessions::saved(copy) else {
            return false;
        };
        let named: Vec<usize> = (saved.projects.iter().flat_map(|p| &p.tabs))
            .filter_map(|t| slot_of(&t.command))
            .collect();
        let mut all = has.projects.iter().flatten().chain(&has.tasks);
        all.all(|n| named.contains(n)) && self.other.is_none() && self.closed.is_none()
    }

    /// spyc is killed, and `spyc -r` takes the other session's file.
    pub fn killed_and_copy_restored(&mut self) {
        let own = self.app().state.session_id;
        let next = self.third.take();
        let copy = match next {
            Some(_) => {
                self.third = own;
                std::mem::replace(&mut self.copy, next)
            }
            None => std::mem::replace(&mut self.copy, own),
        };
        self.killed();
        if let Some(mut saved) = own.and_then(crate::state::sessions::saved) {
            left_by_a_gone_spyc(&mut saved);
            crate::state::sessions::save_session(&saved).unwrap();
        }
        self.restores(copy);
    }

    /// spyc goes, with all it held in memory.
    fn killed(&mut self) {
        for t in self.slots.iter_mut().flat_map(|s| &mut s.typed) {
            t.owed = Owed::AtMostOnce;
        }
        let gone = self.app.take().expect("a spyc runs");
        // No save has a task's conversation: `^a R` says that it starts fresh.
        for n in waiting_tasks(&gone) {
            self.slots[n].told = false;
        }
        self.leave(gone);
        self.leftovers_go();
    }

    /// `spyc -r` takes session `id` as it was last saved.
    fn restores(&mut self, id: Option<u64>) {
        let mut next = self.fresh();
        let saved = crate::state::sessions::load_manifests();
        if let Some(mut saved) = saved.into_iter().find(|m| Some(m.id) == id) {
            left_by_a_gone_spyc(&mut saved);
            crate::state::sessions::save_session(&saved).unwrap();
            for tab in saved.projects.iter().flat_map(|p| &p.tabs) {
                let slot = &mut self.slots[slot_of(&tab.command).expect("a tab of the order's")];
                if slot.runs().is_none() {
                    slot.may = slot.starts().len() + 1;
                    slot.over = None;
                    // A command is left ended that no quit told to end (#2788).
                    // One that runs and has yet to note its start is taken back.
                    let ran = tab.program_state == SavedProgramState::Running;
                    let runs = tab.jar_program.is_some_and(crate::pane::jar::runs);
                    if ran && !runs && slot.kind != Kind::Claude {
                        slot.may = slot.starts().len();
                        slot.over = Some(slot.may);
                    }
                }
                // So is any tab that had ended, its save naming what ran.
                let ended = tab.program_state == SavedProgramState::Ended;
                let had_ended = ended && tab.says_it_ran();
                if had_ended && slot.runs().is_none() {
                    slot.may = slot.starts().len();
                    slot.over = Some(slot.may);
                }
            }
            let fx = next.restore_session(&saved);
            jar_signals::run(&mut next, fx);
        }
        self.app = Some(next);
    }

    /// A program for a new tab: its command.
    pub fn new_program(&mut self, kind: Kind) -> String {
        let n = self.slots.len();
        let cwd = self.app().state.cur_real_dir().to_path_buf();
        let dir = self.dir.join(format!("slot{n}"));
        std::fs::create_dir_all(&dir).unwrap();
        let name = match kind {
            Kind::Claude => "claude".to_string(),
            _ => format!("tool{n}"),
        };
        std::os::unix::fs::symlink(self.dir.join("tool"), dir.join(&name)).unwrap();
        if kind == Kind::Stubborn {
            std::fs::write(dir.join("stubborn"), "").unwrap();
        }
        if kind == Kind::Claude {
            let home = self.dir.join("claude-home");
            claude_home::conversation(&home, &cwd, &Slot::conversation(n), "hello", false);
        }
        self.slots.push(Slot {
            dir: dir.clone(),
            kind,
            cwd,
            may: 1,
            over: None,
            typed: Vec::new(),
            landed: false,
            told: false,
            outlived: None,
            adrift: None,
        });
        dir.join(name).display().to_string()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.release();
        for app in self.app.iter().chain(&self.other) {
            for (_, host) in app.jar_hosts() {
                host.sever_jar();
            }
        }
        drop((self.app.take(), self.other.take()));
        for pid in self.slots.iter().flat_map(Slot::running) {
            if let Some(pid) = Pid::from_raw(pid) {
                let _ = kill_process(pid, Signal::KILL);
            }
        }
    }
}
