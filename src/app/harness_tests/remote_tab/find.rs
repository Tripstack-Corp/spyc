//! `F` in a column on another host (#2853): it looks for names below the folder
//! shown, there, and `Enter` goes to what it found there.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;

use super::column::{Column, with_column};
use super::marks::two_columns;
use super::odd_names::NAMES;
use super::*;
use crate::app::state::Side;

/// Press `F`, and wait until the host has said all it finds.
fn find(on: &mut Column) {
    on.app.state.flash = None;
    on.keys("F");
    assert!(on.app.runtime.find_picker.is_some(), "{}", on.said());
    eventually("the end of the look there", || {
        on.app.drain_find_picker();
        let picker = on.app.runtime.find_picker.as_ref();
        picker.is_none_or(|picker| picker.walk_complete)
    });
}

/// The rows the finder shows.
fn found(on: &Column) -> Vec<String> {
    let pager = on.app.view.project().pager.as_ref().expect("the finder");
    let content = pager.save_content();
    content.lines().map(str::to_string).collect()
}

fn title(on: &Column) -> String {
    let pager = on.app.view.project().pager.as_ref();
    pager.expect("the finder").title.clone()
}

#[test]
fn f_finds_a_name_below_the_folder_shown_there() {
    with_column("ff-find", |on| {
        std::fs::create_dir_all(on.srv.join("sub/deep")).unwrap();
        std::fs::write(on.srv.join("sub/deep/far.txt"), "far\n").unwrap();
        std::fs::write(on.srv.join("../above.txt"), "above\n").unwrap();
        on.far();
        find(on);
        let mut all = found(on);
        all.sort();
        let there = [
            "a.rs",
            "b.txt",
            "link",
            "sub/",
            "sub/deep/",
            "sub/deep/far.txt",
            "sub/inner.txt",
        ];
        assert_eq!(all, there, "{}", title(on));
        assert!(title(on).contains("ff-find"), "{}", title(on));

        on.keys("fartx");
        assert_eq!(found(on), ["sub/deep/far.txt"]);
        on.go("\n");
        let (shown, _, text) = files::paged(&on.app);
        assert_eq!(
            (shown, text.as_str()),
            (on.named("srv/sub/deep/far.txt"), "far\n")
        );
        assert_eq!(on.title(), on.named("srv"), "the list stays, as at Enter");
        on.app.clear_pager();

        find(on);
        on.keys("deep/");
        assert_eq!(found(on)[0], "sub/deep/");
        on.go("\n");
        assert_eq!(on.title(), on.named("srv/sub/deep"), "{}", on.said());
        on.go(":cd ../..\n");
        find(on);
        on.keys("link");
        on.go("\n");
        assert_eq!(on.title(), on.named("srv/sub"), "a link is followed there");
    });
}

/// A name is the host's to choose: each is one row, opens as the bytes it is and
/// is read by no shell.
#[test]
fn f_finds_and_opens_a_file_of_each_odd_name() {
    with_column("ff-odd", |on| {
        for name in NAMES {
            let dir = on.srv.join("sub").join(OsStr::from_bytes(name));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(OsStr::from_bytes(name)), name).unwrap();
        }
        std::fs::write(on.srv.join("two\nlines\u{1b}[2J"), "").unwrap();
        on.far();
        find(on);
        let rows = found(on);
        assert_eq!(rows.len(), 5 + 2 * NAMES.len() + 1, "{rows:?}");
        assert!(rows.iter().all(|row| !row.contains('\u{1b}')), "{rows:?}");
        on.keys("\u{1b}");
        for name in NAMES {
            let name = std::str::from_utf8(name).unwrap();
            find(on);
            let picker = on.app.runtime.find_picker.as_mut().unwrap();
            let wanted = Path::new("sub").join(name).join(name);
            let at = picker.filtered.iter().position(|path| *path == wanted);
            picker.selected = at.unwrap_or_else(|| panic!("no row for {name:?}"));
            on.go("\n");
            let (_, _, text) = files::paged(&on.app);
            assert_eq!(text.trim_end(), name.trim_end(), "{}", on.said());
            on.app.clear_pager();
        }
        assert!(!on.scene.ssh.remote_dir().join("ran").exists());
        assert!(!on.srv.join("ran").exists());
    });
}

/// `Esc` ends it, its `ssh` too, though the host never answers. A host with no
/// link is said, and isn't connected by `F`.
#[test]
fn esc_ends_the_look_and_a_lost_link_is_said() {
    with_column("ff-esc", |on| {
        on.far();
        let idle = on.app.runtime.cooking.count();
        let held = on.scene.ssh.hold_far("id", "");
        on.keys("F");
        assert!(on.app.runtime.find_picker.is_some(), "{}", on.said());
        held.wait_began(|| on.scene.ssh.said());
        assert!(title(on).contains("scanning"), "{}", title(on));
        on.keys("\u{1b}");
        assert!(on.app.runtime.find_picker.is_none());
        eventually("the look to end", || on.app.runtime.cooking.count() <= idle);
        held.go();
        held.remove();
        assert_eq!(on.title(), on.named("srv"));

        crate::remote::ssh::hosts().end(on.scene.name);
        find(on);
        assert!(on.app.runtime.find_picker.is_none(), "{}", title(on));
        assert!(
            on.said().contains(":remote connect ff-esc"),
            "{}",
            on.said()
        );
        assert!(crate::remote::ssh::hosts().connected("ff-esc").is_none());
    });
}

/// A name typed and `Enter` pressed before the host has said any keep the finder
/// open: nothing was looked for yet. Once the look is over, `Enter` on no name
/// closes it.
#[test]
fn enter_before_a_name_has_come_keeps_what_was_typed() {
    with_column("ff-early", |on| {
        on.far();
        let held = on.scene.ssh.hold_far("id", "");
        on.keys("F");
        held.wait_began(|| on.scene.ssh.said());
        on.keys("a.rs\n");
        let picker = on.app.runtime.find_picker.as_ref();
        let typed = picker.expect("the finder closed").query.as_str();
        assert_eq!(typed, "a.rs");
        on.keys("\u{1b}");
        assert!(on.app.runtime.find_picker.is_none());
        // It fails once it is let go, so another look finds the name.
        held.go();
        held.remove();

        find(on);
        on.keys("a.rs");
        on.go("\n");
        assert_eq!(files::paged(&on.app).0, on.named("srv/a.rs"));
        on.app.clear_pager();

        find(on);
        on.keys("no such name\n");
        assert!(on.app.runtime.find_picker.is_none(), "{}", title(on));
    });
}

/// What was found opens in the column `F` was pressed in, of its own project,
/// though the user goes to another project before it lands.
#[test]
fn what_was_found_lands_in_its_own_column_and_project() {
    with_column("ff-moved", |on| {
        std::fs::create_dir(on.srv.join("sub/two\nlines")).unwrap();
        two_columns(on);
        on.far();
        find(on);
        on.keys("twolines");
        assert_eq!(found(on).len(), 1, "{:?}", found(on));
        let first = on.app.state.active;
        on.keys("\n");
        assert!(on.app.runtime.find_picker.is_none());
        let elsewhere = on.scene.dir.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let other = on.app.add_test_project(&elsewhere);
        on.app.switch_project(other);
        on.app.land_open_folders();
        assert!(!on.app.state.cur().is_far(), "{}", on.title());
        on.app.switch_project(first);
        on.app.land_open_folders();
        assert_eq!(on.app.focused_side(), Side::Right);
        let dir = |side| on.app.state.col(side).listing.dir.clone();
        assert_eq!(dir(Side::Left), on.here);
        let there = on.srv.join("sub/two\nlines");
        let there = crate::remote::far_path::held(on.scene.name, &there);
        assert_eq!(Some(dir(Side::Right)), there);
    });
}
