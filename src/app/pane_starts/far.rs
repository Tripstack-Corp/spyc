//! A tab on another host (#2182), started off the loop as a local jarred tab
//! is: a stand-in at once, a worker that reaches the host and starts, takes
//! back or ends the program there (`pane::jar::remote::FarStart`), and a
//! landing on that stand-in alone. Nothing of it runs on this machine,
//! whatever fails.

use std::sync::{Arc, Weak};

use super::{
    A_CLOSED_TAB, A_LAPSED_TAB, App, END_WAIT, Earlier, Pane, PaneStart, ProjectId, Wake, jar,
    place_while, spawn_worker,
};
use crate::pane::in_hand::ParserThread;
use crate::pane::jar::bytes_of;
use crate::pane::jar::remote::{FarStart, FarTab, Why};

/// Say that what was typed into `stand_in`, a far tab's, while its start was on its
/// way reached no program, and count it on `pane`, which takes its place. `None`
/// when nothing was.
pub(super) fn not_sent(stand_in: &Pane, pane: &Pane) -> Option<String> {
    let bytes = stand_in.undelivered_input();
    pane.host.note_lost_input(bytes);
    (bytes > 0).then(|| super::typed::never_sent(bytes))
}

/// What the stand-in says while `why`'s start is under way.
fn note(why: Why, host: &str) -> String {
    match why {
        Why::New => format!("Starting this tab on {host}…"),
        Why::Again => format!("Ending this tab's program on {host}, then starting it there again…"),
        Why::Restored
        | Why::TakenOver
        | Why::LeftEnded
        | Why::Found
        | Why::OnlyBack
        | Why::Back => format!("Taking this tab's program back from its jar on {host}…"),
    }
}

/// The stand-in for `tab`, whose start failed with `e`: `detached` when a
/// program of it may run on its host, as with a start that got no thread.
pub(super) fn failed(
    e: &anyhow::Error,
    tab: &FarTab,
    size: (u16, u16),
    wake: crate::pane::PaneWake,
) -> anyhow::Result<Pane> {
    let ended = if tab.jar().may_run() {
        may_still_run(e, tab, size)
    } else {
        let why = format!("spyc: {e:#}\n\n^a R tries again; ^a x closes this tab.\n");
        jar::ended(&why, jar::Lost::Unstarted, size)
    };
    Pane::standing_in(ended, false, size, wake)
}

/// `tab`, whose start failed with `e` while a program of it may run on its
/// host.
fn may_still_run(e: &anyhow::Error, tab: &FarTab, size: (u16, u16)) -> jar::Jarred {
    let said = format!(
        "{e:#}\nThis tab's program may still run on {}.\n^a R tries again; ^a x ends it if it \
         can, and closes this tab.",
        tab.host
    );
    jar::ended(&said, jar::Lost::Held, size)
}

/// The far tab's pane, on its worker. A start that fails while a program of
/// the tab's may run there leaves the tab `detached`, not `not started`.
fn run_far_tab(
    tab: &FarTab,
    why: Why,
    command: &str,
    size: (u16, u16),
    watch: &jar::Watch,
) -> anyhow::Result<(ParserThread, jar::Jarred)> {
    // Had before anything is asked of the host, as a local tab's is.
    let started = ParserThread::start().and_then(|thread| {
        let start = FarStart {
            tab,
            reason: why,
            command,
            size,
            place: place_while(tab.place.as_ref(), watch)?,
            watch: Some(watch),
        };
        Ok((thread, start.run_far_start()?))
    });
    started.or_else(|e| {
        if !watch.wanted() || !tab.jar().may_run() {
            return Err(e);
        }
        let thread = ParserThread::start()?;
        Ok((thread, may_still_run(&e, tab, size)))
    })
}

/// The starts under way on other hosts, each by its host's name: one is, until
/// what it landed is dropped.
#[derive(Default)]
pub(in crate::app) struct FarStarts(Vec<Weak<str>>);

impl FarStarts {
    /// A start on `host` begins, and is under way until every clone of this
    /// drops.
    pub(in crate::app) fn begins(&mut self, host: &str) -> Arc<str> {
        self.0.retain(|start| start.strong_count() > 0);
        let start: Arc<str> = host.into();
        self.0.push(Arc::downgrade(&start));
        start
    }

    /// The host of each start under way.
    pub(in crate::app) fn hosts(&self) -> Vec<Arc<str>> {
        self.0.iter().filter_map(Weak::upgrade).collect()
    }
}

/// What a tab taken back says of input that was on its way.
pub(super) fn may_be_lost(bytes: usize) -> String {
    let bytes = bytes_of(bytes);
    format!("{bytes} of input may not have reached the program")
}

impl App {
    /// Take back each tab on another host whose connection there ended by itself
    /// (`jar::remote::Why::Back`). Whether any.
    pub(super) fn retake_lost_tabs(&mut self) -> bool {
        let lost: Vec<_> = (self.runtime.every_tab_set())
            .flat_map(|(project, tabs)| tabs.tabs().iter().map(move |e| (project, e)))
            .filter(|(_, e)| e.pane.lease_lapsed() && e.pane.host.link_lost())
            .map(|(project, e)| (project, e.info.id.clone()))
            .collect();
        for (project, tab) in &lost {
            self.retake_lost_tab(*project, tab);
        }
        !lost.is_empty()
    }

    fn retake_lost_tab(&mut self, project: ProjectId, tab: &str) {
        let Some(entry) = self.tab_of(project, tab) else {
            return;
        };
        let Some(far) = entry.info.far.clone() else {
            return;
        };
        // The old connection closes before the lease is asked for.
        entry.pane.host.sever_jar();
        let (size, marked) = (entry.pane.size_to_have(), entry.pane.known_paste_mode());
        let command = entry.info.command.clone();
        let Ok(stand_in) = self.start_far_pane_in(project, &far, Why::Back, &command, size, marked)
        else {
            return;
        };
        // A save made meanwhile says that the program runs.
        stand_in.host.forget.takes_back_only();
        let Some(entry) = self.tab_of(project, tab) else {
            return;
        };
        let mut lapsed = std::mem::replace(&mut entry.pane, stand_in);
        entry.pane.hold_input(lapsed.take_held_input());
        let unsent = lapsed.take_undelivered_input();
        let typed = lapsed.undelivered_input() + lapsed.host.input_queued();
        let lost = typed.saturating_sub(unsent.bytes());
        entry.pane.carry_held_input(unsent);
        entry.pane.host.note_lost_input(lost);
        // What was on its way may be lost, as these say.
        let mut notes = lapsed.take_jar_notes();
        if lost > 0 && notes.is_empty() {
            notes.push(may_be_lost(lost));
        }
        self.say_last(notes);
        lapsed.shutdown_detached(END_WAIT, A_LAPSED_TAB.into(), self.closes());
    }

    /// Start each tab whose start failed for want of its host's name, once for
    /// each, where its project's settings now name that host (#2816). One whose
    /// `^a R` would ask is left to that key.
    pub(in crate::app) fn start_tabs_named_now(&mut self) {
        let named: Vec<_> = (self.runtime.every_tab_set())
            .flat_map(|(project, tabs)| tabs.tabs().iter().map(move |e| (project, e)))
            .filter(|(_, e)| !e.pane.starting())
            .filter_map(|(project, e)| {
                let far = e.info.far.as_ref().filter(|f| f.jar().waits_for_a_name())?;
                let remote = &self.state.project(project)?.config.remote;
                let alias = remote.hosts.get(&far.host)?.clone();
                let compresses = remote.compresses(&far.host);
                (!self.is_production(&far.host))
                    .then(|| (project, e.info.id.clone(), far.clone(), alias, compresses))
            })
            .collect();
        for (project, tab, far, alias, compresses) in named {
            crate::app::remote_tabs::note_way(&far.host, &alias, compresses);
            crate::remote::ssh::hosts().hurry(&far.host);
            self.start_tab_named_now(project, &tab, &far);
        }
    }

    fn start_tab_named_now(&mut self, project: ProjectId, tab: &str, far: &FarTab) {
        let Some(why) = far.takes_its_name() else {
            return;
        };
        let Some(entry) = self.tab_of(project, tab) else {
            return;
        };
        let (size, command) = (entry.pane.size_to_have(), entry.info.command.clone());
        match self.start_far_pane_in(project, far, why, &command, size, None) {
            Ok(stand_in) => {
                if let Some(entry) = self.tab_of(project, tab) {
                    // It is starting, so it hasn't failed any more.
                    entry.info.ended = None;
                    let failed = std::mem::replace(&mut entry.pane, stand_in);
                    failed.shutdown_detached(END_WAIT, A_CLOSED_TAB.into(), self.closes());
                }
            }
            Err(e) => self
                .state
                .flash_error(format!("couldn't start the tab: {e:#}")),
        }
    }

    pub(super) fn tab_of(
        &mut self,
        project: ProjectId,
        tab: &str,
    ) -> Option<&mut crate::pane::TabEntry> {
        (self.runtime.every_tab_set_mut())
            .find(|(p, _)| *p == project)
            .and_then(|(_, tabs)| tabs.tabs_mut().iter_mut().find(|e| e.info.id == tab))
    }

    /// The stand-in pane of the active project's tab `far`, running `command`
    /// on its host, its own pane launched on a worker.
    pub(in crate::app) fn start_far_pane(
        &mut self,
        far: &FarTab,
        why: Why,
        command: &str,
        size: (u16, u16),
    ) -> anyhow::Result<Pane> {
        self.start_far_pane_in(self.state.active, far, why, command, size, None)
    }

    /// [`Self::start_far_pane`] of a tab of `project`; `marked`, whether its
    /// program wants pastes marked, when the tab's last pane knew.
    fn start_far_pane_in(
        &mut self,
        project: ProjectId,
        far: &FarTab,
        why: Why,
        command: &str,
        size: (u16, u16),
        marked: Option<bool>,
    ) -> anyhow::Result<Pane> {
        let wake = self.make_pane_wake();
        let (jarred, watch) = jar::starting_watched(&note(why, &far.host), None, size);
        let stand_in =
            Pane::standing_in(jarred, true, size, wake.clone())?.started_by(watch.clone());
        let results = self
            .runtime
            .pane_starts
            .sender_awaited(self.loop_waker(Wake::PaneStart));
        let on = self.runtime.handover_state.far_starts.begins(&far.host);
        // Before the tab's last start, whose place this one may take, lets the
        // login go.
        let login = crate::remote::ssh::hosts().wanting(&far.machine());
        let (far, command) = (far.clone(), command.to_string());
        let (again, start_again) = (far.id.clone(), watch.clone());
        let retake = matches!(why, Why::Back);
        let landed = move |tab: String, start: jar::Watch, pane| PaneStart {
            project,
            tab,
            start,
            pane,
            retake,
            socket: None,
            process: None,
            kept: Earlier::None,
            // What it may leave on its host, the tab's close ends there.
            left: None,
            outside: None,
            _far: Some(on),
        };
        let stopped = landed.clone();
        spawn_worker(
            results,
            move || {
                let _login = login;
                let pane =
                    run_far_tab(&far, why, &command, size, &watch).and_then(|(thread, jar)| {
                        Pane::on_its_host(thread, jar, &command, size, marked, wake)
                    });
                if pane.is_ok() {
                    crate::pause::at("tab.jar-started");
                }
                landed(far.id.clone(), watch, pane)
            },
            move |panic| {
                stopped(
                    again,
                    start_again,
                    Err(anyhow::anyhow!("the tab's start stopped: {panic}")),
                )
            },
        );
        Ok(stand_in)
    }
}
