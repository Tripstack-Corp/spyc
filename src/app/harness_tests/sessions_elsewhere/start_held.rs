//! #2018: `:start-held`, and its row in a held tab's menu, start every tab a
//! copy of a session held in the project in view, asked once, each named.

use super::super::jar_start::{eventually, tabs};
use super::*;
use std::path::Path;

/// A program that adds its pid to `noted`, a line a start. Its command
/// carries a token in an assignment and a character that reorders text.
fn noting(noted: &Path) -> String {
    format!(
        "TOKEN=hunter2 sh -c 'echo $$ >> {}; exec cat' \u{202e}arg",
        noted.display()
    )
}

/// A copy of a session saved elsewhere: a shell, started, and two tabs' own
/// programs, held, which note their starts in `dir/one` and `dir/two`. The
/// shell's tab is in view.
fn copy_holding_two(jars: &TestDir, dir: &Path) -> App {
    elsewhere::save_with(
        1,
        "COPY_TEST",
        crate_root(),
        vec![
            elsewhere::built_tab("sh", dir),
            elsewhere::plain_tab(&noting(&dir.join("one")), dir),
            elsewhere::plain_tab(&noting(&dir.join("two")), dir),
        ],
    );
    let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
    app.show_session_picker();
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('c'));
    app.land_starting_tabs();
    assert!(restored(&app), "premise: the copy was restored");
    tabs(&mut app).switch_to(0);
    assert_eq!(held(&mut app), [false, true, true], "premise");
    app
}

/// Whether each of the active project's tabs is unstarted.
fn held(app: &mut App) -> Vec<bool> {
    (0..tabs(app).len()).map(|i| unstarted(app, i)).collect()
}

fn with_a_copy(test: impl FnOnce(&mut App, &Path)) {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        test(&mut copy_holding_two(&tmp, &dir), &dir);
    });
}

fn asks(app: &App) -> bool {
    matches!(app.state.mode, Mode::Prompting(_))
}

/// `code`, typed once a frame showed the question.
fn answers(app: &mut App, code: KeyCode) {
    app.note_frame_drawn(app.runtime.inputs_handled);
    app.runtime.inputs_handled += 1;
    press(app, code);
}

/// What the screen shows, row by row.
fn drawn(app: &mut App) -> String {
    let backend = ratatui::backend::TestBackend::new(110, 30);
    let mut terminal = ratatui::Terminal::new(backend).expect("a terminal");
    terminal.draw(|f| app.render(f)).expect("a frame");
    let buf = terminal.backend().buffer().clone();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .chain(["\n"])
                .collect::<String>()
        })
        .collect()
}

/// It asks once, naming how many and each command, cleaned, and a token in
/// one never; anything but `y` starts none.
#[test]
fn start_held_asks_naming_each_command_and_only_y_starts_them() {
    with_a_copy(|app, dir| {
        for answer in [KeyCode::Char('n'), KeyCode::Esc, KeyCode::Enter] {
            let _ = app.dispatch_command("start-held");
            assert!(asks(app), "it doesn't ask: {:?}", app.flash_text());
            let shown = drawn(app);
            assert!(shown.contains("Start 2 held tabs?"), "{shown}");
            assert!(shown.contains(elsewhere::HOST), "{shown}");
            for tab in ["tab 2: ", "tab 3: "] {
                assert!(shown.contains(tab), "{tab} isn't named: {shown}");
            }
            assert_eq!(shown.matches("TOKEN=").count(), 2, "{shown}");
            assert!(!shown.contains("hunter2"), "a token is shown: {shown}");
            assert!(!shown.contains('\u{202e}'), "a command isn't cleaned");
            answers(app, answer);
            assert!(!asks(app), "{answer:?} left it open");
            assert_eq!(held(app), [false, true, true], "{answer:?} started one");
        }
        assert!(!dir.join("one").exists() && !dir.join("two").exists());
    });
}

/// A `y` typed before a frame showed the question starts none, and the
/// question stays.
#[test]
fn a_y_typed_before_the_question_is_drawn_starts_none() {
    with_a_copy(|app, dir| {
        let _ = app.dispatch_command("start-held");
        app.runtime.inputs_handled += 1;
        press(app, KeyCode::Char('y'));
        assert!(asks(app), "a key typed ahead answered it");
        assert_eq!(held(app), [false, true, true], "it started one");
        answers(app, KeyCode::Char('n'));
        assert!(!asks(app));
        assert!(!dir.join("one").exists() && !dir.join("two").exists());
    });
}

/// `y` starts each once, the tab in view and the focus staying as they were,
/// and there is nothing left for a second one to ask about.
#[test]
fn start_held_starts_every_held_tab_once() {
    with_a_copy(|app, dir| {
        app.state.active_project_mut().focus = state::Focus::FileList;
        let _ = app.dispatch_command("start-held");
        answers(app, KeyCode::Char('y'));
        assert_eq!(tabs(app).active_index(), 0, "it changed the tab in view");
        assert_eq!(app.state.active_project().focus, state::Focus::FileList);
        assert!(
            (app.flash_text()).is_some_and(|f| f.contains("starting 2 held tabs")),
            "{:?}",
            app.flash_text()
        );
        for noted in ["one", "two"] {
            eventually("the held program to start", || {
                app.apply_pane_starts();
                std::fs::read_to_string(dir.join(noted)).is_ok_and(|s| s.ends_with('\n'))
            });
        }
        let _ = app.dispatch_command("start-held");
        assert!(!asks(app), "it asks about tabs that have started");
        assert!(
            (app.flash_text()).is_some_and(|f| f.contains("no held tab")),
            "{:?}",
            app.flash_text()
        );
        for noted in ["one", "two"] {
            let starts = std::fs::read_to_string(dir.join(noted)).unwrap_or_default();
            assert_eq!(starts.lines().count(), 1, "{noted} started again: {starts}");
        }
    });
}

/// A tab started while the question is up isn't started again.
#[test]
fn a_tab_gone_since_the_question_is_not_started_again() {
    with_a_copy(|app, dir| {
        let _ = app.dispatch_command("start-held");
        app.restart_tab_now(1);
        app.land_starting_tabs();
        let started = tabs(app).tabs()[1].info.id.clone();
        answers(app, KeyCode::Char('y'));
        eventually("the other held program to start", || {
            app.apply_pane_starts();
            std::fs::read_to_string(dir.join("two")).is_ok_and(|s| s.ends_with('\n'))
        });
        assert_eq!(tabs(app).tabs()[1].info.id, started, "it started twice");
    });
}

/// Another project's held tabs stay held, and aren't asked about, though
/// the one in view has one, which starts.
#[test]
fn another_projects_held_tabs_stay_held() {
    with_a_copy(|app, dir| {
        let copy = app.state.active;
        let home = dir.join("q");
        std::fs::create_dir_all(&home).expect("make q");
        let q = app.add_test_project(&home);
        app.make_active(q);
        assert!(app.open_landed_tab_in(&noting(&dir.join("q-ran")), &home));
        let info = tabs(app).active_info_mut();
        info.copy_of = Some(elsewhere::HOST.into());
        tabs(app)
            .active_mut()
            .shutdown_reporting(std::time::Duration::from_millis(500), || {});
        std::fs::remove_file(dir.join("q-ran")).ok();
        let _ = app.dispatch_command("start-held");
        assert!(asks(app), "{:?}", app.flash_text());
        assert!(drawn(app).contains("Start 1 held tab?"), "{}", drawn(app));
        answers(app, KeyCode::Char('y'));
        eventually("its own held tab to start", || {
            app.apply_pane_starts();
            std::fs::read_to_string(dir.join("q-ran")).is_ok_and(|s| s.ends_with('\n'))
        });
        app.make_active(copy);
        assert_eq!(held(app), [false, true, true]);
        assert!(!dir.join("one").exists() && !dir.join("two").exists());
    });
}

/// A held tab's menu has the row, and no other tab's.
#[test]
fn only_a_held_tabs_menu_offers_it() {
    with_a_copy(|app, _| {
        for (idx, offers) in [(0, false), (1, true)] {
            tabs(app).switch_to(idx);
            app.state.active_project_mut().focus = state::Focus::Pane;
            let _ = app.open_tab_menu();
            let shown = drawn(app);
            assert!(app.menu_is_open(), "premise: the menu is open");
            assert_eq!(shown.contains(":start-held"), offers, "tab {idx}: {shown}");
            press(app, KeyCode::Esc);
        }
    });
}
