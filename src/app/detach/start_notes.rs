//! What `^d`'s session jar start tells the loop while it waits, and how the
//! user stops waiting (#1742): the start runs on a worker, so each note lands
//! as a [`Progress`] and the loop shows it, and the stop is a flag the worker
//! reads. A jar that hasn't answered after a few seconds is said so, with how
//! to stop; `^d` again then sets the flag, and the worker ends its own jar by
//! its pid.

use super::super::App;
use super::super::landing::Progress;
use super::{HandoverStart, SavedReleased, Started};

/// How often a worker whose jar runs looks for the loop's word.
const ASKS_AGAIN: std::time::Duration = std::time::Duration::from_millis(5);

/// What `^d`'s session jar's start tells the loop while it waits, and the
/// stop the loop sets when the user stops waiting (`^d` again).
pub(super) struct HandoverNotes {
    pub(super) waits: crate::fs::WakingSender<Progress<HandoverStart>>,
    pub(super) stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The handover's name, binary and save, for one the loop is asked about
    /// once its jar runs ([`Started::Asks`]).
    pub(super) asks: Option<(String, std::path::PathBuf, SavedReleased)>,
}

impl crate::pane::jar::session::StartNotes for HandoverNotes {
    fn waiting(&mut self) {
        let _ = self.waits.send(Progress::Waiting);
    }
    fn slow(&mut self, secs: u64) {
        let _ = self.waits.send(Progress::Slow(secs));
    }
    fn stopped(&mut self) -> bool {
        self.stop.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn keeps(&mut self) -> bool {
        let Some((name, exe, saved)) = self.asks.take() else {
            return true;
        };
        let go = std::sync::Arc::<std::sync::atomic::AtomicBool>::default();
        let _ = self.waits.send(Progress::Done(HandoverStart {
            name,
            exe,
            saved,
            started: Ok(Started::Asks(std::sync::Arc::clone(&go))),
        }));
        // The loop answers at the top of its next pass, whatever it finds.
        while !go.load(std::sync::atomic::Ordering::SeqCst) {
            if self.stopped() {
                return false;
            }
            std::thread::sleep(ASKS_AGAIN);
        }
        true
    }
}

impl App {
    /// Whether input is dropped while `^d`'s or a `:detach`'s session jar
    /// starts: the spyc it starts restores the session as saved, so nothing
    /// may change it meanwhile. The loop still draws and answers agents.
    /// `^d` stops a wait the status line has said is slow; before that it is
    /// dropped like any key. One pressed for such a wait may come once it has
    /// landed: the first input after, when it is `^d`, is dropped too, saying
    /// so, rather than detach the whole spyc (#2176). `key` is `None` for a
    /// paste or the mouse, either of which says the user has moved on.
    pub(in crate::app) fn input_held_for_handover(
        &mut self,
        key: Option<&crossterm::event::KeyEvent>,
    ) -> bool {
        let ctrl_d = key.is_some_and(|key| {
            key.code == crossterm::event::KeyCode::Char('d')
                && key
                    .modifiers
                    .contains(crossterm::event::KeyModifiers::CONTROL)
        });
        if !self.runtime.handover_state.held() {
            let released = key.is_some_and(|k| k.kind == crossterm::event::KeyEventKind::Release);
            let spent = !released
                && std::mem::take(&mut self.runtime.handover_state.spent_ctrl_d)
                && ctrl_d;
            if spent {
                self.state.flash_info(
                    "detach: that wait has ended, so ^d did nothing; ^d again detaches spyc",
                );
            }
            return spent || self.takes_for_the_wait(key);
        }
        if key.is_none_or(|k| k.kind != crossterm::event::KeyEventKind::Release) {
            self.runtime.handover_state.typed = true;
        }
        if self.runtime.handover_state.moving {
            self.drop_key_while_moving(ctrl_d);
        } else if self.runtime.handover_state.slow && ctrl_d {
            // The worker ends its own jar, by its pid, and lands as a `^d` that
            // stays.
            self.runtime
                .handover_state
                .stop
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.state
                .flash_progress("detach: stopping; the session's jar is ended");
        } else if !self
            .runtime
            .handover_state
            .stop
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            self.state
                .flash_progress("detach: starting the session's own jar; keys are dropped");
        }
        true
    }

    /// The start waits for another start: say so, and for the name a rename
    /// took.
    pub(super) fn note_handover_waiting(&mut self) {
        if self.runtime.handover_state.starting {
            let said = match self.handover_renamed() {
                Some((renamed, name)) => {
                    format!("detach: {renamed}waiting for another session's jar to start {name}'s")
                }
                None => "detach: waiting for another session's jar to start".into(),
            };
            self.state.flash_progress(said);
        }
    }

    /// The start's jar hasn't answered after `secs` s: say so, and that
    /// `^d` again stops waiting, which it does from now on.
    pub(super) fn note_handover_slow(&mut self, secs: u64) {
        if self.runtime.handover_state.starting {
            self.runtime.handover_state.slow = true;
            let (renamed, name) = self.handover_renamed().unwrap_or_else(|| {
                (
                    String::new(),
                    self.state.session_name.clone().unwrap_or_default(),
                )
            });
            self.state.flash_progress(format!(
                "detach: {renamed}{name}'s jar hasn't answered after {secs} s; ^d again stops waiting"
            ));
        }
    }
}
