//! A test's tabs run in a jar, in a place of the test's own: an app with none
//! starts nothing, so no test reaches the user's own runtime directory, and
//! one that opened a tab there is told it didn't open.

use super::*;

/// `App::test_app` alone has no place for a jar: neither a tab nor a capture
/// runs anything, and each says what the test is to do.
#[test]
fn an_app_with_no_place_for_a_jar_starts_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let ran = tmp.path().join("ran");
        let cmd = format!("touch {}", ran.display());
        let mut app = App::test_app(tmp.path().to_path_buf());
        assert!(!app.open_landed_tab_in(&cmd, tmp.path()), "the tab opened");
        app.start_landed_capture(&cmd, "touch", "touch");
        super::jar_start::eventually("the capture to say what to do", || {
            super::jar_captures::shown(&mut app).contains("test_app_in_jars")
        });
        assert!(!ran.exists(), "a program ran");
    });
}

/// A tab whose start its jar refused runs nothing, so a test that opened it is
/// told it didn't open.
#[test]
fn a_tab_whose_start_was_refused_is_not_said_to_have_opened() {
    let tmp = crate::pane::jar::test_dir::TestDir::new("jg");
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
        assert!(app.open_landed_tab_in("cat", tmp.path()), "premise");
        assert!(!app.open_landed_tab_in("cat", &tmp.path().join("gone")));
    });
}
