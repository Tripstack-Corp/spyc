//! `:tab-order N` and the two actions move the tab in view to another place in
//! its project (#1679). What goes by a tab's number or place follows it, and
//! every tab's program runs on: each test types into every tab at the end and
//! reads the answer. The drag's tests are in `mouse/tab_drag_tests.rs`.

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use serde_json::json;

use super::agent_board::{board, lines as board_lines};
use super::claimed_files::{claims, files, said};
use super::jar_start::{short_dir, shows, tabs};
use super::manifest_v2::read_manifest;
use super::many_agents::{Many, whereabouts, with_projects};
use super::projects_order::command;
use super::*;
use crate::lua::LuaWorker;
use crate::pane::jar::test_dir::TestDir;
use crate::pane::tabs::TabLabel;

/// Each tab's id and the pid of its program.
type Programs = Vec<(String, Option<u32>)>;

/// An App `width` columns wide with a tab for each of `names`, each running
/// `cat` and named so, the last one in view and the keyboard in the file list.
pub(in crate::app) fn named_tabs(tmp: &TestDir, names: &[&str], width: u16) -> App {
    let dir = tmp.join("work");
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = App::test_app_in_jars(dir, tmp);
    app.view.term_size = (width, 24);
    for name in names {
        assert!(app.open_landed_tab("cat"), "premise: {name} opens");
        tabs(&mut app).active_info_mut().label = TabLabel::new((*name).to_owned());
    }
    app.set_pane_focus(false);
    app
}

/// Run `body` over three tabs, `aa`, `bb` and `cc`, `cc` in view, and see that
/// their programs ran on.
fn three(body: impl FnOnce(&mut App, &TestDir)) {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = named_tabs(&tmp, &["aa", "bb", "cc"], 80);
        let before = programs(&mut app);
        body(&mut app, &tmp);
        ran_on(&mut app, &before);
    });
}

pub(in crate::app) fn programs(app: &mut App) -> Programs {
    let tabs = tabs(app).tabs().iter();
    let mut all: Programs = tabs
        .map(|t| (t.info.id.clone(), t.pane.process_id()))
        .collect();
    all.sort();
    all
}

/// The tabs have the programs they had, and each still reads and answers.
pub(in crate::app) fn ran_on(app: &mut App, before: &Programs) {
    assert_eq!(&programs(app), before, "a program was started or ended");
    for i in 0..tabs(app).len() {
        tabs(app).switch_to(i);
        assert!(!tabs(app).active().is_closed(), "tab {} has ended", i + 1);
        let typed = format!("still-{}", tabs(app).active_info().shown_label());
        let line = format!("{typed}\r");
        tabs(app).active_mut().send_bytes(line.as_bytes()).unwrap();
        shows(app, &typed);
    }
}

/// The divider's row as drawn.
pub(in crate::app) fn divider(app: &mut App) -> String {
    let (w, h) = app.view.term_size;
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let y = app.frame_layout(Rect::new(0, 0, w, h)).divider;
    let y = y.expect("a divider").y;
    let buf = terminal.backend().buffer();
    (0..w).map(|x| buf[(x, y)].symbol()).collect()
}

/// The labels in the order the divider numbers them, `[1]` first.
pub(in crate::app) fn order(app: &mut App) -> Vec<String> {
    let row = divider(app);
    let label = |n: usize| {
        let (_, rest) = row.split_once(&format!("[{n}]"))?;
        let label = rest.split('─').next()?;
        let label = label.trim_matches(|c: char| !c.is_alphanumeric());
        Some(label.to_lowercase())
    };
    (1..).map_while(label).collect()
}

/// The label of the tab in view.
pub(in crate::app) fn in_view(app: &mut App) -> String {
    tabs(app).active_info().shown_label()
}

fn flash(app: &App) -> String {
    app.flash_text().unwrap_or_default().to_owned()
}

/// `^a` and then `c`.
fn ctrl_a(app: &mut App, c: KeyEvent) {
    app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
        .unwrap();
    app.handle_key(c).unwrap();
}

fn bind(app: &mut App, lines: &[&str]) {
    let parse = |line: &&str| {
        let parsed = crate::config::dsl::parse(line);
        parsed.unwrap_or_else(|e| panic!("{line}: {e:?}")).unwrap()
    };
    let bindings = lines.iter().map(parse).collect();
    app.state.active_project_mut().user_keymap = crate::keymap::UserKeymap::from_bindings(bindings);
}

// ── `:tab-order` ──

/// `:tab-order N` puts the tab in view at place N, the others moving along,
/// and it stays in view.
#[test]
fn tab_order_n_moves_the_tab_in_view() {
    three(|app, _| {
        assert_eq!(order(app), ["aa", "bb", "cc"], "premise");
        for (n, expected) in [
            (1, ["cc", "aa", "bb"]),
            (2, ["aa", "cc", "bb"]),
            (3, ["aa", "bb", "cc"]),
            (3, ["aa", "bb", "cc"]),
        ] {
            command(app, &format!("tab-order {n}"));
            assert_eq!(order(app), expected, "{n}: {:?}", app.flash_text());
            assert_eq!(in_view(app), "cc", "{n}: another tab came into view");
            assert_eq!(flash(app), format!("tab-order: cc is tab {n}"));
            assert!(!app.state.pane_focused(), "{n}: the keyboard moved");
        }
    });
}

/// Bare, it says the order, numbered, and moves nothing.
#[test]
fn bare_tab_order_says_the_order() {
    three(|app, _| {
        command(app, "tab-order 1");
        command(app, "tab-order");
        assert_eq!(flash(app), "tab-order: 1 cc  2 aa  3 bb");
        assert_eq!(order(app), ["cc", "aa", "bb"]);
    });
}

/// A place that isn't one moves nothing and says which there are.
#[test]
fn a_place_out_of_range_moves_nothing() {
    three(|app, _| {
        for arg in ["0", "4", "first", "-1", "1 2"] {
            command(app, &format!("tab-order {arg}"));
            assert!(flash(app).contains("1–3"), "{arg}: {:?}", flash(app));
            assert_eq!(order(app), ["aa", "bb", "cc"], "{arg}");
        }
    });
}

/// With one tab there is nothing to put in order, and with none it says so.
#[test]
fn with_one_tab_or_none_it_says_so() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = named_tabs(&tmp, &["aa"], 80);
        for line in ["tab-order", "tab-order 1"] {
            command(&mut app, line);
            assert!(flash(&app).contains("one tab is open"), "{:?}", flash(&app));
        }
        app.runtime.project_mut().pane_tabs = None;
        command(&mut app, "tab-order 1");
        assert!(flash(&app).contains("no pane open"), "{:?}", flash(&app));
    });
}

// ── What goes by a tab's number or place ──

/// `^a N` goes by the new numbers, and `^a ^a` to the tab it would have gone to,
/// wherever that is now.
#[test]
fn the_keys_follow_the_new_order() {
    three(|app, _| {
        // `aa` in view, and `cc` the one before it.
        ctrl_a(app, key('1'));
        app.set_pane_focus(false);
        command(app, "tab-order 3");
        assert_eq!(order(app), ["bb", "cc", "aa"], "{:?}", app.flash_text());
        let back = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
        ctrl_a(app, back);
        assert_eq!(in_view(app), "cc", "^a ^a went elsewhere");
        ctrl_a(app, back);
        assert_eq!(in_view(app), "aa", "and back");
        for (n, label) in [('1', "bb"), ('2', "cc"), ('3', "aa")] {
            ctrl_a(app, key(n));
            assert_eq!(in_view(app), label, "^a {n}");
        }
        ctrl_a(app, key('n'));
        assert_eq!(in_view(app), "bb", "^a n goes round from the last");
    });
}

/// A saved session has the tabs in the new order and the same one in view.
#[test]
fn a_saved_session_keeps_the_new_order() {
    three(|app, tmp| {
        app.state.session_id = Some(500);
        command(app, "tab-order 1");
        app.save_session();
        let saved = read_manifest(tmp.path(), 500);
        let project = &saved["projects"][0];
        let labels = project["tabs"].as_array().expect("tabs").iter();
        let labels: Vec<_> = labels.map(|t| t["label"].clone()).collect();
        assert_eq!(labels, [json!("cc"), json!("aa"), json!("bb")]);
        assert_eq!(project["active_tab"], json!(0));
    });
}

/// A move changes what a save keeps, so the autosave sees it, though the same
/// tab is in view at the same place.
#[test]
fn the_autosave_sees_a_move() {
    three(|app, _| {
        let before = app.session_fingerprint();
        command(app, "tab-order 2");
        assert_ne!(app.session_fingerprint(), before);
    });
}

/// `:detach tab N` takes the tab that has the number now.
#[test]
fn detach_tab_n_names_the_tab_at_n_now() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.join("work");
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        for name in ["aa", "bb"] {
            app.open_tab_outside_a_jar("cat", &dir);
            tabs(&mut app).active_info_mut().label = TabLabel::new(name.to_owned());
        }
        app.set_pane_focus(false);
        command(&mut app, "tab-order 1");
        // Refused, as neither is in a jar, by the name of the tab it would take.
        for (n, name) in [("1", "bb"), ("2", "aa")] {
            command(&mut app, &format!("detach tab {n}"));
            let said = flash(&app);
            assert!(said.contains(&format!("can't detach tab {name}")), "{said}");
        }
    });
}

/// A tab still starting is moved before its program lands, which then lands in
/// it and in no other.
#[test]
fn a_start_under_way_lands_in_its_own_tab() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = named_tabs(&tmp, &["aa", "bb"], 80);
        let before = programs(&mut app);
        let dir = tmp.join("work");
        assert!(app.open_pane_tab_in("cat", &dir));
        tabs(&mut app).active_info_mut().label = TabLabel::new("cc".to_owned());
        let id = tabs(&mut app).active_info().id.clone();
        assert!(tabs(&mut app).active().starting(), "premise");
        app.set_pane_focus(false);
        command(&mut app, "tab-order 1");
        assert_eq!(order(&mut app), ["cc", "aa", "bb"]);
        app.land_started_pane();
        let first = &tabs(&mut app).tabs()[0];
        assert_eq!(first.info.id, id);
        assert!(!first.pane.starting() && first.pane.process_id().is_some());
        let mut now = programs(&mut app);
        now.retain(|(other, _)| *other != id);
        assert_eq!(now, before, "the others were touched");
        let all = programs(&mut app);
        ran_on(&mut app, &all);
    });
}

/// `^a v` takes a moment to read the tab's history. A move meanwhile leaves it
/// that tab's, and the tab now at its old place isn't taken for it.
#[test]
fn a_history_being_opened_follows_its_tab() {
    for goes_away in [false, true] {
        three(|app, _| {
            app.open_pane_scroll_pager();
            let due = app.runtime.pane_scroll_settle.expect("premise").0;
            command(app, "tab-order 1");
            if goes_away {
                ctrl_a(app, key('3'));
                assert_eq!(in_view(app), "bb", "premise: where cc was");
            }
            let taken = app.settle_pane_scroll(due, &mut RunCtx::for_test());
            assert_eq!(taken, !goes_away);
        });
    }
}

/// The same when the tab that moves is another, the user having gone to it and
/// back: the history is still that of the tab they asked in.
#[test]
fn a_history_being_opened_is_not_the_moved_tabs() {
    three(|app, _| {
        ctrl_a(app, key('1'));
        app.open_pane_scroll_pager();
        let due = app.runtime.pane_scroll_settle.expect("premise").0;
        ctrl_a(app, key('3'));
        command(app, "tab-order 1");
        assert!(
            !app.settle_pane_scroll(
                due - std::time::Duration::from_nanos(1),
                &mut RunCtx::for_test()
            ),
            "premise: it isn't due"
        );
        ctrl_a(app, key('2'));
        assert_eq!(in_view(app), "aa", "premise");
        assert!(app.settle_pane_scroll(due, &mut RunCtx::for_test()));
    });
}

/// Name the tab at `tab` of the first project.
fn name(t: &mut Many, tab: usize, name: &str) {
    t.edit(0, tab, |info| info.label = TabLabel::new(name.to_owned()));
}

/// The board, open, shows the new numbers.
#[test]
fn the_boards_rows_follow() {
    with_projects(&["aproj", "bproj"], 0, |t| {
        for (i, label) in ["ada", "bob", "zoe"].into_iter().enumerate() {
            t.reports(0, crate::pane::AgentActivity::Working);
            name(t, i, label);
        }
        board(t);
        t.app.dispatch_command("tab-order 1");
        t.app.settle_agent_board(t.at(5), &mut RunCtx::for_test());
        let lines = board_lines(&t.app).expect("the board stays open");
        for (label, place) in [("zoe", "aproj:1"), ("ada", "aproj:2"), ("bob", "aproj:3")] {
            let row = lines.iter().find(|l| l.contains(label)).expect("a row");
            assert!(row.contains(place), "{label}: {row:?}");
        }
    });
}

/// A claim is shown by its tab's number now, in the status bar and in a menu
/// that is open, where the key it names goes to that tab.
#[test]
fn a_claim_is_shown_by_the_new_number() {
    files(|t| {
        for _ in 0..3 {
            t.agent(0);
        }
        claims(t, 0, 0, &["src/a.rs"]);
        assert_eq!(said(t).as_deref(), Some("claimed:claude@1"), "premise");
        t.app.open_entry_menu();
        t.app.dispatch_command("tab-order 1");
        assert_eq!(said(t).as_deref(), Some("claimed:claude@2"));
        let hint = t.app.view.chord_hint.as_ref().expect("the menu is open");
        assert!(
            hint.rows.iter().any(|(key, _)| key == "^a 2"),
            "{:?}",
            hint.rows
        );
    });
}

/// `Space !` goes on from the agent it went to last, though that one has moved
/// and waits no more: the next is the one after its place now.
#[test]
fn space_bang_goes_on_from_the_moved_tab() {
    use crate::pane::AgentActivity::Error;
    with_projects(&["aproj"], 0, |t| {
        // No time is known for a program that failed, so these go by place.
        for _ in 0..4 {
            let tab = t.agent(0);
            t.edit(0, tab, |info| info.activity = Error);
        }
        // From the last, round to the first, and on to the second.
        for tab in [0, 1] {
            super::projects_open::leader(&mut t.app, '!');
            assert_eq!(whereabouts(t), (0, tab), "premise");
            t.app.set_pane_focus(false);
        }
        t.edit(0, 1, |info| {
            info.activity = crate::pane::AgentActivity::Working;
        });
        command(&mut t.app, "tab-order 1");
        super::projects_open::leader(&mut t.app, '!');
        assert_eq!(whereabouts(t), (0, 1), "it passed over the next one");
    });
}

/// The question of `:start-held` shows each tab by its number now.
#[test]
fn the_question_about_held_tabs_follows() {
    three(|app, _| {
        for i in [0, 2] {
            tabs(app).tabs_mut()[i].info.copy_of = Some("elsewhere".into());
        }
        command(app, "start-held");
        let rows = |app: &App| match &app.state.mode {
            Mode::Prompting(Prompt {
                kind: PromptKind::StartHeld { tabs, .. },
                ..
            }) => tabs
                .iter()
                .map(|t| t.row.split(':').next().unwrap().to_owned())
                .collect::<Vec<_>>(),
            _ => panic!("no question"),
        };
        assert_eq!(rows(app), ["tab 1", "tab 3"], "premise");
        // As a script that ends meanwhile does.
        app.dispatch_command("tab-order 1");
        assert_eq!(rows(app), ["tab 1", "tab 2"]);
        app.handle_key(key('n')).unwrap();
    });
}

/// A question about closing or restarting the tab in view is still about it
/// once a script has moved it: `y` does that to it, in its new place, and to no
/// other.
#[test]
fn an_open_question_is_answered_for_the_moved_tab() {
    let labels = |app: &mut App| {
        let tabs = tabs(app).tabs().iter();
        tabs.map(|t| t.info.shown_label()).collect::<Vec<_>>()
    };
    for closes in [true, false] {
        let tmp = short_dir();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = named_tabs(&tmp, &["aa", "bb", "cc"], 80);
            let before = programs(&mut app);
            let asked = tabs(&mut app).active_info().id.clone();
            if closes {
                app.close_active_tab();
            } else {
                app.restart_active_tab();
            }
            assert!(matches!(app.state.mode, Mode::Prompting(_)), "premise");
            app.dispatch_command("tab-order 1");
            app.handle_key(key('y')).unwrap();
            app.land_starting_tabs();
            let expected: &[&str] = if closes {
                &["aa", "bb"]
            } else {
                &["cc", "aa", "bb"]
            };
            assert_eq!(labels(&mut app), expected, "{:?}", app.flash_text());
            let now = programs(&mut app);
            let mut others = before.iter().filter(|(id, _)| *id != asked);
            assert!(others.all(|other| now.contains(other)), "{now:?}");
            assert!(now.iter().all(|(id, _)| *id != asked), "it went on");
            ran_on(&mut app, &now);
        });
    }
}

/// Lines held for a shell stay its own: its line says so wherever it is, and
/// `^a >` sends them to it.
#[test]
fn held_lines_go_with_their_tab() {
    use super::held_lines::tab_line;
    use super::jar_paste::{Slow, paste};
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("sh", "ready");
        assert!(app.open_landed_tab_in("cat", slow.dir.path()));
        ctrl_a(&mut app, key('1'));
        paste(&mut app, "one\ntwo\n");
        assert!(tabs(&mut app).active().lines_held().is_some(), "premise");
        app.dispatch_command("tab-order 2");
        let line = tab_line(&mut app, 160);
        assert!(line.contains("2 lines") && line.contains("held"), "{line}");
        ctrl_a(&mut app, key('1'));
        let said = flash(&app);
        assert!(said.contains("2 lines") && said.contains("tab 2"), "{said}");
        let line = tab_line(&mut app, 160);
        assert!(!line.contains("^a >"), "the other tab holds none: {line}");
        ctrl_a(&mut app, key('2'));
        slow.goes_on();
        shows(&mut app, "ready");
        super::held_lines::ctrl_a(&mut app, KeyCode::Char('>'));
        let got = slow.got_up_to(&mut app, '\n');
        end_all(&mut app);
        assert_eq!(got, "one\ntwo\n");
    });
}

/// End every tab's program, which outlives this test otherwise.
fn end_all(app: &mut App) {
    for tab in tabs(app).tabs_mut() {
        let end = std::time::Duration::from_millis(500);
        tab.pane.shutdown_reporting(end, || {});
    }
}

/// The agent strip is that of the agent in view, which a move leaves in view:
/// its rows stay, and it reads that tab's session.
#[test]
fn the_agent_strip_stays_its_tabs() {
    const SESSIONS: [&str; 2] = [
        "11111111-1111-4111-8111-111111111111",
        "22222222-2222-4222-8222-222222222222",
    ];
    with_projects(&["aproj"], 0, |t| {
        let home = t.home(0);
        t.app.view.term_size = (120, 40);
        for session in SESSIONS {
            let tab = t.agent(0);
            t.edit(0, tab, |info| {
                info.live_session_id = Some(session.to_owned());
                info.claude_home = Some(home.clone());
            });
        }
        let app = &mut t.app;
        app.state.active_project_mut().pane.agent_hud.choice =
            Some(crate::config::AgentHudMode::Full);
        assert!(app.open_landed_tab_in("cat", &home), "a tab with no strip");
        ctrl_a(app, key('2'));
        let read = |app: &App| app.agent_hud_target().map(|to| (to.pane_id, to.session_id));
        let strip = |app: &App| app.frame_layout(Rect::new(0, 0, 120, 40)).agent_hud;
        let (was, rows) = (read(app), strip(app));
        assert_eq!(was.as_ref().expect("premise").1, SESSIONS[1]);
        assert!(rows.is_some(), "premise");
        for n in [1, 3, 2] {
            app.dispatch_command(&format!("tab-order {n}"));
            app.settle_agent_hud(app.view.started_at, &mut RunCtx::for_test());
            assert_eq!(read(app), was, "at {n}");
            assert_eq!(strip(app), rows, "at {n}");
            let binding = app.state.active_project().pane.agent_hud.binding.as_ref();
            let to = app.agent_hud_target().expect("premise");
            assert!(
                binding.is_some_and(|b| to.matches(b)),
                "at {n}: {binding:?}"
            );
        }
    });
}

/// A tab moved while its jar is being taken back is the one that comes back,
/// with what was typed to it meanwhile.
#[test]
fn a_tab_being_taken_back_comes_back_where_it_is_now() {
    use super::jar_start::{built_jar, jar_app, lapse, type_into};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        for name in ["aa", "bb", "cc"] {
            assert!(app.open_landed_tab_in("cat", dir.path()));
            tabs(&mut app).active_info_mut().label = TabLabel::new(name.to_owned());
        }
        let before = programs(&mut app);
        lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        assert!(tabs(&mut app).active().starting(), "premise");
        app.dispatch_command("tab-order 1");
        type_into(&mut app, b"meanwhile\r");
        app.land_starting_tabs();
        assert_eq!(in_view(&mut app), "cc");
        shows(&mut app, "meanwhile");
        ran_on(&mut app, &before);
        assert_eq!(order(&mut app), ["cc", "aa", "bb"]);
        end_all(&mut app);
    });
}

/// `:tab-order +1` isn't a place: it moves nothing, where a user may mean one
/// place on.
#[test]
fn a_signed_number_is_no_place() {
    three(|app, _| {
        for arg in ["+1", "+2"] {
            command(app, &format!("tab-order {arg}"));
            assert!(flash(app).contains("1–3"), "{arg}: {:?}", flash(app));
            assert_eq!(order(app), ["aa", "bb", "cc"], "{arg}");
        }
    });
}

// ── The actions, by a key and by a script ──

/// `pane_tab_move_left` and `pane_tab_move_right`, bound with `map`, move the
/// tab by one place and stop at the ends. An absolute place can be bound too.
#[test]
fn bound_keys_move_the_tab_one_place() {
    three(|app, _| {
        bind(
            app,
            &[
                "map Y pane_tab_move_left",
                "map Z pane_tab_move_right",
                "map T command tab-order 1",
            ],
        );
        for (c, expected) in [
            ('Y', ["aa", "cc", "bb"]),
            ('Y', ["cc", "aa", "bb"]),
            ('Y', ["cc", "aa", "bb"]),
            ('Z', ["aa", "cc", "bb"]),
            ('Z', ["aa", "bb", "cc"]),
            ('Z', ["aa", "bb", "cc"]),
            ('T', ["cc", "aa", "bb"]),
        ] {
            app.handle_key(key(c)).unwrap();
            assert_eq!(order(app), expected, "{c}: {:?}", app.flash_text());
            assert_eq!(in_view(app), "cc");
        }
    });
}

/// A move by a key while a tab is being renamed ends that prompt, as going to
/// another tab does, so the name typed isn't left waiting for an answer.
#[test]
fn a_move_ends_the_rename_prompt() {
    use crate::keymap::Action;
    three(|app, _| {
        for (action, expected) in [
            (Action::PaneTabMoveLeft, ["aa", "cc", "bb"]),
            (Action::PaneTabMoveRight, ["aa", "bb", "cc"]),
        ] {
            app.apply(&Action::PaneRenameTab).unwrap();
            assert!(matches!(app.state.mode, Mode::Prompting(_)), "premise");
            app.apply(&action).unwrap();
            assert!(matches!(app.state.mode, Mode::Normal), "{action:?}");
            assert_eq!(order(app), expected);
        }
    });
}

/// Run `:mine`, whose body is `body`, to its end.
fn script(app: &mut App, tmp: &TestDir, body: &str) {
    let (tx, _rx) = std::sync::mpsc::channel();
    app.runtime.pane_wake_tx = Some(tx.clone());
    app.runtime.lua = Some(LuaWorker::spawn(move || {
        let _ = tx.send(Message::Wake(Wake::Lua));
    }));
    let config = tmp.join("config");
    std::fs::create_dir_all(&config).unwrap();
    let init = format!("spyc.command('mine', function() {body} end)");
    std::fs::write(config.join("init.lua"), init).unwrap();
    crate::state::with_config_root(&config, || app.load_init_lua());
    let ended = |app: &mut App| {
        crate::patience::until("the script", std::time::Duration::from_millis(1), || {
            app.handle_lua_done();
            app.runtime.lua_inflight.is_none()
        });
    };
    ended(app);
    command(app, "mine");
    ended(app);
}

#[test]
fn a_script_moves_the_tab_by_the_actions() {
    three(|app, tmp| {
        script(app, tmp, "spyc.action('pane_tab_move_left', 2)");
        assert_eq!(order(app), ["cc", "aa", "bb"], "{:?}", app.flash_text());
        script(app, tmp, "spyc.action('pane_tab_move_right')");
        assert_eq!(order(app), ["aa", "cc", "bb"], "{:?}", app.flash_text());
    });
}

#[test]
fn a_script_moves_the_tab_by_the_command() {
    three(|app, tmp| {
        script(app, tmp, "spyc.cmd('tab-order 2')");
        assert_eq!(order(app), ["aa", "cc", "bb"], "{:?}", app.flash_text());
    });
}

/// `spyc.tabs()` lists the project's tabs in order: each one's number, name and
/// agent, and which is in view.
#[test]
fn a_script_reads_the_tabs_in_order() {
    three(|app, tmp| {
        command(app, "tab-order 1");
        tabs(app).tabs_mut()[2].info.command = "claude".to_owned();
        script(
            app,
            tmp,
            "local out = {} \
             for _, t in ipairs(spyc.tabs()) do \
               out[#out + 1] = t.number .. t.name .. (t.agent or '-') .. (t.active and '*' or '') \
             end \
             spyc.notify(table.concat(out, ' '))",
        );
        assert_eq!(flash(app), "1cc-* 2aa- 3bbclaude");
    });
}

/// The tab in view isn't always the first: `active` is its own.
#[test]
fn a_script_is_told_which_tab_is_in_view() {
    three(|app, tmp| {
        command(app, "tab-order 2");
        script(
            app,
            tmp,
            "for _, t in ipairs(spyc.tabs()) do \
               if t.active then spyc.notify(t.number .. t.name) end \
             end",
        );
        assert_eq!(flash(app), "2cc");
    });
}
