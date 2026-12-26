//! A tab on another host (#2182), started off the loop as a local jarred tab
//! is: a stand-in at once, a worker that reaches the host and starts, takes
//! back or ends the program there (`pane::jar::remote::FarStart`), and a
//! landing on that stand-in alone. Nothing of it runs on this machine,
//! whatever fails.

use super::{
    A_LAPSED_TAB, App, END_WAIT, Earlier, Pane, PaneStart, ProjectId, Wake, jar, place_while,
    spawn_worker,
};
use crate::pane::jar::remote::{FarStart, FarTab, Why};

/// Said of what was typed into a tab while its start was on its way, no program
/// had.
pub(super) const NOT_SENT: &str =
    "what you typed into this tab meanwhile wasn't sent to its program";

/// What the stand-in says while `why`'s start is under way.
fn note(why: Why, host: &str) -> String {
    match why {
        Why::New => format!("Starting this tab on {host}…"),
        Why::Restored | Why::TakenOver | Why::OnlyBack | Why::Stalled => {
            format!("Taking this tab's program back from its jar on {host}…")
        }
        Why::Again => format!("Ending this tab's program on {host}, then starting it there again…"),
    }
}

/// The stand-in for a far tab whose start failed with `e`, nothing of it
/// running on its host.
pub(super) fn failed(
    e: &anyhow::Error,
    size: (u16, u16),
    wake: crate::pane::PaneWake,
) -> anyhow::Result<Pane> {
    let why = format!("spyc: {e:#}\n\n^a R tries again; ^a x closes this tab.\n");
    let ended = jar::ended(&why, jar::Lost::Unstarted, size);
    Pane::standing_in(ended, false, size, wake)
}

/// The far tab's pane, on its worker. A start that fails while a program of
/// the tab's may run there leaves the tab `[detached]`, not `[not started]`.
fn run_far_tab(
    tab: &FarTab,
    why: Why,
    command: &str,
    size: (u16, u16),
    watch: &jar::Watch,
) -> anyhow::Result<jar::Jarred> {
    let started = place_while(tab.place.as_ref(), watch).and_then(|place| {
        FarStart {
            tab,
            reason: why,
            command,
            size,
            place,
            watch: Some(watch),
        }
        .run_far_start()
    });
    started.or_else(|e| {
        if !watch.wanted() || !tab.jar().may_run() {
            return Err(e);
        }
        let said = format!(
            "{e:#}\nThis tab's program may still run on {}, and nothing was started.\n^a R tries \
             again; ^a x closes this tab.",
            tab.host
        );
        Ok(jar::ended(&said, jar::Lost::Held, size))
    })
}

impl App {
    /// Take back each tab on another host whose jar let this spyc go while the
    /// link there stood still. Whether any.
    pub(super) fn retake_stalled_tabs(&mut self) -> bool {
        let stalled: Vec<_> = (self.runtime.every_tab_set())
            .flat_map(|(project, tabs)| tabs.tabs().iter().map(move |e| (project, e)))
            .filter(|(_, e)| e.pane.lease_lapsed() && e.pane.host.let_go_in_a_stall())
            .map(|(project, e)| (project, e.info.id.clone()))
            .collect();
        for (project, tab) in &stalled {
            self.retake_stalled_tab(*project, tab);
        }
        !stalled.is_empty()
    }

    fn retake_stalled_tab(&mut self, project: ProjectId, tab: &str) {
        let Some(entry) = self.tab_of(project, tab) else {
            return;
        };
        let Some(far) = entry.info.far.clone() else {
            return;
        };
        // The old connection closes before the lease is asked for.
        entry.pane.host.sever_jar();
        let (size, marked) = (entry.pane.host.last_size, entry.pane.known_paste_mode());
        let command = entry.info.command.clone();
        let Ok(stand_in) =
            self.start_far_pane_in(project, &far, Why::Stalled, &command, size, marked)
        else {
            return;
        };
        let Some(entry) = self.tab_of(project, tab) else {
            return;
        };
        let mut lapsed = std::mem::replace(&mut entry.pane, stand_in);
        entry.pane.hold_input(lapsed.take_undelivered_input());
        // What may be lost of the input that was on its way is among these.
        self.say_last(lapsed.take_jar_notes());
        lapsed.shutdown_detached(END_WAIT, A_LAPSED_TAB.into(), self.closes());
    }

    fn tab_of(&mut self, project: ProjectId, tab: &str) -> Option<&mut crate::pane::TabEntry> {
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
        let (far, command) = (far.clone(), command.to_string());
        let (again, start_again) = (far.id.clone(), watch.clone());
        let landed = move |tab: String, start: jar::Watch, pane| PaneStart {
            project,
            tab,
            start,
            pane,
            retake: false,
            socket: None,
            process: None,
            kept: Earlier::None,
            // What it may leave on its host, the tab's close ends there.
            left: None,
        };
        spawn_worker(
            results,
            move || {
                let pane = run_far_tab(&far, why, &command, size, &watch)
                    .and_then(|jarred| Pane::on_its_host(jarred, size, marked, wake));
                if pane.is_ok() {
                    crate::pause::at("tab.jar-started");
                }
                landed(far.id.clone(), watch, pane)
            },
            move |panic| {
                landed(
                    again,
                    start_again,
                    Err(anyhow::anyhow!("the tab's start stopped: {panic}")),
                )
            },
        );
        Ok(stand_in)
    }
}
