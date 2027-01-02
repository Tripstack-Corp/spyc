//! The debounced autosave: the session saved a moment after each change, so
//! a crash loses at most that moment, and saved now where a step needs it
//! saved before it goes on ([`App::autosave_now`]). The debounced one is
//! written on a worker (`autosave_worker.rs`), and counts as saved or failed
//! once it has landed.
//!
//! What changed while an autosave was under way is saved as that one lands,
//! whatever is left of its debounce (#2704): on a slow disk it is late enough.
//! One save follows so, and what changes during it waits for a debounce from
//! its landing, so a session that always changes isn't saved without a rest.
//!
//! A save that fails (a full disk, a state directory that can't be written)
//! leaves the saved session behind the screen (#2100). It is said once, with
//! its cause, and tried again though nothing changes: after the debounce,
//! then after twice as long each time, to a minute, so a full disk isn't met
//! with a save every two seconds. A change is tried within the debounce
//! whatever the wait has grown to. The step that saved may say the failure
//! with its own outcome ([`App::say_unsaved`]); any other is flashed by the
//! loop's next [`App::settle_autosave`].
//!
//! A save due while the session is out of this spyc's hands is held back: it
//! is neither saved nor failed, so its change is still one to save if the
//! session stays.

use std::time::{Duration, Instant};

use super::super::{App, Deadline, RunCtx};

/// Debounce window: persist this long after the last session-relevant change.
/// Bounds SIGKILL data loss to ~this window while coalescing bursts of
/// navigation / tab churn — short enough to be recovery-sufficient, long enough
/// not to write on every keystroke.
const AUTOSAVE_DEBOUNCE: Duration = Duration::from_secs(2);

/// The longest wait between two tries of a save that keeps failing.
const LONGEST_RETRY: Duration = Duration::from_secs(60);

/// What was last saved and when the next save is due: clock values and a
/// fingerprint, so `Runtime`'s, never the pure Model's.
#[derive(Default)]
pub(in crate::app) struct Autosave {
    /// Fingerprint of the session-relevant state at the last successful save,
    /// so [`App::settle_autosave`] re-saves only on a genuine change (a clean
    /// session arms nothing → idle stays 0 dps).
    last_saved_fp: Option<u64>,
    /// The armed `Deadline::Autosave` fire instant: the end of the debounce
    /// window, or a failed save's next try. `Some` only while there is
    /// something to save.
    pub(in crate::app) due: Option<Instant>,
    /// A tab's, capture's or task's start has landed since the last save, so
    /// what changed is saved as soon as no start is under way, not at the
    /// debounce (#2539).
    pub(in crate::app) start_landed: bool,
    /// The fingerprint the autosave in flight writes.
    pub(super) writing: Option<u64>,
    /// Whether the autosave in flight is one that [`Next::Follows`].
    pub(super) following: bool,
    /// What an autosave that has just landed leaves to the pass that takes it
    /// in.
    pub(super) next: Option<Next>,
    failing: Option<Failing>,
    /// What a quit saved, for its teardown to say more in
    /// (`App::save_what_a_quit_ended`).
    pub(in crate::app) at_quit: Option<Box<crate::state::sessions::Manifest>>,
    /// How many jars this spyc has taken back. A take-back marks its jar until
    /// a save lists it (#1793), so each is a change the next autosave writes,
    /// though nothing the session lists has changed.
    pub(in crate::app) jar_takes: u64,
}

/// When what changed during an autosave that landed is saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Next {
    /// Now, right after it.
    Follows,
    /// After a debounce, it having followed another itself.
    Rests,
}

/// The saves of this session that have failed since one last worked.
struct Failing {
    /// What to tell the user: the last failure's cause, and that spyc tries
    /// again.
    why: String,
    /// Whether they have been told.
    said: bool,
    /// How long after the last failure the next try is.
    wait: Duration,
    /// The session's fingerprint in the save that failed.
    tried: u64,
}

impl Autosave {
    /// Whether a session whose fingerprint is `fp` is neither on disk nor
    /// being written.
    pub(super) fn lacks(&self, fp: u64) -> bool {
        match self.writing {
            Some(writing) => writing != fp,
            None => self.failing.is_some() || self.last_saved_fp != Some(fp),
        }
    }

    /// Set when the unsaved session, its fingerprint `fp`, is due, where that
    /// isn't the plain debounce: a failed save's next try, sooner if the
    /// session has changed since, at once when a start `landed` last, and as
    /// the autosave that just landed leaves it to be `next`.
    fn set_due(&mut self, fp: u64, landed: bool, next: Option<Next>, now: Instant) {
        if landed || next == Some(Next::Follows) {
            self.due = Some(now);
        } else if next == Some(Next::Rests) {
            self.due = Some(now + AUTOSAVE_DEBOUNCE);
        } else if let Some(failing) = &self.failing {
            self.due = if failing.tried == fp {
                self.due.or(Some(now + failing.wait))
            } else {
                let soon = now + AUTOSAVE_DEBOUNCE;
                Some(self.due.map_or(soon, |due| due.min(soon)))
            };
        }
    }
}

/// What `settle_autosave` should do this loop iteration — the pure half of the
/// debounce, unit-tested below.
#[derive(Debug, PartialEq, Eq)]
enum AutosaveAction {
    /// Nothing to persist (no restorable state, or unchanged since the last
    /// save): clear any pending save and disarm.
    Idle,
    /// A change is pending and no debounce is running yet: arm at this instant.
    Arm(Instant),
    /// The debounce window elapsed: persist now.
    Fire,
    /// A change is pending but the window hasn't elapsed: keep waiting.
    Wait,
}

/// Pure autosave debounce decision. `dirty` = there is restorable state whose
/// fingerprint differs from the last-saved one; `due` = the armed fire instant
/// (if any). Kept free of `self` so it's testable in isolation (the
/// `route.rs` / `focus.rs` pure-decision template).
fn autosave_action(dirty: bool, due: Option<Instant>, now: Instant) -> AutosaveAction {
    if !dirty {
        return AutosaveAction::Idle;
    }
    match due {
        None => AutosaveAction::Arm(now + AUTOSAVE_DEBOUNCE),
        Some(d) if now >= d => AutosaveAction::Fire,
        Some(_) => AutosaveAction::Wait,
    }
}

/// How long after a failed save to try again, the wait before it having been
/// `last`, if that was a retry's.
fn retry_wait(last: Option<Duration>) -> Duration {
    last.map_or(AUTOSAVE_DEBOUNCE, |last| (last * 2).min(LONGEST_RETRY))
}

impl App {
    /// Save now, silently, on disk before this returns, and count this save
    /// as the autosave's last. A restore that kept a jar for a later restore
    /// saves so before it says it did (#2340), and a handover that stays, or
    /// let something go, saves so what is left. Whether it saved: when not,
    /// the autosave tries again, and [`Self::say_unsaved`] has the cause.
    pub(in crate::app) fn autosave_now(&mut self) -> bool {
        if self.autosave_held() {
            return false;
        }
        let manifest = self.build_manifest();
        match crate::state::sessions::save_session(&manifest) {
            Ok(()) => {
                self.note_session_saved();
                self.listed_in_a_save(&manifest);
                true
            }
            Err(e) => {
                let tried = self.session_fingerprint();
                self.runtime.autosave.due = None;
                self.note_autosave_failed(&e, tried);
                false
            }
        }
    }

    /// Whether the session is out of this spyc's hands, so a save now is held
    /// back: its change is due again if the session stays.
    pub(super) fn autosave_held(&mut self) -> bool {
        let held = self.session_out_of_hand();
        if held {
            // jar_adopt's autosave-during-^d test waits for this line.
            crate::spyc_debug!("autosave held: the session is out of this spyc's hands");
            self.runtime.autosave.due = None;
            self.runtime.autosave.start_landed = false;
        }
        held
    }

    /// The session is on disk as it is now, a save waited for having put it
    /// there: the autosave has nothing to write until the next change.
    pub(in crate::app) fn note_session_saved(&mut self) {
        self.runtime.autosave.due = None;
        self.runtime.autosave.start_landed = false;
        self.runtime.autosave.next = None;
        let fp = self.session_fingerprint();
        self.note_saved(fp);
    }

    /// A save of the session with the fingerprint `fp` is on disk.
    pub(super) fn note_saved(&mut self, fp: u64) {
        self.runtime.autosave.last_saved_fp = Some(fp);
        if self.runtime.autosave.failing.take().is_some() {
            self.state
                .note_event("autosave: the session is saved again");
        }
    }

    /// A save of the session with the fingerprint `tried` failed: the next
    /// [`Self::settle_autosave`] sets when it is tried again.
    pub(super) fn note_autosave_failed(&mut self, e: &std::io::Error, tried: u64) {
        let dir = crate::state::sessions::sessions_dir()
            .map_or_default(|dir| crate::paths::display_tilde(&dir));
        crate::spyc_debug!("autosave failed: {dir}: {e:#}");
        // When it is tried again is the failure's to say.
        self.runtime.autosave.next = None;
        let before = self.runtime.autosave.failing.take();
        self.runtime.autosave.failing = Some(Failing {
            why: format!("couldn't save this session in {dir}: {e:#}; spyc tries again"),
            said: before.as_ref().is_some_and(|f| f.said),
            wait: retry_wait(before.map(|f| f.wait)),
            tried,
        });
    }

    /// Why this session isn't saved, when its last save failed, for a step
    /// to say with its own outcome: it isn't flashed again after that.
    pub(in crate::app) fn say_unsaved(&mut self) -> Option<String> {
        let failing = self.runtime.autosave.failing.as_mut()?;
        failing.said = true;
        Some(failing.why.clone())
    }

    /// The session's fingerprint, when it is worth saving and is neither on
    /// disk nor being written.
    ///
    /// A bare launch (no tabs, split or scope claims) never writes an empty
    /// session, which would take a picker slot. Once this spyc has saved
    /// its file, every change is saved, as quitting would save it, so the
    /// file never lists tabs or projects closed since.
    pub(super) fn unsaved(&mut self) -> Option<u64> {
        let worth_saving =
            self.has_restorable_state() || self.runtime.autosave.last_saved_fp.is_some();
        worth_saving
            .then(|| self.session_fingerprint())
            .filter(|fp| self.runtime.autosave.lacks(*fp))
    }

    /// Crash-sufficient autosave (PRE-recv settle). Debounce: a
    /// session-relevant change arms `Deadline::Autosave` `AUTOSAVE_DEBOUNCE`
    /// out; when it has passed, persist, on a worker (`autosave_worker`). A
    /// start that landed is saved without the wait, once no other is under way
    /// (#2539), and so is what changed during an autosave, once (#2704). A save that failed is due again after its wait. Only armed
    /// while there is something to save ⇒ a clean/idle session wakes nothing (0
    /// dps). Needs a redraw only when it flashes a failure.
    pub(crate) fn settle_autosave(&mut self, now: Instant, ctx: &mut RunCtx) {
        let unsaved = self.unsaved();
        let next = self.runtime.autosave.next.take();
        if let Some(fp) = unsaved {
            // Once the last start under way has landed, a burst of them is one
            // save.
            let landed = self.runtime.autosave.start_landed && !self.jar_start_pending();
            self.runtime.autosave.set_due(fp, landed, next, now);
        }
        match autosave_action(unsaved.is_some(), self.runtime.autosave.due, now) {
            AutosaveAction::Idle => {
                self.runtime.autosave.due = None;
                self.runtime.autosave.start_landed = false;
                if !self.autosave_in_flight() {
                    self.runtime.autosave.failing = None;
                }
            }
            AutosaveAction::Arm(when) => self.runtime.autosave.due = Some(when),
            AutosaveAction::Wait => {}
            // Its landing wakes the loop, which comes back here, still due.
            AutosaveAction::Fire if self.autosave_in_flight() => {}
            AutosaveAction::Fire => {
                // A test holds the save here, a jar being taken back not yet
                // listed (#1793).
                crate::pause::at("autosave");
                self.start_autosave();
                self.runtime.autosave.following = next == Some(Next::Follows);
            }
        }
        // A due that has passed waits for the autosave in flight, not a clock.
        match self.runtime.autosave.due {
            Some(due) if due > now => ctx.scheduler.arm(Deadline::Autosave, due),
            _ => ctx.scheduler.disarm(Deadline::Autosave),
        }
        if self
            .runtime
            .autosave
            .failing
            .as_ref()
            .is_some_and(|f| !f.said)
            && let Some(why) = self.say_unsaved()
        {
            self.state.flash_error(format!("autosave: {why}"));
            ctx.draw.mark(3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autosave_idle_when_not_dirty() {
        let now = RunCtx::for_test().last_refresh;
        // Not dirty ⇒ always Idle, even with a due already armed (a save just
        // landed / the change was reverted).
        assert_eq!(autosave_action(false, None, now), AutosaveAction::Idle);
        assert_eq!(autosave_action(false, Some(now), now), AutosaveAction::Idle);
    }

    #[test]
    fn autosave_arms_debounce_on_first_dirty() {
        let now = RunCtx::for_test().last_refresh;
        assert_eq!(
            autosave_action(true, None, now),
            AutosaveAction::Arm(now + AUTOSAVE_DEBOUNCE)
        );
    }

    #[test]
    fn autosave_waits_inside_window_then_fires_at_or_after_due() {
        let now = RunCtx::for_test().last_refresh;
        let due = now + Duration::from_secs(2);
        // Dirty + armed, window not elapsed ⇒ Wait.
        assert_eq!(autosave_action(true, Some(due), now), AutosaveAction::Wait);
        // Exactly at due ⇒ Fire (the predicate is `>=`).
        assert_eq!(autosave_action(true, Some(due), due), AutosaveAction::Fire);
        // Past due ⇒ Fire.
        assert_eq!(
            autosave_action(true, Some(due), due + Duration::from_millis(1)),
            AutosaveAction::Fire
        );
    }
}
