//! The agent board (`Space b`, #2424, #2425): every agent in every open
//! project, under what it needs from the user, and Enter to go to one.
//!
//! Each case gives several projects agents that report at set times
//! (`many_agents.rs`), opens the board with its key, and settles it as the
//! loop does before every wait.

use crossterm::event::KeyCode;

use super::many_agents::{Many, whereabouts, with_projects};
use super::project_tabs::program_says;
use super::projects_close::leader_from_pane;
use super::projects_open::leader;
use super::*;
use crate::pane::engine::ProgramState;
use crate::pane::{AgentActivity, TabInfo};

pub(super) const THREE: &[&str] = &["aproj", "bproj", "cproj"];

/// The board's lines, while a pager is open in the project in view.
pub(super) fn lines(app: &App) -> Option<Vec<String>> {
    let pager = app.view.project().pager.as_ref()?;
    Some(pager.lines.iter().map(ToString::to_string).collect())
}

/// The board's lines once its key has opened it.
pub(super) fn board(t: &mut Many) -> Vec<String> {
    leader(&mut t.app, 'b');
    lines(&t.app).expect("Space b opened no board")
}

/// The line the highlight is on.
pub(super) fn highlighted(t: &Many) -> String {
    let pager = t.app.view.project().pager.as_ref();
    let pager = pager.expect("the board is open");
    let line = pager.picker_cursor.expect("a highlighted row");
    pager.lines[line].to_string()
}

/// What each line under `heading` says, to the next heading.
pub(super) fn under(lines: &[String], heading: &str) -> Vec<String> {
    let from = lines
        .iter()
        .position(|l| l.starts_with(heading))
        .unwrap_or_else(|| panic!("no {heading:?} in {lines:#?}"));
    let rows = lines[from + 1..].iter();
    rows.take_while(|l| l.starts_with(' ')).cloned().collect()
}

/// The place each row names, `aproj:2`.
fn places(rows: &[String]) -> Vec<String> {
    let place = |row: &String| {
        let word = row.split_whitespace().find(|w| w.contains("proj:"));
        word.unwrap_or_else(|| panic!("no place in {row:?}"))
            .to_owned()
    };
    rows.iter().map(place).collect()
}

pub(super) fn press(t: &mut Many, code: KeyCode) {
    t.app
        .handle_key(KeyEvent::new(code, KeyModifiers::NONE))
        .unwrap();
}

/// Move the highlight to the row that names `place`.
pub(super) fn highlight(t: &mut Many, place: &str) {
    for _ in 0..40 {
        if highlighted(t).contains(place) {
            return;
        }
        press(t, KeyCode::Char('j'));
    }
    panic!("no row for {place}: {:#?}", lines(&t.app));
}

/// The loop's step before a wait, `secs` after the start: the walk over the
/// agents, then the board. Returns whether the board changed.
pub(super) fn settle(t: &mut Many, secs: u64, ctx: &mut RunCtx) -> bool {
    let now = t.at(secs);
    t.app.settle_agent_activity(now, &mut RunCtx::for_test());
    t.app.settle_agent_board(now, ctx)
}

/// `Space b` lists every agent in every project, under what it needs, each
/// with its tab's name, where it is and why.
#[test]
fn space_b_lists_every_agent_by_what_it_needs() {
    use AgentActivity::{Blocked, Done, Idle, Waiting, Working};
    with_projects(THREE, 0, |t| {
        let tabs = t.all_say(&[
            (0, Idle, 0),
            (0, Working, 1),
            (1, Waiting, 2),
            (1, Done, 3),
            (2, Blocked, 4),
            (2, Blocked, 5),
        ]);
        t.edit(1, tabs[2], |info| {
            info.reported.as_mut().expect("a report").note = Some("CI".to_owned());
        });
        for (tab, on) in [(tabs[4], "Bash"), (tabs[5], "question")] {
            t.edit(2, tab, |info| {
                info.reported.as_mut().expect("a report").blocked_on = Some(on.to_owned());
            });
        }
        let lines = board(t);
        let says = |heading: &str, rows: &[&[&str]]| {
            let found = under(&lines, heading);
            assert_eq!(found.len(), rows.len(), "{heading}: {lines:#?}");
            for (row, words) in found.iter().zip(rows) {
                for word in *words {
                    assert!(row.contains(word), "no {word:?} in {row:?}");
                }
            }
        };
        says(
            "Needs you (3)",
            &[
                &["\u{25a0}", "claude", "cproj:1", "permission: Bash"],
                &["\u{25a0}", "claude", "cproj:2", "question"],
                &["\u{25a0}", "claude", "bproj:2", "finished"],
            ],
        );
        says(
            "Working (2)",
            &[
                &["\u{25cf}", "aproj:2", "working"],
                &["\u{25cb}", "bproj:1", "waiting: CI"],
            ],
        );
        says("Nothing new (1)", &[&["aproj:1", "idle"]]);
        assert!(highlighted(t).contains("cproj:1"), "{}", highlighted(t));
    });
}

/// A turn that stopped on an error and a program that reported one need the
/// user too: each says it is an error, the program's with its dot's cross, and
/// both come before a turn that finished. Enter goes to the program's tab.
#[test]
fn an_error_is_listed_as_needing_you() {
    use AgentActivity::{Blocked, Done};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        let tabs = t.all_say(&[(1, Done, 1), (2, Blocked, 2)]);
        t.edit(2, tabs[1], |info| {
            info.reported.as_mut().expect("a report").blocked_on =
                Some("stopped: rate limit".to_owned());
        });
        let build = t.agent(1);
        let (id, at) = (t.ids[1], t.at(3));
        program_says(&mut t.app, id, build, ProgramState::Error, at);
        let lines = board(t);
        let rows = under(&lines, "Needs you (3)");
        for (row, words) in rows.iter().zip([
            ["\u{25a0}", "cproj:1", "error: rate limit"],
            ["\u{2715}", "bproj:2", "error"],
            ["\u{25a0}", "bproj:1", "finished"],
        ]) {
            for word in words {
                assert!(row.contains(word), "no {word:?} in {row:?}");
            }
        }
        highlight(t, "bproj:2");
        press(t, KeyCode::Enter);
        assert_eq!(whereabouts(t), (1, build));
    });
}

/// The agents that need the user are `Space !`'s, in the order it walks them.
#[test]
fn the_board_lists_them_in_the_order_space_bang_goes() {
    use AgentActivity::{Blocked, Done, Working};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[
            (0, Blocked, 40),
            (0, Done, 7),
            (1, Blocked, 10),
            (1, Done, 3),
            (1, Working, 11),
            (2, Done, 5),
            (2, Blocked, 20),
            (2, Blocked, 50),
        ]);
        let listed = places(&under(&board(t), "Needs you (7)"));
        press(t, KeyCode::Char('q'));
        let walked: Vec<String> = (0..listed.len())
            .map(|_| {
                t.app.go_to_attention();
                let (project, tab) = whereabouts(t);
                format!("{}:{}", THREE[project], tab + 1)
            })
            .collect();
        assert_eq!(listed, walked);
    });
}

/// Enter goes to the highlighted agent, its project, its tab and the keyboard
/// in its pane, and the board closes behind it. `Space !` goes on from there.
#[test]
fn enter_goes_to_the_highlighted_agent() {
    use AgentActivity::{Blocked, Done};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, Blocked, 1), (2, Blocked, 2), (2, Done, 3)]);
        board(t);
        press(t, KeyCode::Char('j'));
        assert!(highlighted(t).contains("cproj:1"), "{}", highlighted(t));
        press(t, KeyCode::Enter);
        assert_eq!(whereabouts(t), (2, 0));
        assert!(t.app.state.pane_focused(), "its pane has no keyboard");
        let left = t.ids[0];
        let open = t
            .app
            .as_project(left, |app| app.view.project().pager.is_some());
        assert!(!open, "the board is still open in the project left");
        t.app.go_to_attention();
        assert_eq!(whereabouts(t), (2, 1), "the next after it");
    });
}

/// While the board is open an agent blocks and its row moves up over the
/// others: the highlight stays on the agent it was on, and Enter goes there.
#[test]
fn a_row_that_moves_takes_the_highlight_with_it() {
    use AgentActivity::{Blocked, Working};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        let tabs = t.all_say(&[(1, Working, 1), (1, Working, 2), (2, Working, 3)]);
        board(t);
        highlight(t, "bproj:2");
        t.says_at(2, tabs[2], Blocked, 4);
        assert!(settle(t, 5, &mut RunCtx::for_test()), "the board changed");
        assert!(highlighted(t).contains("bproj:2"), "{}", highlighted(t));
        t.says_at(1, tabs[1], Blocked, 6);
        settle(t, 7, &mut RunCtx::for_test());
        let moved = under(&lines(&t.app).expect("open"), "Needs you (2)");
        assert_eq!(places(&moved), ["cproj:1", "bproj:2"]);
        assert!(highlighted(t).contains("bproj:2"), "{}", highlighted(t));
        press(t, KeyCode::Enter);
        assert_eq!(whereabouts(t), (1, tabs[1]));
    });
}

/// A tab closes before the highlighted one: its number changes, and Enter
/// still goes to the agent, by whatever number, settled since or not.
#[test]
fn enter_follows_an_agent_whose_tab_number_changed() {
    for settled in [false, true] {
        with_projects(THREE, 0, |t| {
            t.agent(0);
            t.all_say(&[
                (1, AgentActivity::Working, 1),
                (1, AgentActivity::Working, 2),
                (1, AgentActivity::Working, 3),
            ]);
            t.edit(1, 1, |info| info.relabel("wanted"));
            board(t);
            highlight(t, "wanted");
            t.close(1, 0);
            if settled {
                settle(t, 4, &mut RunCtx::for_test());
                assert!(highlighted(t).contains("bproj:1"), "{}", highlighted(t));
            }
            press(t, KeyCode::Enter);
            assert_eq!(whereabouts(t), (1, 0), "settled: {settled}");
            assert_eq!(t.app.active_tab_label(), "wanted", "settled: {settled}");
        });
    }
}

/// The highlighted agent's tab closes: Enter goes to no other agent, and the
/// board stays and says so. Once the highlight leaves, the row goes too.
#[test]
fn enter_on_an_agent_whose_tab_closed_goes_nowhere() {
    for settled in [false, true] {
        with_projects(THREE, 0, |t| {
            t.agent(0);
            t.all_say(&[
                (1, AgentActivity::Blocked, 1),
                (1, AgentActivity::Blocked, 2),
                (2, AgentActivity::Blocked, 3),
            ]);
            board(t);
            highlight(t, "bproj:2");
            t.close(1, 1);
            if settled {
                settle(t, 4, &mut RunCtx::for_test());
                assert!(highlighted(t).contains("tab closed"), "{}", highlighted(t));
            }
            press(t, KeyCode::Enter);
            assert_eq!(whereabouts(t).0, 0, "settled: {settled}");
            let pager = t.app.view.project().pager.as_ref().expect("still open");
            assert_eq!(pager.flash.as_deref(), Some("that tab has closed"));
            settle(t, 5, &mut RunCtx::for_test());
            press(t, KeyCode::Char('j'));
            assert!(highlighted(t).contains("cproj:1"), "{}", highlighted(t));
            settle(t, 6, &mut RunCtx::for_test());
            let left = under(&lines(&t.app).expect("open"), "Needs you (2)");
            assert_eq!(places(&left), ["bproj:1", "cproj:1"]);
        });
    }
}

/// The board covers the pane, so a turn that ends behind it, even in the tab
/// the user was at, hasn't been seen: it is listed as finished, and stays
/// unseen until the board closes.
#[test]
fn a_turn_that_ends_behind_the_board_is_unseen() {
    with_projects(THREE, 0, |t| {
        t.all_say(&[(0, AgentActivity::Working, 1)]);
        board(t);
        t.says_at(0, 0, AgentActivity::Done, 2);
        settle(t, 3, &mut RunCtx::for_test());
        let rows = under(&lines(&t.app).expect("open"), "Needs you (1)");
        assert!(rows[0].contains("finished"), "{rows:?}");
        assert!(t.edit(0, 0, |info| info.unseen_done.is_some()));
        press(t, KeyCode::Char('q'));
        settle(t, 4, &mut RunCtx::for_test());
        assert!(t.edit(0, 0, |info| info.unseen_done.is_none()), "seen now");
    });
}

/// The board in view wakes the loop only for the next age that changes, a
/// minute on, and draws nothing between; closed, it arms no wake.
#[test]
fn a_closed_board_wakes_nothing() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[
            (1, AgentActivity::Blocked, 10),
            (2, AgentActivity::Blocked, 25),
        ]);
        let ctx = &mut RunCtx::for_test();
        settle(t, 30, ctx);
        assert_eq!(ctx.scheduler.next(), None, "nothing is open");
        board(t);
        settle(t, 30, ctx);
        assert_eq!(ctx.scheduler.next(), Some(t.at(70)), "the first's minute");
        assert!(!settle(t, 69, ctx), "redrawn for nothing");
        assert!(settle(t, 70, ctx), "the age didn't change");
        let rows = under(&lines(&t.app).expect("open"), "Needs you (2)");
        assert!(
            rows[0].contains("1m") && rows[1].contains("<1m"),
            "{rows:?}"
        );
        assert_eq!(ctx.scheduler.next(), Some(t.at(85)), "then the second's");
        press(t, KeyCode::Char('q'));
        assert!(!settle(t, 90, ctx));
        assert_eq!(ctx.scheduler.next(), None, "closed");
    });
}

/// At 40 columns and in mono the frame still shows each agent's glyph, its
/// name, its age and what it needs, in words.
#[test]
fn the_board_reads_in_mono_at_40_columns() {
    with_projects(&["a-long-project", "b-long-project"], 0, |t| {
        t.app.view.term_size = (40, 30);
        t.app.view.theme.mono = true;
        let tabs = t.all_say(&[
            (1, AgentActivity::Blocked, 1),
            (1, AgentActivity::Done, 2),
            (0, AgentActivity::Working, 3),
        ]);
        t.edit(1, tabs[0], |info| {
            info.reported.as_mut().expect("a report").blocked_on = Some("Bash".to_owned());
        });
        board(t);
        let buf = super::projects_attention::draw(&mut t.app, 40);
        for words in [
            &["Needs you (2)"][..],
            &["\u{25a0}", "claude", "<1m", "permission"],
            &["\u{25a0}", "claude", "<1m", "finished"],
            &["Working (1)"],
            &["\u{25cf}", "claude", "<1m", "working"],
        ] {
            let found = super::projects_attention::row_with(&buf, words);
            assert!(found.is_some(), "no row with {words:?}");
        }
    });
}

/// `^a Space b` opens it from inside an agent's pane.
#[test]
fn the_board_opens_from_the_pane() {
    with_projects(THREE, 0, |t| {
        t.all_say(&[(0, AgentActivity::Working, 1)]);
        t.app.state.active_project_mut().focus = state::Focus::Pane;
        leader_from_pane(&mut t.app, 'b');
        let lines = lines(&t.app).expect("^a Space b opened no board");
        assert_eq!(under(&lines, "Working (1)").len(), 1);
    });
}

/// With one project open a row names its tab alone, and a shell's tab isn't
/// an agent's. With no agent at all, it says so and opens nothing.
#[test]
fn one_project_names_the_tab_and_no_agent_says_so() {
    with_projects(&["aproj"], 0, |t| {
        t.agent(0);
        t.edit(0, 0, |info| *info = TabInfo::new("zsh", "/tmp"));
        leader(&mut t.app, 'b');
        assert_eq!(lines(&t.app), None, "a board of no agents");
        assert_eq!(t.app.flash_text(), Some("no agents are running"));
        t.all_say(&[(0, AgentActivity::Working, 1)]);
        let lines = board(t);
        let rows = under(&lines, "Working (1)");
        assert!(rows[0].contains("tab 2"), "{rows:?}");
        assert!(!lines.concat().contains("tab 1"), "{lines:?}");
    });
}

/// The help over the board takes none of its keys, and `q` brings the board
/// back with its highlight where it was and Enter live.
#[test]
fn help_over_the_board_takes_none_of_its_keys() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[
            (1, AgentActivity::Blocked, 1),
            (2, AgentActivity::Blocked, 2),
        ]);
        board(t);
        highlight(t, "cproj:1");
        press(t, KeyCode::Char('H'));
        settle(t, 3, &mut RunCtx::for_test());
        press(t, KeyCode::Enter);
        assert_eq!(whereabouts(t).0, 0, "Enter in the help went to an agent");
        press(t, KeyCode::Char('q'));
        assert!(highlighted(t).contains("cproj:1"), "{}", highlighted(t));
        press(t, KeyCode::Enter);
        assert_eq!(whereabouts(t), (2, 0));
    });
}

/// Enter in another list is that list's, with agents waiting and the board
/// closed: the `:` history runs its line.
#[test]
fn enter_in_another_list_is_its_own() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, AgentActivity::Blocked, 1)]);
        board(t);
        press(t, KeyCode::Char('q'));
        t.app.state.command_history.push("sort size");
        let commands = super::super::session::EditedHistory::Command;
        t.app.show_history_editor(commands);
        assert!(lines(&t.app).is_some(), "premise: the history is open");
        press(t, KeyCode::Enter);
        assert_eq!(lines(&t.app), None, "Enter didn't run the line");
        assert_eq!(whereabouts(t).0, 0, "Enter went to an agent");
    });
}

/// A search and `g`/`G` move the highlight too, and Enter goes to the agent
/// it shows: a heading stands for the first agent under it.
#[test]
fn enter_goes_where_a_search_or_a_jump_left_the_highlight() {
    use AgentActivity::{Blocked, Working};
    let reach: [(&str, &[KeyCode], (usize, usize)); 3] = [
        (
            "/",
            &[
                KeyCode::Char('/'),
                KeyCode::Char('W'),
                KeyCode::Char('o'),
                KeyCode::Char('r'),
                KeyCode::Char('k'),
                KeyCode::Enter,
            ],
            (1, 1),
        ),
        ("G", &[KeyCode::Char('G')], (2, 0)),
        ("g", &[KeyCode::Char('G'), KeyCode::Char('g')], (1, 0)),
    ];
    for (name, keys, to) in reach {
        for settled in [false, true] {
            with_projects(THREE, 0, |t| {
                t.agent(0);
                t.edit(0, 0, |info| *info = TabInfo::new("zsh", "/tmp"));
                t.all_say(&[(1, Blocked, 1), (1, Working, 2), (2, Working, 3)]);
                board(t);
                for key in keys {
                    press(t, *key);
                }
                if settled {
                    settle(t, 4, &mut RunCtx::for_test());
                    assert!(highlighted(t).starts_with(' '), "{name}: on a heading");
                }
                press(t, KeyCode::Enter);
                assert_eq!(whereabouts(t), to, "{name}, settled: {settled}");
            });
        }
    }
}

/// A board left open in one project and another opened elsewhere each keep
/// their own rows: Enter in the first goes to the agent it shows.
#[test]
fn a_board_left_in_another_project_keeps_its_own_rows() {
    use AgentActivity::{Blocked, Working};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        let tabs = t.all_say(&[(1, Blocked, 1), (2, Working, 2)]);
        board(t);
        highlight(t, "cproj:1");
        t.app.make_active(t.ids[1]);
        t.says_at(2, tabs[1], Blocked, 3);
        board(t);
        settle(t, 4, &mut RunCtx::for_test());
        t.app.make_active(t.ids[0]);
        assert!(highlighted(t).contains("cproj:1"), "{}", highlighted(t));
        press(t, KeyCode::Enter);
        assert_eq!(whereabouts(t), (2, 0));
    });
}

// What the board's page promises, in the cases above it doesn't reach (#2424).

/// An agent started in a shell's tab ends while it is highlighted. The tab is
/// open, so the board mustn't say that it closed.
#[test]
fn an_agent_that_left_its_shell_tab_has_not_closed_it() {
    use AgentActivity::{Blocked, Unknown};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, Blocked, 1), (2, Blocked, 2)]);
        t.edit(1, 0, |info| {
            let label = "zsh";
            *info = TabInfo {
                id: info.id.clone(),
                activity: Blocked,
                running: Some(crate::pane::RunningAgent {
                    kind: crate::state::sessions::AgentKind::Claude,
                    pid: 1,
                    started_epoch_secs: 1,
                    backgrounded: false,
                    on_shared_daemon: false,
                }),
                ..TabInfo::new(label, "/tmp")
            };
        });
        board(t);
        highlight(t, "bproj:1");
        // What `shell_agents::apply_shell_agent_change` does as it exits.
        t.edit(1, 0, |info| {
            info.running = None;
            info.activity = Unknown;
        });
        t.app.settle_agent_board(t.at(5), &mut RunCtx::for_test());
        let row = highlighted(t);
        press(t, KeyCode::Enter);
        assert_eq!(whereabouts(t), (1, 0), "premise: the tab is there to go to");
        assert!(!row.contains("tab closed"), "{row:?}");
    });
}

/// The same for a program that reported (OSC 7501) and ended.
#[test]
fn a_program_that_cleared_its_report_has_not_closed_its_tab() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        let tab = t.agent(1);
        t.edit(1, tab, |info| {
            *info = TabInfo {
                id: info.id.clone(),
                ..TabInfo::new("make", "/tmp")
            };
        });
        let (id, at) = (t.ids[1], t.at(1));
        program_says(&mut t.app, id, tab, ProgramState::Working, at);
        board(t);
        highlight(t, "bproj:1");
        let at = t.at(2);
        program_says(&mut t.app, id, tab, ProgramState::Clear, at);
        settle(t, 3, &mut RunCtx::for_test());
        let row = highlighted(t);
        assert!(!row.contains("tab closed"), "{row:?}");
    });
}

/// `/` then `n` after a row has moved goes to a row that matches.
#[test]
fn n_goes_to_a_match_after_the_rows_moved() {
    use AgentActivity::{Blocked, Working};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        let tabs = t.all_say(&[
            (1, Working, 1),
            (1, Working, 2),
            (2, Working, 3),
            (2, Working, 4),
        ]);
        board(t);
        press(t, KeyCode::Char('/'));
        for c in "cproj".chars() {
            press(t, KeyCode::Char(c));
        }
        press(t, KeyCode::Enter);
        assert!(highlighted(t).contains("cproj"), "premise");
        t.says_at(2, tabs[3], Blocked, 5);
        settle(t, 6, &mut RunCtx::for_test());
        for _ in 0..4 {
            press(t, KeyCode::Char('n'));
            assert!(
                highlighted(t).contains("cproj"),
                "n went to {:?} of {:#?}",
                highlighted(t),
                lines(&t.app)
            );
        }
    });
}

/// A page down in a long board stays where it went when an agent changes.
#[test]
fn a_refresh_keeps_the_page_the_user_scrolled_to() {
    use AgentActivity::{Blocked, Working};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        let many: Vec<_> = (0..40).map(|n| (1 + n % 2, Working, 1)).collect();
        let tabs = t.all_say(&many);
        board(t);
        super::projects_attention::draw(&mut t.app, 80);
        t.app
            .handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL))
            .unwrap();
        let scroll = |t: &Many| t.app.view.project().pager.as_ref().map(|p| p.scroll);
        let paged = scroll(t);
        assert!(paged > Some(0), "premise: it scrolled");
        t.says_at(2, tabs[39], Blocked, 5);
        settle(t, 6, &mut RunCtx::for_test());
        assert_eq!(scroll(t), paged);
    });
}

/// An unseen finish, a second turn, and its finish: the age is how long the
/// agent has been as it is, as the page says, not since the first finish.
#[test]
fn finished_is_timed_from_the_last_finish() {
    use AgentActivity::{Done, Working};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, Done, 1)]);
        t.says_at(1, 0, Working, 60);
        t.says_at(1, 0, Done, 1_800);
        board(t);
        settle(t, 1_801, &mut RunCtx::for_test());
        let row = highlighted(t);
        assert!(row.contains("finished") && row.contains("<1m"), "{row:?}");
    });
}

/// The agent under the cursor goes through every state, the board settled
/// between or not: the highlight and Enter stay with it.
#[test]
fn enter_after_the_highlighted_agent_changed_state() {
    use AgentActivity::{Blocked, Done, Idle, Waiting, Working};
    for to in [Blocked, Done, Idle, Waiting, Working] {
        for from in [Blocked, Done, Idle, Waiting, Working] {
            for settled in [false, true] {
                with_projects(THREE, 0, |t| {
                    t.agent(0);
                    let tabs = t.all_say(&[
                        (1, Blocked, 1),
                        (1, Working, 2),
                        (2, Idle, 3),
                        (2, from, 4),
                        (2, Done, 5),
                    ]);
                    board(t);
                    highlight(t, "cproj:2");
                    t.says_at(2, tabs[3], to, 6);
                    if settled {
                        settle(t, 7, &mut RunCtx::for_test());
                        assert!(highlighted(t).contains("cproj:2"), "{}", highlighted(t));
                    }
                    press(t, KeyCode::Enter);
                    assert_eq!(whereabouts(t), (2, tabs[3]), "{from:?} to {to:?}");
                });
            }
        }
    }
}

/// A project closes with the board open: Enter goes to the agent shown, by
/// whatever place its project has by then, and to none for one that went.
#[test]
fn a_project_closed_behind_the_board() {
    use AgentActivity::Blocked;
    for (place, lands) in [("cproj:1", Some((2, 0))), ("bproj:1", None)] {
        for settled in [false, true] {
            with_projects(THREE, 0, |t| {
                t.agent(0);
                t.all_say(&[(1, Blocked, 1), (2, Blocked, 2)]);
                board(t);
                highlight(t, place);
                let id = t.ids[1];
                t.app.close_project_now(id);
                if settled {
                    settle(t, 3, &mut RunCtx::for_test());
                }
                press(t, KeyCode::Enter);
                assert_eq!(whereabouts(t), lands.unwrap_or((0, 0)), "{place}");
                assert_eq!(lines(&t.app).is_some(), lands.is_none(), "{place}");
            });
        }
    }
}

/// The wake goes with the board: over a switch of project, under the help,
/// and after Enter.
#[test]
fn the_wake_goes_whenever_the_board_does() {
    use AgentActivity::Blocked;
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, Blocked, 1), (2, Blocked, 2)]);
        let ctx = &mut RunCtx::for_test();
        board(t);
        settle(t, 3, ctx);
        assert!(ctx.scheduler.next().is_some(), "premise");
        press(t, KeyCode::Char('H'));
        settle(t, 3, ctx);
        assert_eq!(ctx.scheduler.next(), None, "under the help");
        press(t, KeyCode::Char('q'));
        settle(t, 3, ctx);
        assert!(ctx.scheduler.next().is_some(), "back");
        let ids = t.ids.clone();
        t.app.switch_project(ids[1]);
        settle(t, 3, ctx);
        assert_eq!(ctx.scheduler.next(), None, "in another project");
        t.app.switch_project(ids[0]);
        settle(t, 3, ctx);
        assert!(ctx.scheduler.next().is_some(), "back again");
        press(t, KeyCode::Enter);
        settle(t, 3, ctx);
        assert_eq!(ctx.scheduler.next(), None, "after Enter");
    });
}

/// Enter goes to a finished agent, which is seen there and stops waiting:
/// `Space !` still goes on to the next after it, not back to the first.
#[test]
fn space_bang_goes_on_from_a_done_the_board_went_to() {
    use AgentActivity::{Blocked, Done};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, Blocked, 1), (1, Done, 2), (2, Done, 3)]);
        board(t);
        highlight(t, "bproj:2");
        press(t, KeyCode::Enter);
        assert_eq!(whereabouts(t), (1, 1));
        settle(t, 4, &mut RunCtx::for_test());
        assert!(t.edit(1, 1, |info| info.unseen_done.is_none()), "seen");
        t.app.go_to_attention();
        assert_eq!(whereabouts(t), (2, 0), "the next after it");
    });
}

/// `k` steps up over a heading as `j` steps down over one.
#[test]
fn k_steps_up_over_a_heading() {
    use AgentActivity::{Blocked, Working};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, Blocked, 1), (2, Working, 2)]);
        board(t);
        highlight(t, "cproj:1");
        settle(t, 3, &mut RunCtx::for_test());
        press(t, KeyCode::Char('k'));
        settle(t, 3, &mut RunCtx::for_test());
        assert!(highlighted(t).contains("bproj:1"), "{}", highlighted(t));
    });
}

/// Going to an agent says why it needs you, in the board's words: from
/// `Space !`, and from the board itself. So does its tab's menu, where a turn
/// that finished has been seen and says nothing.
#[test]
fn going_to_an_agent_says_why_it_needs_you() {
    use AgentActivity::{Blocked, Done};
    for (status, on, says) in [
        (Some(Blocked), Some("Bash"), "permission: Bash"),
        (Some(Blocked), Some("question"), "question"),
        (
            Some(Blocked),
            Some("stopped: rate limit"),
            "error: rate limit",
        ),
        (Some(Blocked), None, "needs you"),
        (Some(Done), None, "finished"),
        (None, None, "error"),
    ] {
        for from_board in [false, true] {
            with_projects(THREE, 0, |t| {
                t.agent(0);
                let tab = t.agent(1);
                if let Some(status) = status {
                    t.says_at(1, tab, status, 1);
                } else {
                    let (id, at) = (t.ids[1], t.at(1));
                    program_says(&mut t.app, id, tab, ProgramState::Error, at);
                }
                if let Some(on) = on {
                    t.edit(1, tab, |info| {
                        info.reported.as_mut().expect("a report").blocked_on = Some(on.to_owned());
                    });
                }
                if from_board {
                    let row = under(&board(t), "Needs you (1)").remove(0);
                    assert!(row.trim_end().ends_with(says), "{row:?}");
                    press(t, KeyCode::Enter);
                } else {
                    t.app.go_to_attention();
                }
                assert_eq!(whereabouts(t), (1, tab), "premise");
                assert_eq!(t.app.flash_text(), Some(&*format!("tab 1: {says}")));
                settle(t, 2, &mut RunCtx::for_test());
                t.app.open_tab_menu();
                let title = t.app.view.chord_hint.as_ref().expect("a menu");
                let why = if status == Some(Done) {
                    String::new()
                } else {
                    format!(" · {says}")
                };
                assert_eq!(title.title, format!("claude{why} · ? all keys"));
            });
        }
    }
}
