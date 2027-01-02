//! What the random orders found: each the shortest order that broke a promise.

use crate::fork_lock::Fork as _;

use super::moves::Move::{self, *};
use super::shrink::{holds, play, played};
use super::world::{Slot, World, wait};

/// A claude stopped as soon as it has started had asked for paste marks: what is
/// pasted at it after an upgrade goes to it.
#[test]
fn a_line_pasted_at_a_claude_stopped_over_an_upgrade_goes_to_it() {
    holds(&[OpenClaude, CtrlZ, Upgrade, Paste]);
}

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

/// A claude started again, its spyc killed before it typed the `/resume`: the next
/// one took the jar back as if the claude were in its conversation, and said
/// nothing.
#[test]
fn a_claude_whose_spyc_is_killed_before_its_resume_is_typed_is_said_to_be_outside() {
    holds(&[OpenClaude, Restart, SpycKilled, NextProject]);
    holds(&[OpenClaude, Hold, Restart, Restart, SpycKilled]);
    holds(&[OpenClaude, Restart, SpycKilled, SpycKilled]);
}

/// One that was typed it is not.
#[test]
fn a_claude_back_in_its_conversation_is_not_said_to_be_outside() {
    holds(&[OpenClaude, SpycKilled, NextProject]);
    holds(&[OpenClaude, Restart, ResumeTyped, SpycKilled, NextProject]);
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

/// An upgrade asked for before a reopened claude's start has looked whether its
/// old jar has gone: what that start is can't be told yet, so the upgrade goes
/// ahead and may leave claude outside its conversation.
const BEFORE_IT_LOOKS: [Move; 7] = [
    OpenClaude,
    Detach,
    LateStart,
    CloseProject,
    Hold,
    Reopen,
    Upgrade,
];

/// Then spyc says which tab, and what to type there.
#[test]
fn an_upgrade_before_a_reopened_claude_s_start_looks_says_what_to_type() {
    let played = played(&BEFORE_IT_LOOKS);
    let named = (played.said.iter()).filter(|s| s.contains("/resume"));
    // Its label is the path it was run by, in the order's own directory.
    let named: Vec<_> = named.filter_map(|s| s.split_once("/slot0/")).collect();
    assert_eq!(named.len(), 2, "{:#?}", played.said);
    // The next spyc finds that it did.
    let found = "claude isn't in the conversation it was saved in: type /resume \
                 c1a0de00-0000-4000-8000-000000000000 there";
    assert!(named[1].1.contains(found), "{}", named[1].1);
    let (tab, said) = named[0];
    assert!(tab.starts_with("tab /"), "{tab}");
    assert_eq!(
        said,
        "claude may not resume its conversation: if so, type /resume \
         c1a0de00-0000-4000-8000-000000000000 there"
    );
    assert!(played.broke.is_none(), "{:?}", played.broke);
}

/// What breaks once `befalls` has been done to that claude's slot.
fn broke_after(befalls: impl FnOnce(&Slot)) -> String {
    let mut befalls = Some(befalls);
    let next = |world: &World, made: usize| {
        if made < BEFORE_IT_LOOKS.len() {
            return Some(BEFORE_IT_LOOKS[made]);
        }
        let slot = &world.slots[0];
        befalls.take().map(|befalls| {
            assert_eq!(slot.adrift, Some(slot.starts().len()), "premise");
            befalls(slot);
            NextProject
        })
    };
    play(next).broke.map_or_default(|b| b.promise)
}

/// What is typed or pasted at a tab before its program can have it goes there in the
/// end: a paste of lines at a tool that never asks for marks, and a line behind a
/// `/resume` still to be typed, its jar taken back meanwhile.
#[test]
fn what_is_held_for_a_program_goes_to_it_in_the_end() {
    holds(&[Hold, Open, Paste, Type, Release, Type]);
    holds(&[OpenClaude, RestartStops, SpycKilled, Lapse, Type]);
    holds(&[
        OpenClaude,
        RestartStops,
        Hold,
        SpycKilled,
        Type,
        Paste,
        Release,
    ]);
}

/// A refused `^a R` leaves the tab as it was, and one that failed once the program
/// had ended leaves a tab that starts again, whatever comes next.
#[test]
fn a_restart_refused_or_failed_leaves_a_tab_for_what_comes_next() {
    let next = [
        Restart, Upgrade, Detach, SpycKilled, Lapse, JarKilled, Exits, ToTask,
    ];
    for refused in [RestartRefused, RestartFails] {
        for next in next {
            holds(&[OpenClaude, refused, next, Restart, ResumeTyped, NextProject]);
        }
    }
    holds(&[Open, Type, RestartRefused, Type, Upgrade, Type]);
}

/// Such a claude is excused nothing else: not another's conversation, and not a
/// second program beside it.
#[test]
fn a_claude_left_outside_its_conversation_may_be_nothing_worse() {
    assert_eq!(broke_after(|_| {}), "", "premise: it is excused");
    let other = broke_after(|slot| {
        let heard = format!("heard.{}", slot.runs().unwrap());
        let line = format!("/resume {}\n", Slot::conversation(1));
        crate::fork_lock::append_file(slot.dir.join(heard), line).unwrap();
    });
    assert_eq!(other, "no other conversation");
    let mut second = None;
    let beside = broke_after(|slot| {
        let started = slot.starts().len();
        let child = std::process::Command::new(slot.dir.join("claude"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .fork_spawn();
        second = Some(child.unwrap());
        wait("the second program", || slot.starts().len() > started);
    });
    let mut second = second.expect("it was started");
    let _ = second.kill();
    second.wait().unwrap();
    assert_eq!(beside, "one program");
}

/// A line typed at a tab still starting is held, so an upgrade asks about it; with
/// a task in front, which has the keys, the answer goes once that is put back.
#[test]
fn an_upgrade_asks_about_a_line_a_starting_tab_holds_behind_a_task() {
    holds(&[Open, ToTask, Upgrade, Hold, OpenStubborn, Type, Fg, Upgrade]);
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

/// Another session's file names the tab by the id it had before its restart, and
/// the program of the restarted one ends, or its start fails: both sessions
/// restored one after the other, only one of them starts the tab.
#[test]
fn a_restarted_tab_that_ended_is_one_tab_in_both_sessions() {
    holds(&[Open, Copied, Restart, Exits, CopyRestored, CopyRestored]);
}

#[test]
fn a_tab_whose_restart_stopped_is_one_tab_in_both_sessions() {
    holds(&[
        OpenStubborn,
        Copied,
        RestartStops,
        CopyRestored,
        JarKilled,
        CopyRestored,
    ]);
}

/// The restarted tab's start fails, having begun nothing: the session that has the
/// id before starts the tab, and the one that has the new id takes that back.
#[test]
fn a_tab_whose_restart_never_began_is_one_tab_in_both_sessions() {
    holds(&[OpenFails, Copied, RestartFails, CopyRestored, CopyRestored]);
}

/// The same after more restarts that began nothing, each with a new id, and
/// after a restart that was refused.
#[test]
fn a_tab_whose_restarts_never_began_is_one_tab_in_both_sessions() {
    holds(&[
        OpenFails,
        Copied,
        RestartFails,
        RestartFails,
        RestartFails,
        CopyRestored,
        CopyRestored,
    ]);
    holds(&[
        OpenFails,
        Copied,
        RestartRefused,
        CopyRestored,
        CopyRestored,
    ]);
}

/// The same where a thread the restart needs wasn't to be had, whichever it is.
#[test]
fn a_tab_whose_restart_had_no_thread_is_one_tab_in_both_sessions() {
    for left in 0..6 {
        let restart = RestartWithThreads(left);
        holds(&[OpenFails, Copied, restart, CopyRestored, CopyRestored]);
        holds(&[
            Open,
            Copied,
            Exits,
            restart,
            SpycKilled,
            CopyRestored,
            CopyRestored,
        ]);
    }
}

/// The same with the tab's own session restored before the other.
#[test]
fn a_tab_whose_restart_never_began_is_started_once_its_own_session_first() {
    holds(&[
        OpenFails,
        Copied,
        RestartFails,
        SpycKilled,
        CopyRestored,
        CopyRestored,
    ]);
}

/// The same with a `^d` or an `:upgrade` in place of a crash, on either side of
/// the first restore.
#[test]
fn a_tab_whose_restart_never_began_is_one_tab_over_a_detach_and_an_upgrade() {
    for leaves in [Detach, Upgrade] {
        holds(&[
            OpenFails,
            Copied,
            RestartFails,
            leaves,
            CopyRestored,
            CopyRestored,
        ]);
        holds(&[
            OpenFails,
            Copied,
            RestartFails,
            CopyRestored,
            leaves,
            CopyRestored,
        ]);
    }
}

/// The restart that failed can be tried again, and starts the tab: the other
/// session then takes that back.
#[test]
fn a_tab_whose_restart_never_began_starts_again() {
    holds(&[
        OpenFails,
        Copied,
        RestartFails,
        Restart,
        CopyRestored,
        CopyRestored,
    ]);
}

/// An agent that had run and ended, its restart failed: both sessions name its
/// last program, and only one starts it again.
#[test]
fn an_agent_whose_restart_never_began_is_one_tab_in_both_sessions() {
    holds(&[
        OpenClaude,
        Copied,
        RestartFails,
        CopyRestored,
        Killed,
        CopyRestored,
        CopyRestored,
    ]);
}

/// The restarted tab is a task as its spyc is killed: the other session, which
/// names it by the id before, takes its program back.
#[test]
fn a_restarted_tab_made_a_task_isnt_started_by_the_other_session() {
    holds(&[Open, Copied, Restart, ToTask, CopyRestored]);
}

/// A tab made a task is a tab again after a crash, and is started again: a task's
/// record doesn't say which tab it was, and the other session still names that.
#[test]
fn a_tab_that_was_a_task_over_a_crash_is_one_tab_in_both_sessions() {
    for task in [
        &[ToTask, SpycKilled, ToPane][..],
        &[TaskAndBackOverACrash],
        &[TaskAndBack],
    ] {
        let order = |then: &[Move]| [&[OpenClaude, Copied], task, then].concat();
        holds(&order(&[Restart, CopyRestored]));
        holds(&order(&[CopyRestored, Restart, CopyRestored]));
        holds(&order(&[Restart, CopyRestored, CopyRestored]));
    }
}

/// Three sessions name the tab, one of them by the id it had before its restart,
/// and the spyc that restarted it closes it: the two others restored one after the
/// other, only one of them starts it.
#[test]
fn a_restarted_tab_closed_since_is_one_tab_in_the_two_other_sessions() {
    for restart in [Restart, RestartStops, RestartFails] {
        holds(&[
            OpenClaude,
            Copied,
            restart,
            CopiedAgain,
            Close,
            // Each is a save, the close being over.
            NextProject,
            NextProject,
            CopyRestored,
            CopyRestored,
        ]);
    }
}
