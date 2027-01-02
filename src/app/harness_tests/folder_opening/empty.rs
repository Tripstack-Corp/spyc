//! A folder is said to be empty once it was read and holds nothing, never while
//! it is still to be read or the column is on its way to another.

use super::jumps::{land_all, open_b};
use super::*;
use crate::app::state::{Commander, Side};

/// Whether a column of the frame drawn now says its folder is empty.
fn says_empty(on: &mut Loop) -> bool {
    let backend = ratatui::backend::TestBackend::new(100, 32);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| on.app.render(f)).unwrap();
    let cells = &terminal.backend().buffer().content;
    let text: String = cells.iter().map(ratatui::buffer::Cell::symbol).collect();
    text.contains("This folder is empty")
}

/// `root/here/0dir`, which holds nothing.
fn nothing_in(on: &Loop) -> PathBuf {
    on.here.join("0dir")
}

/// The column as at a launch in `dir`, its folder still to be read.
fn launch_in(on: &mut Loop, dir: &Path) {
    let unread = Commander::unread_at(dir, &on.app.state.active_project().config);
    *on.app.state.cur_mut() = unread;
    on.app.open_at_launch();
}

#[test]
fn a_launch_folder_is_empty_only_once_read() {
    with_loop(|on| {
        let dir = nothing_in(on);
        let slow = ReadWatch::holding(&dir);
        launch_in(on, &dir);
        slow.until_held();
        assert!(!says_empty(on), "said before it was read");
        slow.let_go();
        on.land();
        assert_eq!(on.dir(), dir, "premise: it is open");
        assert!(says_empty(on), "not said once it was read");
    });
}

type Opens = fn(&mut Loop, &Path);

/// Restore a session's column `b`, in `dir`.
fn restore_b(on: &mut Loop, dir: &Path) {
    let saved = crate::state::sessions::SavedVsplit {
        width_pct: 42,
        full_height: false,
        focus_right: false,
        preview_path: None,
        right_cwd: Some(dir.to_path_buf()),
        right_column: None,
    };
    on.app.restore_vsplit(&saved, false);
}

/// A column `b` that a session restores, and one the user opens.
#[test]
fn a_column_b_is_empty_only_once_read() {
    for (how, open) in [("restored", restore_b as Opens), ("^s n", open_b)] {
        with_loop(|on| {
            let dir = nothing_in(on);
            let slow = ReadWatch::holding(&dir);
            open(on, &dir);
            slow.until_held();
            assert!(on.app.state.get_col(Side::Right).is_some(), "premise");
            assert!(!says_empty(on), "{how}: said before it was read");
            slow.let_go();
            land_all(on);
            let b = &on.app.state.col(Side::Right).listing.dir;
            assert_eq!(*b, dir, "premise: {how}");
            assert!(says_empty(on), "{how}: not said once it was read");
        });
    }
}

/// A folder that can't be read isn't known to hold nothing.
#[test]
fn a_folder_that_could_not_be_read_is_not_empty() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |dir: &Path, mode| {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    with_loop(|on| {
        let dir = nothing_in(on);
        mode(&dir, 0o000);
        launch_in(on, &dir);
        land_all(on);
        let said = on.said().to_owned();
        let empty = says_empty(on);
        mode(&dir, 0o700);
        assert!(!said.is_empty(), "premise: the refusal is said");
        assert!(!empty, "said of a folder no one could read: {said}");
    });
}

/// On the way from an empty folder to a slow one, the words are gone while the
/// prompt row says `opening`, and back once `Esc` gives that up.
#[test]
fn a_folder_that_is_being_left_is_not_said_to_be_empty() {
    with_loop(|on| {
        let dir = nothing_in(on);
        on.app.state.chdir(&dir).unwrap();
        assert!(says_empty(on), "premise");
        let slow = ReadWatch::holding(&on.sub);
        on.keys(":cd ../sub\n");
        slow.until_held();
        let opening = on.app.state.cur_mut().opening.as_mut();
        opening.expect("premise: it opens").shown = true;
        assert!(!says_empty(on), "said as another opens");
        on.press(KeyCode::Esc);
        assert!(says_empty(on), "not said once that is given up");
        slow.let_go();
        on.land();
    });
}
