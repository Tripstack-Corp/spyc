//! The notice that tabs wait for a slow `spyc-jar` (#1926). The first jar of a
//! session waits for the store to run spyc's own copy of `spyc-jar` once, for
//! as long as that takes: no clock says a binary is broken. When a tab or a
//! `!` command has been held by it for a minute since the store began, spyc
//! says so, once a session, and waits on.

use std::time::{Duration, Instant};

use super::super::App;
use super::super::run::RunCtx;
use super::super::scheduler::Deadline;

/// How long the store has before spyc says that a start waits for it. It ends
/// no start; a `^d` that waits for one waits as long (`detach::start_wait`).
pub(in crate::app) const STORE_NOTICE_AFTER: Duration = Duration::from_secs(60);

/// What to do about the store's wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Notice {
    /// Nothing waits, or it was said.
    Nothing,
    /// Look again after this long.
    In(Duration),
    /// Say it now.
    Say,
}

/// The notice due for a store at work for `worked` (`None` when it isn't) that
/// a start `waits` on.
fn notice(worked: Option<Duration>, waits: bool, said: bool) -> Notice {
    let Some(worked) = worked.filter(|_| waits && !said) else {
        return Notice::Nothing;
    };
    match STORE_NOTICE_AFTER.checked_sub(worked) {
        Some(left) if !left.is_zero() => Notice::In(left),
        _ => Notice::Say,
    }
}

impl App {
    /// Say, once, that starts wait for a slow `spyc-jar`; arms the look's
    /// deadline while one may have to be said. Whether it said it.
    pub(in crate::app) fn settle_store_wait(&mut self, now: Instant, ctx: &mut RunCtx) -> bool {
        ctx.scheduler.disarm(Deadline::StoreNotice);
        let runtime = &self.runtime;
        let waits = runtime.pane_starts.awaited() + runtime.capture_starts.awaited() > 0;
        let worked = crate::pane::jar::store::waited_on_since()
            .map(|since| now.saturating_duration_since(since));
        match notice(worked, waits, runtime.jar_upgrades.store_wait_said) {
            Notice::Nothing => false,
            Notice::In(left) => {
                ctx.scheduler.arm(Deadline::StoreNotice, now + left);
                false
            }
            Notice::Say => self.say_slow_store(),
        }
    }

    /// It waits while an error shows. Whether it said it now.
    fn say_slow_store(&mut self) -> bool {
        if self.state.error_shows() {
            return false;
        }
        self.runtime.jar_upgrades.store_wait_said = true;
        self.state.flash_info(format!(
            "spyc-jar hasn't started after {} s: tabs and ! commands wait for it, and start once it does",
            STORE_NOTICE_AFTER.as_secs()
        ));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1926: said only while a start waits on a store that is at work, once,
    /// and not before its time.
    #[test]
    fn a_slow_store_is_said_once_and_only_to_a_start_that_waits() {
        let due = Some(STORE_NOTICE_AFTER);
        let left = Duration::from_millis(1);
        let early = STORE_NOTICE_AFTER.checked_sub(left);
        assert_eq!(notice(early, true, false), Notice::In(left));
        assert_eq!(notice(due, true, false), Notice::Say);
        assert_eq!(notice(due, true, true), Notice::Nothing);
        assert_eq!(notice(due, false, false), Notice::Nothing);
        assert_eq!(notice(None, true, false), Notice::Nothing);
    }

    /// It comes once the error has gone, not in its place.
    #[test]
    fn a_slow_store_takes_no_errors_place() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        app.state.flash_error("not put: File too large");
        assert!(!app.say_slow_store());
        assert_eq!(app.flash_text(), Some("not put: File too large"));
        app.state.flash = None;
        assert!(app.say_slow_store());
        assert!(app.runtime.jar_upgrades.store_wait_said);
    }
}
