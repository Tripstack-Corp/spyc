//! `^a u` opens only where its labels can be drawn: an unseen picker would
//! take the next keys, and one of them could copy or open something.

use super::clicks::drawn;
use super::*;

const URL: &str = "https://example.com/a";

/// An app whose pane shows [`URL`], in the pane.
fn over_a_url(check: impl FnOnce(&mut App)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.view.term_size = (100, 30);
        let wake = app.make_pane_wake();
        let pane = crate::pane::Pane::spawn(
            &format!("/bin/sh -c 'echo {URL}; exec tail -f /dev/null'"),
            12,
            100,
            tmp.path(),
            &app.view.project().context_path,
            wake,
        )
        .unwrap();
        let info = crate::pane::tabs::TabInfo::new("sh", tmp.path());
        app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(
            crate::pane::tabs::TabEntry::new(pane, info),
        ));
        app.state.active_project_mut().focus = state::Focus::Pane;
        let mut patience = crate::patience::Patience::new("the URL to reach the pane");
        loop {
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.active_mut().drain_output();
            if tabs
                .active()
                .visible_lines()
                .iter()
                .any(|l| l.contains(URL))
            {
                break;
            }
            patience.tick(|| "the URL never reached the pane".to_string());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        check(&mut app);
    });
}

/// `^a u`, as typed.
fn quick_select(app: &mut App) {
    for (code, modifiers) in [
        (KeyCode::Char('a'), KeyModifiers::CONTROL),
        (KeyCode::Char('u'), KeyModifiers::NONE),
    ] {
        app.handle_key(KeyEvent::new(code, modifiers)).unwrap();
    }
}

/// The pane's URL with its first letter under a label.
fn label_drawn(app: &mut App) -> bool {
    let theme = app.view.theme.pick;
    let buf = drawn(app);
    (0..buf.area.height).any(|y| {
        (0..buf.area.width).any(|x| buf[(x, y)].bg == theme && buf[(x, y)].symbol() == "a")
    })
}

#[test]
fn ctrl_a_u_labels_the_live_pane() {
    over_a_url(|app| {
        quick_select(app);
        assert!(app.view.quick_select.is_some(), "{:?}", app.flash_text());
        assert!(label_drawn(app), "the label isn't drawn");
    });
}

/// Under `^a v` the live pane isn't drawn, so nothing opens, and the keys stay
/// the scrollback's.
#[test]
fn over_the_scrollback_ctrl_a_u_says_to_leave_it_first() {
    over_a_url(|app| {
        app.install_lower_pane_scroll_view("scrollback".into(), vec!["an old line".into()], None);
        quick_select(app);
        assert!(app.view.quick_select.is_none(), "an unseen picker opened");
        let flash = app.flash_text().unwrap_or_default();
        assert!(
            flash.contains("Esc") && flash.contains("scrollback"),
            "{flash}"
        );
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert!(app.view.project().scroll_pager.is_none(), "Esc leaves it");
        quick_select(app);
        assert!(label_drawn(app), "and then ^a u labels the pane");
    });
}

/// The same with the pane off the screen: hidden, or behind a zoomed column.
#[test]
fn with_the_pane_not_shown_ctrl_a_u_opens_nothing() {
    over_a_url(|app| {
        app.state.active_project_mut().pane.pane_hidden = true;
        quick_select(app);
        assert!(app.view.quick_select.is_none(), "opened for a hidden pane");
        app.state.active_project_mut().pane.pane_hidden = false;
        app.state.active_project_mut().pane.zoom = state::ZoomTarget::TopList;
        quick_select(app);
        assert!(app.view.quick_select.is_none(), "opened behind a zoom");
    });
}

/// Under a `D` pager the pane is drawn, and its labels with it.
#[test]
fn under_a_d_pager_the_labels_are_drawn() {
    over_a_url(|app| {
        let mut above = PagerView::new_plain("above", vec!["a line".into()]);
        above.mount = crate::ui::pager::Mount::TopPane;
        app.view.project_mut().pager = Some(above);
        quick_select(app);
        assert!(app.view.quick_select.is_some(), "{:?}", app.flash_text());
        assert!(label_drawn(app), "the label isn't drawn");
    });
}

/// And under a `V` editor.
#[test]
fn under_an_editor_the_labels_are_drawn() {
    over_a_url(|app| {
        let wake = app.make_pane_wake();
        let dir = app.state.cur().listing.dir.clone();
        app.runtime.project_mut().top_overlay = Some(
            crate::pane::Pane::spawn("cat", 10, 100, &dir, &app.view.project().context_path, wake)
                .unwrap(),
        );
        quick_select(app);
        assert!(app.view.quick_select.is_some(), "{:?}", app.flash_text());
        assert!(label_drawn(app), "the label isn't drawn");
    });
}
