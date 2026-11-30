//! A top overlay started while spyc's pin isn't ready (#1334), off the loop:
//! a stand-in at once, while a worker makes the pin and then launches the
//! overlay's program, which takes the stand-in's place when it lands. An
//! overlay closed meanwhile starts nothing.

use crate::app::App;
use crate::pane::Pane;

/// How long a stand-in, or an overlay nothing will show, has to end.
const OVERLAY_END_WAIT: std::time::Duration = std::time::Duration::from_millis(250);

/// What a top overlay launches from: [`crate::pane::Launch`]'s, owned.
pub(in crate::app) struct OverlayLaunch {
    pub(super) cmd: String,
    pub(super) rows: u16,
    pub(super) cols: u16,
    pub(super) cwd: std::path::PathBuf,
    pub(super) context_path: std::path::PathBuf,
    pub(super) project_env: Vec<(String, String)>,
}

/// A top overlay's pane, launched on a worker once spyc's pin is made, and
/// the token its stand-in keeps.
pub(in crate::app) struct OverlayStart {
    alive: std::sync::Weak<()>,
    pane: anyhow::Result<Pane>,
}

/// A top overlay's program, launched: the one launch here.
pub(super) fn launch_overlay(
    launch: &OverlayLaunch,
    wake: crate::pane::PaneWake,
) -> anyhow::Result<Pane> {
    Pane::launch(
        crate::pane::Launch {
            command: &launch.cmd,
            rows: launch.rows,
            cols: launch.cols,
            cwd: &launch.cwd,
            context_path: &launch.context_path,
            extra_env: &[],
            project_env: &launch.project_env,
            ssh_agent: None,
            jar: None,
            record: None,
            record_process: None,
        },
        wake,
    )
}

impl App {
    /// A top overlay while spyc's pin isn't ready, which is never made on the
    /// loop: a stand-in at once, while a worker makes the pin and then
    /// launches the overlay's program, which takes the stand-in's place when
    /// it lands ([`Self::apply_overlay_starts`]). An overlay closed meanwhile
    /// starts nothing.
    pub(super) fn start_overlay_off_the_loop(
        &mut self,
        launch: OverlayLaunch,
        wake: crate::pane::PaneWake,
    ) {
        let size = (launch.rows, launch.cols);
        let note = "Pinning spyc's own binary, then starting this…";
        let mut stand_in = match Pane::standing_in(
            crate::pane::jar::starting(note, None, size),
            true,
            size,
            wake.clone(),
        ) {
            Ok(pane) => pane,
            Err(e) => return self.state.flash_error(format!("spawn: {e:#}")),
        };
        let alive = crate::app::landing::keep_alive(&mut stand_in.host);
        let again = alive.clone();
        let results = self
            .runtime
            .project()
            .overlay_starts
            .sender_waking(self.loop_waker(crate::app::Wake::PaneStart));
        crate::app::landing::spawn_worker(
            results,
            move || {
                let pane = crate::pane::ensure_pinned()
                    .and_then(|()| crate::app::landing::still_wanted(&alive))
                    .and_then(|()| launch_overlay(&launch, wake));
                OverlayStart { alive, pane }
            },
            move |panic| OverlayStart {
                alive: again,
                pane: Err(anyhow::anyhow!("the overlay's start stopped: {panic}")),
            },
        );
        self.install_overlay_pty(stand_in);
    }

    /// Put each landed overlay in its stand-in's place, in the project in
    /// view; one whose stand-in is gone is ended. Whether any landed.
    pub(crate) fn apply_overlay_starts(&mut self) -> bool {
        let landed = self.runtime.project_mut().overlay_starts.drain();
        let any = !landed.is_empty();
        for OverlayStart { alive, pane } in landed {
            let token = alive.upgrade();
            let project = self.runtime.project_mut();
            let slot = [&mut project.top_overlay, &mut project.top_overlay_right]
                .into_iter()
                .find(|slot| {
                    slot.as_ref()
                        .zip(token.as_ref())
                        .is_some_and(|(stand_in, t)| stand_in.host.stands_in_for(t))
                });
            match (slot, pane) {
                (Some(slot), Ok(pane)) => {
                    if let Some(stand_in) = slot.replace(pane) {
                        stand_in.shutdown_detached(OVERLAY_END_WAIT);
                    }
                }
                (Some(_), Err(e)) => self.state.flash_error(format!("spawn: {e:#}")),
                (None, Ok(pane)) => pane.shutdown_detached(OVERLAY_END_WAIT),
                (None, Err(_)) => {}
            }
        }
        any
    }
}
