//! The help (`H`) covers one view and gives that one back: each tab's, each
//! project's and each column's its own.

use super::*;
use crate::ui::pager::{Mount, PAGER_HELP_TITLE, SCROLLBACK_HELP_TITLE};

/// A conversation of 90 lines, each with `name` in it.
fn talk(name: &str) -> TranscriptPart {
    let mut doc = TranscriptDoc::default();
    doc.lines
        .extend((0..90).map(|i| format!("{name} says {i}").into()));
    let above = Some(0);
    TranscriptPart { doc, above }
}

fn title(app: &App) -> Option<&str> {
    let view = app.view.project().scroll_pager.as_ref();
    view.map(|view| view.title.as_str())
}

fn to_tab(app: &mut App, tab: usize) {
    app.go_to_tab(|tabs| tabs.switch_to(tab));
}

/// `H` over the views of two tabs in turn, whichever is closed first and
/// however often `H` turned its page: each tab has its own conversation back,
/// and the one that was loading is whole.
#[test]
fn each_tabs_help_gives_back_that_tabs_view() {
    for (back_first, turns) in [(false, 1), (true, 1), (false, 2), (true, 2)] {
        loading(|app, parts, _| {
            let case = format!("the other closed first {back_first}, H {turns} times");
            press(app, KeyCode::PageUp);
            let before = shown(app);
            let help =
                |app: &mut App| (0..turns).for_each(|_| drop(press(app, KeyCode::Char('H'))));
            help(app);
            to_tab(app, 1);
            assert_eq!(title(app), None, "{case}: the help is the first tab's");
            let other = app.hand_fed_transcript();
            land(app, &other, talk("tab 2"));
            help(app);
            if back_first {
                press(app, KeyCode::Esc);
                assert!(screen(app).contains("tab 2 says 89"), "{case}");
            }

            to_tab(app, 0);
            land(app, parts, part(0, 2400, Some(0)));
            let page = [SCROLLBACK_HELP_TITLE, PAGER_HELP_TITLE][turns - 1];
            assert_eq!(title(app), Some(page), "{case}: the help is still open");
            press(app, KeyCode::Esc);
            assert_eq!(shown(app), before, "{case}");
            app.drain_pager_stream();
            assert_eq!(shown(app), before, "{case}");
            assert_whole(app);

            to_tab(app, 1);
            if !back_first {
                press(app, KeyCode::Esc);
            }
            assert!(screen(app).contains("tab 2 says 89"), "{case}");
        });
    }
}

/// The same with the second view in another project.
#[test]
fn each_projects_help_gives_back_that_projects_view() {
    loading(|app, parts, dir| {
        press(app, KeyCode::PageUp);
        let before = shown(app);
        press(app, KeyCode::Char('H'));
        let first = app.state.active;
        let home = dir.join("other");
        std::fs::create_dir(&home).unwrap();
        let second = app.add_test_project(&home);
        app.switch_project(second);
        agent_tab(app, &home, "claude");
        let other = app.hand_fed_transcript();
        land(app, &other, talk("project 2"));
        press(app, KeyCode::Char('H'));

        app.switch_project(first);
        press(app, KeyCode::Esc);
        assert_eq!(shown(app), before);
        land(app, parts, part(0, 2400, Some(0)));
        assert_eq!(shown(app), before);
        assert_whole(app);

        app.switch_project(second);
        press(app, KeyCode::Esc);
        assert!(screen(app).contains("project 2 says 89"));
    });
}

/// A tab closed with its help open takes the reading under it along.
#[test]
fn a_tab_closed_under_its_help_ends_its_reading() {
    loading(|app, parts, _| {
        press(app, KeyCode::Char('H'));
        to_tab(app, 1);
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .switch_to(0);
        app.close_active_tab_now();
        app.drain_pager_stream();
        assert!(parts.send(talk("nobody")).is_err(), "it is still read for");
    });
}

fn doc(name: &str) -> PagerView {
    let mut view = PagerView::new_plain(name, vec![format!("{name}'s text")]);
    view.mount = Mount::TopPane;
    view
}

/// The help over a view of `b`'s gives nothing of `a`'s back: not a view that
/// another one took the place of, help and all, some time before.
#[test]
fn a_columns_help_gives_back_no_older_view() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let dir = app.state.active_project().left.listing.dir.clone();
        app.open_second_commander_at(&dir);
        app.apply(&Action::VsplitFocusLeft).unwrap();
        app.install_top_pager(doc("a's old page"));
        press(&mut app, KeyCode::Char('H'));
        app.recompute_focus();
        app.set_pager(PagerView::new_plain("output", vec!["done".to_owned()]));
        press(&mut app, KeyCode::Char('q'));
        assert!(app.view.project().pager.is_none());

        app.apply(&Action::VsplitFocusRight).unwrap();
        app.install_top_pager(doc("b's page"));
        press(&mut app, KeyCode::Char('H'));
        app.recompute_focus();
        press(&mut app, KeyCode::Esc);
        app.recompute_focus();
        let left = app.view.project().pager.as_ref();
        assert_eq!(left.map(|view| view.title.as_str()), None);
        let now = app.active_pager_ref().map(|view| view.title.as_str());
        assert_eq!(now, Some("b's page"));
    });
}

/// `Esc` in the help over a split's preview closes the help alone.
#[test]
fn a_previews_help_leaves_its_split_open() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let project = app.state.active_project_mut();
        project.vsplit = Some(state::VSplit {
            mode: state::VsplitMode::TopOnly,
            focus: state::Side::Right,
            width_pct: 50,
        });
        app.view.project_mut().right_pager = Some(doc("a preview"));
        press(&mut app, KeyCode::Char('H'));
        assert_eq!(app.active_pager_ref().unwrap().title, PAGER_HELP_TITLE);
        press(&mut app, KeyCode::Esc);
        assert!(app.view.project().pager.is_none());
        assert_eq!(app.active_pager_ref().unwrap().title, "a preview");
    });
}
