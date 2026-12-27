//! What the random orders found: each the shortest order that broke a promise.

use super::moves::Move::*;
use super::shrink::holds;

/// A line pasted at a claude waits until it asks for paste marks, and is read
/// once, also as its tab is taken back or handed over.
#[test]
fn a_line_pasted_at_a_claude_is_read_once() {
    holds(&[OpenClaude, Paste, Type]);
    holds(&[OpenClaude, Lapse, Paste, Type]);
    holds(&[OpenClaude, Paste, Upgrade, Paste]);
}

/// A tab closed after its jar let spyc go and before spyc saw it: its program
/// runs on with nothing naming it, and the user is told only that the tab closed.
#[test]
fn a_tab_closed_as_its_lease_ends_ends_its_program() {
    holds(&[Open, Lapse, Close]);
    holds(&[Open, Lapse, CloseProject]);
}

/// A project closed while a tab of it was starting, then reopened: its save named
/// no program, so the tab could never be started again, though its start had
/// ended. It is opened again once what that start began is known.
#[test]
fn a_project_closed_as_its_tab_starts_reopens_with_the_tab_running() {
    holds(&[Hold, Open, CloseProject, Reopen, Release, Reopen]);
    holds(&[Hold, OpenClaude, CloseProject, Release, Reopen, Detach]);
    holds(&[
        Hold,
        OpenClaude,
        Close,
        Release,
        Hold,
        OpenClaude,
        Type,
        CloseProject,
        OpenClaude,
        Reopen,
        Release,
        Reopen,
    ]);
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
fn an_upgrade_as_a_tab_whose_program_has_ended_is_taken_back_starts_nothing() {
    holds(&[OpenStubborn, Upgrade, Hold, Lapse, Killed, Type, Upgrade]);
}

/// A claude started again and made a task before its `/resume` was typed: brought
/// back, it was never typed it, and nothing said so.
#[test]
fn a_claude_made_a_task_before_its_resume_is_typed_still_gets_it() {
    holds(&[
        OpenClaude,
        Restart,
        ToTask,
        ToPane,
        ResumeTyped,
        NextProject,
    ]);
    holds(&[
        OpenClaude,
        Restart,
        ToTask,
        Fg,
        Bg,
        ToPane,
        ResumeTyped,
        NextProject,
    ]);
    holds(&[
        OpenClaude,
        Restart,
        Lapse,
        ToTask,
        ToPane,
        ResumeTyped,
        NextProject,
    ]);
}

/// A claude made a task and a tab again is still in the conversation spyc knew: it
/// was started fresh by the next `^a R`.
#[test]
fn a_claude_that_was_a_task_restarts_in_its_conversation() {
    holds(&[OpenClaude, Restart, ToTask, ToPane, Restart, ResumeTyped]);
    holds(&[
        OpenClaude,
        Restart,
        ResumeTyped,
        ToTask,
        ToPane,
        Restart,
        ResumeTyped,
    ]);
}

/// A handover types a task nothing, so it says what to type.
#[test]
fn a_handover_says_that_a_task_s_claude_is_still_to_be_resumed() {
    holds(&[OpenClaude, Restart, ToTask, Upgrade, ToPane, NextProject]);
    holds(&[
        OpenClaude,
        Restart,
        ToTask,
        Fg,
        Upgrade,
        ToPane,
        NextProject,
    ]);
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

/// The same for a claude started again as its closed project reopens: its save
/// names the jar it had, which has gone.
#[test]
fn an_upgrade_in_place_waits_for_the_resume_of_a_reopened_claude() {
    holds(&[OpenClaude, Detach, CloseProject, Hold, Reopen, Upgrade]);
}

/// A stopped program whose jar is killed: a hangup doesn't wake it on macOS, so
/// it runs on there, and nothing starts beside it.
#[test]
fn a_stopped_program_whose_jar_is_killed_is_never_started_beside() {
    holds(&[
        Open,
        CtrlZ,
        JarKilled,
        NextProject,
        NextProject,
        Restart,
        Restart,
    ]);
    holds(&[
        Open,
        CtrlZ,
        RestartJarDies,
        NextProject,
        NextProject,
        Restart,
    ]);
}
