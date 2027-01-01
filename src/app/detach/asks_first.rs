//! The first `^d` in the file list detaches nothing: it says what detaching
//! does and asks for a second one within [`ASKED_FOR`], as `Q` does (#2866).
//! After that the message goes and nothing has changed. Any other key, a paste
//! or a click says the user went on to something else, so it disarms the ask. A
//! key held down counts as `Q`'s does: its repeats are presses.
//!
//! Only one key alone asks: `^d`, or one the user bound to `detach` or to
//! `command detach`. `Space d` and a `:detach` typed out are no slip.
//! `^d` goes on at once, too, where a detach waits or is under way, so that it
//! means there what it always did, and where it would be refused. Where it would
//! lose something now, the question comes in place of the message: nobody is
//! asked twice.
//!
//! Where a message of spyc's names `^d` as the way to go on with a detach that
//! stayed (`at_work`), one is enough for as long as that message shows.

use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::super::run::RunCtx;
use super::super::scheduler::Deadline;
use super::super::{App, FlashMessage};
use super::{Leaving, says_nothing};

/// How long the second press is waited for: `Q`'s window.
const ASKED_FOR: Duration = Duration::from_secs(2);

/// The ask a second press answers, while there is one.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(in crate::app) struct DetachAsk(Option<Asked>);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Asked {
    /// What to press, for a terminal with no room for the rest.
    press: &'static str,
    /// The message, as flashed.
    said: String,
    /// When it lapses; `None` for as long as the message shows.
    until: Option<Instant>,
}

/// Whether `event` is something the user did.
fn acts(event: &Event) -> bool {
    match event {
        Event::Key(key) => key.kind != KeyEventKind::Release,
        Event::Paste(_) | Event::Mouse(_) => !says_nothing(event),
        _ => false,
    }
}

/// The message. What to press comes first, where a narrow terminal can't cut
/// it off.
fn ask_line(press: &str, tabs: usize) -> String {
    let runs = match tabs {
        0 => "spyc runs on, and spyc attach brings it back".into(),
        1 => "your tab keeps running, and spyc attach brings it back".into(),
        n => format!("your {n} tabs keep running, and spyc attach brings them back"),
    };
    format!("{press}: {runs}")
}

impl App {
    /// Whether `key`, which alone detaches, is a first press that only asks.
    /// `unseen` is the error it would push off before a frame has shown it:
    /// that one is shown instead, and the next press asks.
    pub(in crate::app) fn asks_before_detach(
        &mut self,
        key: KeyEvent,
        unseen: Option<FlashMessage>,
    ) -> bool {
        let DetachAsk(asked) = std::mem::take(&mut self.runtime.handover_state.ask);
        let now = Instant::now();
        if asked.is_some_and(|asked| asked.until.is_none_or(|until| now < until))
            || self.a_detach_is_under_way()
        {
            return false;
        }
        // The question comes now, or the message does: one that a wait puts off
        // may have nothing left to ask by its end. Only the detach itself
        // refuses, and says why.
        if self.runtime.own_jar.is_none() {
            if self.handover_refusal().is_some() {
                return false;
            }
            if !self.a_detach_would_wait() && self.a_handover_drops_something() {
                self.asks_anew(true);
                if self.asks_about_unwritten(Leaving::Detach) {
                    return true;
                }
            }
        }
        if let Some(unseen) = unseen {
            self.state.show_unseen(unseen);
            return true;
        }
        let ctrl_d = matches!(key.code, KeyCode::Char('d' | 'D'))
            && key.modifiers.contains(KeyModifiers::CONTROL);
        let press = if ctrl_d {
            "^d again to detach"
        } else {
            "press again to detach"
        };
        let said = ask_line(press, self.tabs_that_run_on());
        self.state.flash_info(said.clone());
        self.runtime.handover_state.ask = DetachAsk(Some(Asked {
            press,
            said,
            until: Some(now + ASKED_FOR),
        }));
        true
    }

    /// Whether a detach or an upgrade waits or has begun, where `^d` has a
    /// meaning of its own.
    fn a_detach_is_under_way(&self) -> bool {
        self.runtime.detach_pending
            || self.runtime.upgrade_pending
            || self.runtime.handover_state.asked
            || self.runtime.handover_state.held()
            || self.leaves_already().is_some()
    }

    /// Flash `said`, which names `^d` as what detaches: one is enough while it
    /// shows. Behind an error not shown yet it isn't said, and offers nothing.
    pub(super) fn offer_one_ctrl_d(&mut self, said: String) {
        self.state.flash_info(said.clone());
        if self.shows(&said) {
            self.runtime.handover_state.ask = DetachAsk(Some(Asked {
                press: "^d to detach",
                said,
                until: None,
            }));
        }
    }

    /// Whether the flash line shows `said`, alone or after what the key did
    /// first, as a question's `nothing copied; ` (`file_ops/asks.rs`).
    fn shows(&self, said: &str) -> bool {
        self.state
            .flash
            .as_ref()
            .is_some_and(|f| f.text.ends_with(said))
    }

    /// Take `event` with `take`; anything the user did but the press that asks
    /// disarms an ask from before it.
    pub(in crate::app) fn disarming_detach<T>(
        &mut self,
        event: Event,
        take: impl FnOnce(&mut Self, Event) -> T,
    ) -> T {
        let acts = acts(&event);
        let before = self.runtime.handover_state.ask.clone();
        let taken = take(self, event);
        if acts && self.runtime.handover_state.ask == before {
            self.forget_detach_ask();
        }
        taken
    }

    /// Drop the ask, its message with it. One that names `^d` stays for as long
    /// as its message does.
    pub(in crate::app) fn forget_detach_ask(&mut self) {
        let DetachAsk(Some(asked)) = std::mem::take(&mut self.runtime.handover_state.ask) else {
            return;
        };
        if self.shows(&asked.said) {
            if asked.until.is_some() {
                self.state.flash = None;
            } else {
                self.runtime.handover_state.ask = DetachAsk(Some(asked));
            }
        }
    }

    /// Settle what a detach waits for: a start, a program's reading, and the
    /// second `^d`. Whether there is anything to draw.
    pub(in crate::app) fn settle_waiting_detach(&mut self, now: Instant, ctx: &mut RunCtx) -> bool {
        self.settle_start_wait(now, ctx)
            | self.settle_read_wait(now, ctx)
            | self.settle_detach_ask(now, ctx)
    }

    /// Let the ask lapse once its time is up, its message with it, or as
    /// another takes the place of one that names `^d`. Whether there is
    /// anything to draw.
    fn settle_detach_ask(&mut self, now: Instant, ctx: &mut RunCtx) -> bool {
        ctx.scheduler.disarm(Deadline::DetachAsk);
        let DetachAsk(Some(asked)) = &self.runtime.handover_state.ask else {
            return false;
        };
        match asked.until {
            Some(until) if now < until => {
                ctx.scheduler.arm(Deadline::DetachAsk, until);
                false
            }
            until => {
                self.forget_detach_ask();
                until.is_some()
            }
        }
    }

    /// What a terminal too small for the message shows of the ask.
    pub(in crate::app) const fn detach_ask_notice(&self) -> Option<&'static str> {
        match &self.runtime.handover_state.ask {
            DetachAsk(Some(asked)) => Some(asked.press),
            DetachAsk(None) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `^d` after the time is up is a first one, whether or not the loop has
    /// let the ask lapse yet.
    #[test]
    fn a_late_second_press_asks_again() {
        let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        let tmp = tempfile::tempdir().unwrap();
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.state.session_name = Some("ANISE".into());
        for (since, asks) in [(ASKED_FOR, true), (Duration::ZERO, false)] {
            assert!(app.asks_before_detach(ctrl_d, None), "premise: the first");
            let ask = app.runtime.handover_state.ask.0.as_mut().unwrap();
            ask.until = ask.until.and_then(|until| until.checked_sub(since));
            assert_eq!(app.asks_before_detach(ctrl_d, None), asks, "{since:?} on");
            app.forget_detach_ask();
        }
    }

    /// The message goes with its time, and only the ask's own message does.
    #[test]
    fn an_ask_lapses_and_takes_its_message_along() {
        let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        for replaced in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.state.session_name = Some("ANISE".into());
            assert!(app.asks_before_detach(ctrl_d, None));
            let ask = &app.runtime.handover_state.ask.0;
            let until = ask.as_ref().and_then(|ask| ask.until).expect("it lapses");
            let mut ctx = RunCtx::for_test();
            let asked = until.checked_sub(ASKED_FOR).unwrap();
            assert!(!app.settle_detach_ask(asked, &mut ctx));
            assert_eq!(ctx.scheduler.at(Deadline::DetachAsk), Some(until));
            assert!(app.flash_text().is_some(), "gone too soon");
            if replaced {
                app.state.flash_info("copied 1 item");
            }
            assert!(app.settle_detach_ask(until, &mut ctx));
            assert_eq!(app.flash_text(), replaced.then_some("copied 1 item"));
            assert_eq!(app.detach_ask_notice(), None);
            assert_eq!(ctx.scheduler.at(Deadline::DetachAsk), None);
            assert!(app.asks_before_detach(ctrl_d, None), "it detached");
        }
    }
}
