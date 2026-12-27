//! An accepted `spyc/upgrade` is answered before spyc replaces itself
//! (#2697). The socket thread writes the answer, and the upgrade ends that
//! thread: begun first, it can leave the asker with a closed connection for a
//! yes. So the upgrade waits for the thread's word that the write has ended.
//! One that failed had no one to read it. A clock ends the wait too, so that
//! a socket thread that never says holds no upgrade up; it proves nothing, so
//! `:events` then says that the asker may not have its answer.

use std::time::{Duration, Instant};

use super::super::App;
use super::super::run::RunCtx;
use super::super::scheduler::Deadline;

/// How long an accepted upgrade waits for its answer to be written.
const WRITE_WAIT: Duration = Duration::from_secs(15);

/// The accepted `spyc/upgrade`s whose answer isn't known to be written, each
/// by its number, with when its wait ends.
#[derive(Default)]
pub struct AnswersDue(Vec<(u64, Instant)>);

impl App {
    /// The ask `ask` was accepted, its answer now the socket thread's to write.
    pub(super) fn await_upgrade_answer(&mut self, ask: u64) {
        let until = Instant::now() + WRITE_WAIT;
        let due = &mut self.runtime.handover_state.upgrade_answers.0;
        due.push((ask, until));
    }

    /// The socket thread's write of the answer to `ask` has ended, or failed
    /// as `unwritten` says. One refused waits for nothing.
    pub(in crate::app) fn upgrade_answered(&mut self, ask: u64, unwritten: Option<&str>) {
        let due = &mut self.runtime.handover_state.upgrade_answers.0;
        let Some(at) = due.iter().position(|(due, _)| *due == ask) else {
            return;
        };
        due.remove(at);
        if let Some(why) = unwritten {
            self.state.note_event(&format!(
                "spyc/upgrade: whoever asked has gone, or can't read the answer: {why}"
            ));
        }
    }

    /// Whether the pending upgrade may begin now: every ask spyc accepted has
    /// its answer, or has been waited for long enough.
    pub(super) fn upgrade_answers_written(&mut self, now: Instant) -> bool {
        let due = &mut self.runtime.handover_state.upgrade_answers.0;
        let waited = due.len();
        due.retain(|(_, until)| *until > now);
        let (waited, left) = (waited - due.len(), due.len());
        for _ in 0..waited {
            self.state.note_event(&format!(
                "spyc/upgrade: its answer wasn't known to be written after {} s, so whoever \
                 asked may not have it",
                WRITE_WAIT.as_secs()
            ));
        }
        left == 0
    }

    /// Wake to upgrade when the wait for an answer ends, while one is due.
    pub(in crate::app) fn settle_upgrade_answer(&self, ctx: &mut RunCtx) {
        ctx.scheduler.disarm(Deadline::UpgradeAnswer);
        let due = &self.runtime.handover_state.upgrade_answers.0;
        if let Some(until) = due.iter().map(|(_, until)| *until).min() {
            ctx.scheduler.arm(Deadline::UpgradeAnswer, until);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// spyc accepts `asks`: a moment before the first one's wait ends, and
    /// that end.
    fn asked(app: &mut App, asks: &[u64]) -> (Instant, Instant) {
        for ask in asks {
            app.await_upgrade_answer(*ask);
        }
        let (_, until) = app.runtime.handover_state.upgrade_answers.0[0];
        (until.checked_sub(Duration::from_secs(1)).unwrap(), until)
    }

    fn with_app(run: impl FnOnce(&mut App)) {
        let dir = tempfile::tempdir().unwrap();
        crate::state::with_state_root(dir.path(), || {
            run(&mut App::test_app(dir.path().to_path_buf()));
        });
    }

    /// Each ask accepted is waited for by its own number.
    #[test]
    fn an_upgrade_waits_for_the_answer_to_every_ask_it_accepted() {
        with_app(|app| {
            let (now, _) = asked(app, &[1, 2]);
            app.upgrade_answered(2, None);
            app.upgrade_answered(7, None);
            assert!(!app.upgrade_answers_written(now), "the first is unwritten");
            app.upgrade_answered(1, None);
            assert!(app.upgrade_answers_written(now));
            assert!(!said(app).contains("spyc/upgrade"), "{}", said(app));
        });
    }

    /// An asker that has gone is waited for no more, and one whose answer
    /// nothing is known of for a bounded time: `:events` says each.
    #[test]
    fn an_answer_that_may_not_have_arrived_is_said_and_holds_no_upgrade_up() {
        with_app(|app| {
            let (now, _) = asked(app, &[1]);
            app.upgrade_answered(1, Some("Broken pipe"));
            assert!(app.upgrade_answers_written(now), "its asker has gone");
            assert!(said(app).contains("Broken pipe"), "{}", said(app));
            let (now, until) = asked(app, &[2]);
            assert!(!app.upgrade_answers_written(now));
            assert!(!said(app).contains("may not have it"), "{}", said(app));
            assert!(app.upgrade_answers_written(until));
            assert!(said(app).contains("may not have it"), "{}", said(app));
        });
    }

    fn said(app: &mut App) -> String {
        let noted = app.state.events.take_pending();
        app.state.events.keep(noted);
        app.state.events.own_lines().join("\n")
    }
}
