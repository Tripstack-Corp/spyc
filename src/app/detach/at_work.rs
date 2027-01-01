//! What the user does while a `^d` or `:upgrade` waits for a start
//! (`start_wait`), and until it has left. It goes on by itself only for a user
//! who did nothing meanwhile: a key, a paste or a click taken since they asked
//! says they are back at work, so spyc stays, says what has started and how to
//! ask again, and the wait is over. `Esc` and `^c` stop the wait, and `^d` in
//! the list asks again; a key let go of says nothing, nor does the mouse but
//! for a button pressed ([`says_nothing`]).
//!
//! Nothing typed is lost to a handover the wait began. One read and not yet
//! taken holds it back a pass ([`App::input_waits`]). While the session's own
//! jar starts, input is kept ([`App::keeps_input`]) rather than dropped as for a
//! `^d` just typed, and stops that start; once spyc stays the loop takes it, in
//! order. The jar's worker, its jar running, asks before it lets go of it
//! ([`JarRuns`]), and the loop answers at the top of a pass, where it leaves or
//! stays at once ([`App::settle_jar_that_runs`]): input read after that look,
//! until the terminal is given back, is all that can miss its program.
//!
//! Another spyc's request that waited is refused the same way, to be asked
//! again: nobody at this terminal asked for it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};

use super::super::route::InputSink;
use super::super::{App, Mode};
use super::{Handover, Leaving};

/// What the user did since they asked, and what a wait began.
#[derive(Default)]
pub(in crate::app) struct AtWork {
    /// The keys, pastes and clicks taken that weren't a wait's own.
    typed: u64,
    /// `typed` when the user last asked.
    asked_at: u64,
    /// The `^d` or `:upgrade` a wait's end began, with what it waited for,
    /// until spyc leaves or stays.
    begun: Option<(Leaving, String)>,
    /// What was typed while the session's own jar started, oldest first.
    kept: Vec<Event>,
    /// The session's own jar runs, and its worker waits for the loop's word.
    runs: Option<JarRuns>,
    /// Why spyc stayed, said once what was typed has been taken.
    says: Option<String>,
    /// That names `^d` as what detaches now.
    names_ctrl_d: bool,
    /// The key that stopped a wait last, until it is let go or another is
    /// pressed: held down, it repeats.
    stopped_by: Option<KeyCode>,
}

/// A session's own jar that runs, for a `^d` a wait began: the handover to it,
/// and the word its worker waits for before it lets go of the jar.
pub(in crate::app) struct JarRuns {
    pub(super) handover: Handover,
    pub(super) go: Arc<AtomicBool>,
}

/// Whether `key` stops a wait: `Esc` or `^c`, pressed.
pub(super) fn stops(key: &KeyEvent) -> bool {
    key.kind != KeyEventKind::Release
        && match key.code {
            KeyCode::Esc => key.modifiers.is_empty(),
            KeyCode::Char('c') => key.modifiers == KeyModifiers::CONTROL,
            _ => false,
        }
}

/// Whether `key` is `^d`.
fn is_ctrl_d(key: &KeyEvent) -> bool {
    key.code == KeyCode::Char('d') && key.modifiers == KeyModifiers::CONTROL
}

/// Whether `ev` says nothing of the user being at work: the wheel, a drag or a
/// button let go of. The button pressed first says it.
pub const fn says_nothing(ev: &Event) -> bool {
    matches!(ev, Event::Mouse(m) if !matches!(m.kind, MouseEventKind::Down(_)))
}

impl App {
    /// Whether an input was read and the loop hasn't taken it yet, or has kept
    /// it.
    pub(super) fn input_waits(&self) -> bool {
        !self.runtime.handover_state.at_work.kept.is_empty()
            || self.runtime.inputs_read.load(Ordering::SeqCst) > self.runtime.inputs_handled
    }

    /// The user asks now: what they did before says nothing.
    pub(super) const fn asks_now(&mut self) {
        let at_work = &mut self.runtime.handover_state.at_work;
        at_work.asked_at = at_work.typed;
    }

    /// How much the user has done, for [`Self::typed_since`].
    pub(super) const fn typed_so_far(&self) -> u64 {
        self.runtime.handover_state.at_work.typed
    }

    /// Whether the user has done anything since `then`.
    pub(super) const fn typed_since(&self, then: u64) -> bool {
        self.typed_so_far() > then
    }

    /// Whether the user has done anything since they asked.
    pub(super) const fn at_work(&self) -> bool {
        self.typed_since(self.runtime.handover_state.at_work.asked_at)
    }

    /// A key, or a paste or the mouse (`None`), is taken: whether it is the
    /// wait's and goes no further. Any other says the user is at work, which
    /// calls off what a wait's end has just begun.
    pub(super) fn takes_for_the_wait(&mut self, key: Option<&KeyEvent>) -> bool {
        let stopped_by = &mut self.runtime.handover_state.at_work.stopped_by;
        if let Some(key) = key.filter(|k| k.kind == KeyEventKind::Release) {
            if *stopped_by == Some(key.code) {
                *stopped_by = None;
            }
            return false;
        }
        if key.is_some_and(|k| k.kind == KeyEventKind::Repeat && *stopped_by == Some(k.code)) {
            return true;
        }
        *stopped_by = None;
        if let Some(key) = key.filter(|key| self.gives_up_start_wait(key)) {
            self.runtime.handover_state.at_work.stopped_by = Some(key.code);
            // The program had no press, so it is sent no release.
            self.took_key(key.code);
            return true;
        }
        if key.is_some_and(is_ctrl_d) && matches!(self.keys_go_to(), InputSink::Resolver) {
            return false;
        }
        self.runtime.handover_state.at_work.typed += 1;
        let unread = self.ends_read_wait().map(|what| (Leaving::Detach, what));
        if let Some((leaving, what)) = self.call_off().or(unread) {
            self.stays_at_work(leaving, &what);
        }
        false
    }

    /// Whether a key held down may stop what a wait is at, or has: its repeats
    /// are then to be told from a key pressed for the program.
    pub(in crate::app) const fn a_held_key_may_stop_it(&self) -> bool {
        let stopped_by = self.runtime.handover_state.at_work.stopped_by;
        self.awaits_reads() || self.a_wait_began_it() || stopped_by.is_some()
    }

    /// The `leaving` that waited for `what` goes on.
    pub(super) fn begun_by_the_wait(&mut self, leaving: Leaving, what: String) {
        self.runtime.handover_state.at_work.begun = Some((leaving, what));
    }

    /// Whether a wait's end began the `^d` or `:upgrade` under way.
    pub(super) const fn a_wait_began_it(&self) -> bool {
        self.runtime.handover_state.at_work.begun.is_some()
    }

    /// Which of them it was.
    pub(super) fn began(&self) -> Option<Leaving> {
        let begun = self.runtime.handover_state.at_work.begun.as_ref();
        begun.map(|(leaving, _)| *leaving)
    }

    /// Forget what a wait's end began, once nothing of it is under way.
    pub(super) fn forget_what_ended(&mut self) {
        let state = &self.runtime.handover_state;
        let under_way =
            state.asked || state.starting || self.runtime.upgrade_pending || self.state.should_quit;
        if !under_way {
            self.runtime.handover_state.at_work.begun = None;
        }
    }

    /// Call off the `^d` or `:upgrade` a wait's end began, nothing of it done
    /// yet: which it was, and what it waited for.
    pub(super) fn call_off(&mut self) -> Option<(Leaving, String)> {
        let begun = self.runtime.handover_state.at_work.begun.take()?;
        self.runtime.handover_state.asked = false;
        self.runtime.upgrade_pending = false;
        self.withdraw_agreement();
        self.not_taken("its user is at work there, so it stays");
        Some(begun)
    }

    /// spyc stays, the user at work as `what` was ready: said once what they
    /// typed has been taken.
    pub(super) fn stays_at_work(&mut self, leaving: Leaving, what: &str) {
        let (verb, key) = (leaving.verb(), leaving.key());
        // What to do comes first, where a long name can't push it off.
        self.stays_saying(format!(
            "{verb}: you're at work, so spyc stays ({key} to go now): {what}"
        ));
        self.runtime.handover_state.at_work.names_ctrl_d = leaving == Leaving::Detach;
    }

    /// Say `said` once what was typed has been taken.
    pub(super) fn stays_saying(&mut self, said: String) {
        let at_work = &mut self.runtime.handover_state.at_work;
        (at_work.says, at_work.names_ctrl_d) = (Some(said), false);
    }

    /// A handover asked for since: that spyc stayed before is said no more.
    pub(super) fn says_no_more(&mut self) {
        self.runtime.handover_state.at_work.says = None;
    }

    /// Say why spyc stayed, once nothing typed waits and no prompt is open.
    /// Whether it did.
    pub(super) fn say_why_it_stayed(&mut self) -> bool {
        if self.runtime.handover_state.at_work.says.is_none()
            || self.input_waits()
            || !matches!(self.state.mode, Mode::Normal)
        {
            return false;
        }
        let said = self.runtime.handover_state.at_work.says.take();
        said.is_some_and(|said| {
            if self.runtime.handover_state.at_work.names_ctrl_d {
                self.offer_one_ctrl_d(said);
            } else {
                self.state.flash_info(said);
            }
            true
        })
    }

    /// Whether `ev`, read while the session's own jar starts for a `^d` a wait
    /// began, is kept for the loop to take once spyc stays: it stops that
    /// start. `Esc` and `^c` stop it too and go no further, nor does a `^d` in
    /// the list, unless the start is slow and says that `^d` stops it.
    pub(in crate::app) fn keeps_input(&mut self, ev: &Event) -> bool {
        if !self.runtime.handover_state.starting || !self.a_wait_began_it() {
            return false;
        }
        let first = self.runtime.handover_state.at_work.kept.is_empty();
        if first && says_nothing(ev) {
            return true;
        }
        if first && let Event::Key(key) = ev {
            let slow = self.runtime.handover_state.slow;
            if key.kind == KeyEventKind::Release {
                return true;
            }
            if stops(key) || (slow && is_ctrl_d(key)) {
                self.runtime.handover_state.at_work.stopped_by = Some(key.code);
                self.stop_the_start();
                return true;
            }
            if is_ctrl_d(key) && matches!(self.keys_go_to(), InputSink::Resolver) {
                return true;
            }
        }
        // It is taken later, and counted then.
        self.runtime.inputs_handled -= 1;
        self.runtime.handover_state.at_work.kept.push(ev.clone());
        self.stop_the_start();
        true
    }

    /// Whether what a wait began was stopped as the session's own jar started,
    /// so it isn't tried under another name.
    pub(super) fn typed_as_it_started(&self) -> bool {
        self.a_wait_began_it() && self.runtime.handover_state.stop.load(Ordering::SeqCst)
    }

    /// Have the session's own jar's worker end that jar: spyc stays.
    fn stop_the_start(&mut self) {
        (self.runtime.handover_state.stop).store(true, Ordering::SeqCst);
        self.state
            .flash_progress("detach: stopping; the session's jar is ended");
    }

    /// What was kept, once nothing holds it, for the loop to take in order.
    pub(in crate::app) fn take_kept_input(&mut self) -> Vec<Event> {
        if self.runtime.handover_state.held() {
            return Vec::new();
        }
        std::mem::take(&mut self.runtime.handover_state.at_work.kept)
    }

    /// The handover a wait began stays, its start failed for `why` or stopped,
    /// `unsaved` said after it: whether what is to be said is.
    pub(super) fn stays_after_the_wait(&mut self, unsaved: &str) -> bool {
        let stopped = self.runtime.handover_state.stop.load(Ordering::SeqCst);
        self.runtime.handover_state.at_work.runs = None;
        let Some((leaving, what)) = self.runtime.handover_state.at_work.begun.take() else {
            return false;
        };
        if !stopped {
            return false;
        }
        if self.runtime.handover_state.at_work.kept.is_empty() {
            let verb = leaving.verb();
            self.stays_saying(format!("{verb}: stopped; spyc stays{unsaved}"));
        } else {
            self.stays_at_work(leaving, &format!("{what}{unsaved}"));
        }
        true
    }

    /// The session's own jar runs, for a `^d` a wait began: the loop looks once
    /// more at the top of its next pass.
    pub(super) fn jar_runs(&mut self, runs: JarRuns) {
        self.runtime.handover_state.at_work.runs = Some(runs);
    }

    /// The last look at what was typed, with the session's own jar running and
    /// nothing let go: with none the loop leaves at once, and with any that jar
    /// is ended and spyc stays.
    pub(in crate::app) fn settle_jar_that_runs(&mut self) {
        let Some(JarRuns { handover, go }) = self.runtime.handover_state.at_work.runs.take() else {
            return;
        };
        if self.input_waits() || self.runtime.handover_state.stop.load(Ordering::SeqCst) {
            self.stop_the_start();
            return;
        }
        go.store(true, Ordering::SeqCst);
        self.leave_for(handover);
    }

    /// The same look for an `:upgrade` in place a wait began, saved and not yet
    /// left: with anything typed it stays, saved again as this spyc's.
    pub(in crate::app) fn settle_upgrade_in_place(&mut self) {
        let in_place = (self.runtime.handover_state.handover.as_ref()).is_some_and(|h| h.in_place);
        if !in_place || !self.a_wait_began_it() || !self.input_waits() {
            return;
        }
        self.stay_after_all();
        if let Some((leaving, what)) = self.call_off() {
            self.stays_at_work(leaving, &what);
        }
    }
}
