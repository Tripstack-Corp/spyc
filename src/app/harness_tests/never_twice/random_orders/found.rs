//! What the random orders found that isn't mended: each the shortest order that
//! breaks a promise, red. `World::known` keeps them out of the draw; a mend
//! lifts its test's `ignore` and its line there.

use super::moves::Move::*;
use super::shrink::holds;

/// A tab closed after its jar let spyc go and before spyc saw it: its program
/// runs on with nothing naming it, and the user is told only that the tab closed.
#[test]
fn a_tab_closed_as_its_lease_ends_ends_its_program() {
    holds(&[Open, Lapse, Close]);
    holds(&[Open, Lapse, CloseProject]);
}

/// `^z` as a tab's jar has let spyc go and before spyc saw it: the signal is lost
/// with the connection, and the tab taken back is shown stopped as its program
/// runs.
#[test]
fn a_tab_stopped_as_its_lease_ends_is_shown_as_its_program_is() {
    holds(&[Open, Lapse, CtrlZ]);
}

/// A tab made a task after its program ended and before spyc saw it: the parser
/// has taken the end, so the task reads `Running` for good.
#[test]
fn a_tab_made_a_task_as_its_program_ends_is_a_task_that_ended() {
    holds(&[Open, Exits, ToTask]);
    holds(&[Open, Lapse, ToTask]);
}

/// A program that ends as its tab is taken back, an upgrade in place just then:
/// the save has the tab as starting, and the next spyc starts it again.
#[test]
#[ignore = "red until a tab saved as it is taken back comes back ended when its program has"]
fn an_upgrade_as_a_tab_whose_program_has_ended_is_taken_back_starts_nothing() {
    holds(&[OpenStubborn, Upgrade, Hold, Lapse, Killed, Type, Upgrade]);
}

/// A claude started again and made a task before its `/resume` was typed: brought
/// back, it is never typed it, and nothing says so.
#[test]
#[ignore = "red until a task keeps the /resume its claude waits for"]
fn a_claude_made_a_task_before_its_resume_is_typed_still_gets_it() {
    holds(&[OpenClaude, Restart, ToTask, ToPane]);
}

/// A claude started again and waiting for its `/resume`, whose jar let spyc go:
/// taken back, it was never typed it, and nothing said so.
#[test]
fn a_claude_whose_lease_ends_before_its_resume_is_typed_still_gets_it() {
    holds(&[
        OpenClaude,
        Restart,
        Lapse,
        NextProject,
        ResumeTyped,
        NextProject,
    ]);
}

/// A claude restarting as an upgrade in place is asked for: the upgrade waits
/// until its `/resume` is typed, or the next spyc would find it running and
/// type it none.
#[test]
fn an_upgrade_in_place_waits_for_the_resume_of_a_claude_that_restarts() {
    holds(&[OpenClaude, Detach, Hold, Restart, Upgrade]);
}
