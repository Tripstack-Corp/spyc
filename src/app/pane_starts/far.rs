//! A tab on another host (#2182), started off the loop as a local jarred tab
//! is: a stand-in at once, a worker that reaches the host and starts, takes
//! back or ends the program there (`pane::jar::remote::FarStart`), and a
//! landing on that stand-in alone. Nothing of it runs on this machine,
//! whatever fails.

use super::{App, Earlier, Pane, PaneStart, Wake, jar, place_while, spawn_worker};
use crate::pane::jar::remote::{FarStart, FarTab, Why};

/// What the stand-in says while `why`'s start is under way.
fn note(why: Why, host: &str) -> String {
    match why {
        Why::New => format!("Starting this tab on {host}…"),
        Why::Restored | Why::TakenOver | Why::OnlyBack => {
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
    /// The stand-in pane of the tab `far`, running `command` on its host,
    /// its own pane launched on a worker.
    pub(in crate::app) fn start_far_pane(
        &mut self,
        far: &FarTab,
        why: Why,
        command: &str,
        size: (u16, u16),
    ) -> anyhow::Result<Pane> {
        let wake = self.make_pane_wake();
        let (jarred, watch) = jar::starting_watched(&note(why, &far.host), None, size);
        let stand_in =
            Pane::standing_in(jarred, true, size, wake.clone())?.started_by(watch.clone());
        let results = self
            .runtime
            .pane_starts
            .sender_awaited(self.loop_waker(Wake::PaneStart));
        let project = self.state.active;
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
                    .and_then(|jarred| Pane::on_its_host(jarred, size, wake));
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
