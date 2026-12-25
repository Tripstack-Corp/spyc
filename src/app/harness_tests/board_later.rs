//! The board's `s` and `<` (#2426): a finished turn marked seen, and an agent
//! put off until its state changes, neither by going to its tab.

use crossterm::event::KeyCode;
use serde_json::json;

use super::agent_board::{THREE, board, highlight, highlighted, lines, press, settle, under};
use super::blocked_label::{hook_to, permission};
use super::many_agents::{Many, whereabouts, with_projects};
use super::*;
use crate::pane::AgentActivity;

const SEEN: KeyCode = KeyCode::Char('s');
const LATER: KeyCode = KeyCode::Char('<');

/// spyc's status hook reports for project `i`'s agent in `tab`.
fn hook(t: &mut Many, i: usize, tab: usize, status: &str, payload: &serde_json::Value) {
    let id = t.ids[i];
    t.app
        .as_project(id, |app| hook_to(app, Some(tab + 1), status, payload));
}

/// The rows under `heading`, none without it, once the loop has settled.
fn rows(t: &mut Many, heading: &str, secs: u64) -> Vec<String> {
    settle(t, secs, &mut RunCtx::for_test());
    let lines = lines(&t.app).expect("the board is open");
    if lines.iter().any(|l| l.starts_with(heading)) {
        under(&lines, heading)
    } else {
        Vec::new()
    }
}

/// Whether the one row under `heading` is `place`'s.
fn only(t: &mut Many, heading: &str, place: &str, secs: u64) -> bool {
    let rows = rows(t, heading, secs);
    rows.len() == 1 && rows[0].contains(place)
}

fn pager_flash(t: &Many) -> Option<String> {
    let pager = t.app.view.project().pager.as_ref();
    pager.expect("the board is open").flash.clone()
}

/// `s` marks a finished turn seen: the user stays where they are, the agent
/// has nothing new, `Space !` passes it by, and looking at it later recaps
/// nothing. The highlight goes on to the next agent that needs the user.
#[test]
fn s_marks_a_finished_turn_seen_without_going_to_it() {
    use AgentActivity::{Blocked, Done};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, Blocked, 1), (1, Done, 2), (2, Done, 3)]);
        t.edit(1, 1, |info| info.has_activity = true);
        board(t);
        highlight(t, "bproj:2");
        press(t, SEEN);
        assert_eq!(rows(t, "Needs you (2)", 4).len(), 2);
        let quiet = rows(t, "Nothing new", 4);
        assert!(
            quiet
                .iter()
                .any(|r| r.contains("bproj:2") && r.contains("finished")),
            "{quiet:?}"
        );
        assert!(highlighted(t).contains("cproj:1"), "{}", highlighted(t));
        assert_eq!(whereabouts(t).0, 0, "it went to the agent");
        assert!(!t.edit(1, 1, |info| info.has_activity), "its + is seen too");
        press(t, KeyCode::Char('q'));
        for to in [(1, 0), (2, 0)] {
            t.app.go_to_attention();
            assert_eq!(whereabouts(t), to);
        }
        let id = t.ids[1];
        t.app.go_to_agent(id, 1);
        let now = t.at(6);
        let (_, effects) = t.app.settle_agent_activity(now, &mut RunCtx::for_test());
        let recap = |e: &Effect| matches!(e, Effect::AwayRecap(_));
        assert!(!effects.iter().any(recap), "a turn marked seen is recapped");
    });
}

/// A turn that finishes after `s` is unseen again, and its recap counts it
/// alone.
#[test]
fn a_turn_after_s_is_unseen() {
    use AgentActivity::{Done, Working};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, Done, 1)]);
        board(t);
        press(t, SEEN);
        assert!(rows(t, "Needs you", 2).is_empty(), "premise: seen");
        t.says_at(1, 0, Working, 3);
        t.says_at(1, 0, Done, 4);
        assert!(only(t, "Needs you (1)", "bproj:1", 5));
        press(t, KeyCode::Enter);
        let now = t.at(6);
        let (_, effects) = t.app.settle_agent_activity(now, &mut RunCtx::for_test());
        let turns = effects.iter().find_map(|e| match e {
            Effect::AwayRecap(away) => Some(away.turns),
            _ => None,
        });
        assert_eq!(turns, Some(1));
    });
}

/// `s` on an agent that waits for an answer changes nothing, and says why it
/// needs one; on one at work, that there is nothing to mark.
#[test]
fn s_leaves_an_agent_that_waits_for_an_answer() {
    use AgentActivity::{Blocked, Working};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, Blocked, 1), (2, Working, 2)]);
        board(t);
        press(t, SEEN);
        assert_eq!(
            pager_flash(t).as_deref(),
            Some("not a finished turn: needs you")
        );
        assert!(only(t, "Needs you (1)", "bproj:1", 3));
        highlight(t, "cproj:1");
        press(t, SEEN);
        assert_eq!(pager_flash(t).as_deref(), Some("no finished turn to mark"));
        assert!(only(t, "Working (1)", "cproj:1", 4));
    });
}

/// `<` puts an agent off: it is listed under Later with why it needs the user,
/// and `Space !`, its project's chip and the title's count pass it by. `<`
/// again brings it back.
#[test]
fn later_puts_an_agent_off_and_brings_it_back() {
    use AgentActivity::{Blocked, Done};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, Blocked, 1), (2, Done, 2)]);
        let chip = |t: &Many| t.app.project_attention().contains_key(&t.ids[1]);
        assert!(chip(t) && t.app.blocked_elsewhere() == 1, "premise");
        board(t);
        press(t, LATER);
        assert!(only(t, "Needs you (1)", "cproj:1", 3));
        let later = rows(t, "Later (1)", 3);
        assert!(
            later[0].contains("bproj:1") && later[0].contains("needs you"),
            "{later:?}"
        );
        assert!(highlighted(t).contains("cproj:1"), "{}", highlighted(t));
        assert!(!chip(t), "its project's chip still asks");
        assert_eq!(t.app.blocked_elsewhere(), 0);
        press(t, LATER);
        assert_eq!(rows(t, "Later (2)", 4).len(), 2);
        press(t, KeyCode::Char('q'));
        t.app.go_to_attention();
        assert_eq!(whereabouts(t).0, 0, "Space ! went to one put off");
        assert_eq!(
            t.app.flash_text(),
            Some("nothing else needs you (2 for later, Space b)")
        );
        board(t);
        highlight(t, "bproj:1");
        press(t, LATER);
        assert!(only(t, "Needs you (1)", "bproj:1", 5));
        assert!(only(t, "Later (1)", "cproj:1", 5));
        assert!(highlighted(t).contains("bproj:1"), "{}", highlighted(t));
        assert!(chip(t));
    });
}

/// "Later" lasts while the agent's state does, however long, and arms no wake
/// but the ages'. It ends once the state changes, though the next one asks in
/// the same words.
#[test]
fn later_ends_with_the_state_and_never_by_a_clock() {
    use AgentActivity::{Blocked, Done, Working};
    for state in [Blocked, Done] {
        with_projects(THREE, 0, |t| {
            t.agent(0);
            t.all_say(&[(1, state, 1)]);
            board(t);
            press(t, LATER);
            let day = 86_400;
            for secs in [2, 600, 3 * day] {
                assert!(only(t, "Later (1)", "bproj:1", secs), "{state:?} at {secs}");
            }
            let ctx = &mut RunCtx::for_test();
            settle(t, 3 * day, ctx);
            assert_eq!(ctx.scheduler.next(), Some(t.at(3 * day + 1)), "its age");
            t.says_at(1, 0, Working, 3 * day + 1);
            assert!(only(t, "Working (1)", "bproj:1", 3 * day + 1));
            t.says_at(1, 0, state, 3 * day + 2);
            assert!(
                only(t, "Needs you (1)", "bproj:1", 3 * day + 2),
                "{state:?}"
            );
        });
    }
}

/// A second request ends "later" though the agent was blocked throughout and
/// it is for the same tool. Claude's notice about the request put off doesn't.
#[test]
fn a_second_request_in_the_same_words_ends_later() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.agent(1);
        hook(t, 1, 0, "blocked", &permission("Bash"));
        settle(t, 1, &mut RunCtx::for_test());
        board(t);
        press(t, LATER);
        assert!(only(t, "Later (1)", "permission: Bash", 2));
        let notice =
            json!({"hook_event_name":"Notification", "notification_type":"permission_prompt"});
        hook(t, 1, 0, "blocked", &notice);
        assert!(only(t, "Later (1)", "permission: Bash", 3), "the notice");
        hook(t, 1, 0, "blocked", &permission("Bash"));
        assert!(only(t, "Needs you (1)", "permission: Bash", 4));
    });
}

/// A key acts on what the row showed. A request or a finish that landed since
/// the board was drawn is neither put off nor marked seen.
#[test]
fn a_key_takes_nothing_the_board_had_not_shown() {
    let stop = json!({"hook_event_name":"Stop"});
    let prompt = json!({"hook_event_name":"UserPromptSubmit"});
    for (key, status, payload) in [
        (LATER, "blocked", permission("Bash")),
        (LATER, "done", stop.clone()),
        (SEEN, "done", stop),
    ] {
        with_projects(THREE, 0, |t| {
            t.agent(0);
            t.agent(1);
            hook(t, 1, 0, status, &payload);
            settle(t, 1, &mut RunCtx::for_test());
            board(t);
            hook(t, 1, 0, "working", &prompt);
            hook(t, 1, 0, status, &payload);
            press(t, key);
            assert_eq!(
                pager_flash(t).as_deref(),
                Some("it has changed: look again")
            );
            assert!(only(t, "Needs you (1)", "bproj:1", 2), "{key:?} {status}");
        });
    }
}

/// A program's error (OSC 7501) is put off too, until it reports again.
#[test]
fn a_programs_next_error_ends_later() {
    use super::project_tabs::program_says;
    use crate::pane::engine::ProgramState::{Error, Working};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        let tab = t.agent(1);
        let id = t.ids[1];
        let at = t.at(1);
        program_says(&mut t.app, id, tab, Error, at);
        board(t);
        press(t, LATER);
        assert!(only(t, "Later (1)", "error", 2));
        for (state, secs) in [(Working, 3), (Error, 4)] {
            let at = t.at(secs);
            program_says(&mut t.app, id, tab, state, at);
        }
        assert!(only(t, "Needs you (1)", "error", 5));
    });
}

/// `<` on an agent that needs nothing says so, and on one whose tab closed,
/// that; neither moves a row.
#[test]
fn later_is_for_an_agent_that_needs_you() {
    use AgentActivity::{Blocked, Working};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, Working, 1), (1, Blocked, 2)]);
        board(t);
        highlight(t, "bproj:1");
        press(t, LATER);
        assert_eq!(pager_flash(t).as_deref(), Some("it doesn't need you now"));
        assert!(only(t, "Working (1)", "bproj:1", 3));
        press(t, KeyCode::Char('k'));
        press(t, KeyCode::Char('k'));
        highlight(t, "bproj:2");
        t.close(1, 1);
        for key in [LATER, SEEN] {
            press(t, key);
            assert_eq!(pager_flash(t).as_deref(), Some("that tab has closed"));
        }
    });
}

/// In a search the board is given `s` and `<` as text.
#[test]
fn a_search_types_s_and_later() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, AgentActivity::Done, 1)]);
        board(t);
        for key in [KeyCode::Char('/'), SEEN, LATER, KeyCode::Esc] {
            press(t, key);
        }
        assert!(only(t, "Needs you (1)", "bproj:1", 2));
    });
}

/// What a key answers is read whole at 80 columns, over the board's title.
#[test]
fn an_answer_is_read_whole_at_80_columns() {
    with_projects(THREE, 0, |t| {
        t.app.view.term_size = (80, 30);
        t.agent(0);
        t.all_say(&[(1, AgentActivity::Blocked, 1)]);
        t.edit(1, 0, |info| {
            info.reported.as_mut().expect("a report").blocked_on = Some("Bash".to_owned());
        });
        board(t);
        let shows = |t: &mut Many, words: &str| {
            let buf = super::projects_attention::draw(&mut t.app, 80);
            super::projects_attention::row_with(&buf, &[words]).is_some()
        };
        assert!(shows(t, "agents — Enter to go, s seen, < later"));
        press(t, SEEN);
        assert!(shows(t, "not a finished turn: permission: Bash"));
    });
}
