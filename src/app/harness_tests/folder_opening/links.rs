//! A folder reached through a link. As in 3.0.1, a column stands in the folder
//! the link leads to, whichever way it came: its header, the process, the git
//! marks and `u` go by that one. A file opens by the path the user gave.

use super::jumps::{land_all, navigate, open_b, open_in_b, serve};
use super::*;
use crate::app::state::Side;

/// A way to a folder, and its name.
type Way = (&'static str, fn(&mut Loop, &Path));

/// `here/door`, a link to `root/other`, which is a repository where every file
/// is new: `a.txt` and `o.txt`.
fn with_door(test: impl Fn(&mut Loop, &Path)) {
    with_loop(|on| {
        let other = on.other();
        std::fs::write(other.join("a.txt"), "text\n").unwrap();
        for args in [&["init", "-q"][..], &["add", "a.txt"]] {
            crate::git::test_support::run_git(&other, args);
        }
        let door = on.here.join("door");
        std::os::unix::fs::symlink(&other, &door).unwrap();
        on.app.state.refresh_listing();
        test(on, &door);
    });
}

fn under_cursor(on: &Loop) -> &Path {
    let col = on.app.state.cur();
    &col.rows[col.cursor.index].path
}

/// The focused column stands in `root/other` in every way, and `u` goes to
/// `root`.
fn stands_in_other(on: &mut Loop, way: &str) {
    let other = on.other();
    assert_eq!(on.dir(), other, "{way}: {:?}", on.said());
    assert_eq!(on.app.desired_process_cwd(), other, "{way}");
    let marked = &on.app.state.cur().git.files;
    assert!(marked.contains_key("o.txt"), "{way}: {marked:?}");
    // Column `a` still lists the link beside a `b`.
    if on.app.state.focused_side() == Side::Left {
        let screen = drawn(&mut on.app);
        assert!(!screen.contains("door"), "{way}: {screen}");
    }
    assert_eq!(under_cursor(on).parent(), Some(other.as_path()), "{way}");
    on.keys("u");
    land_all(on);
    assert_eq!(on.dir(), other.parent().unwrap(), "{way}, then `u`");
    assert_eq!(under_cursor(on), other, "{way}, then `u`");
}

fn print(on: &mut Loop, line: &str, open: bool) {
    let here = on.here.clone();
    on.app.goto_file_navigate(vec![line.into()], here, open);
}

#[test]
fn a_column_stands_where_the_link_leads() {
    let ways: [Way; 12] = [
        ("Enter", |on, door| {
            on.on(door);
            on.keys("\n");
        }),
        (":cd", |on, _| on.keys(":cd door\n")),
        ("J", |on, door| on.keys(&format!("J{}\n", door.display()))),
        ("J to a file", |on, _| on.keys("Jdoor/o.txt\n")),
        ("gf", |on, _| print(on, "see door/o.txt:1", false)),
        ("^a u", |on, _| on.app.jump_to_pane_path("door/o.txt")),
        ("harpoon", |on, door| {
            let mut list = crate::state::Harpoon::load(&on.here);
            list.append(door.join("o.txt"));
            on.app.state.cur_mut().harpoon = Some(list);
            let effects = on.app.harpoon_jump(1);
            on.run(effects);
        }),
        // Its folder has become a link since.
        ("a mark", |on, door| {
            on.run(vec![Effect::ChangeDir {
                path: door.to_path_buf(),
                focus: None,
                on_ok: None,
                err_prefix: "couldn't jump there",
            }]);
        }),
        ("navigate_to", |on, door| {
            serve(on, navigate(door), None);
        }),
        ("b", |on, door| open_b(on, door)),
        ("open_worktree", |on, door| {
            serve(on, open_in_b(door), None);
        }),
        ("a restored b", |on, door| {
            let saved = crate::state::sessions::SavedVsplit {
                width_pct: 50,
                full_height: false,
                focus_right: true,
                preview_path: None,
                right_cwd: Some(door.to_path_buf()),
                right_column: None,
            };
            on.app.restore_vsplit(&saved, false);
        }),
    ];
    for (way, go) in ways {
        with_door(|on, door| {
            go(on, door);
            land_all(on);
            stands_in_other(on, way);
        });
    }
}

/// The file the pager is on, which `v` and `p` are given. Closes it.
fn paged(on: &mut Loop) -> Option<PathBuf> {
    let pager = on.app.view.project_mut().pager.take()?;
    on.app.snapshot_pane_routing();
    pager.source_path
}

/// `gF` opens the file by the path the pane printed: from the column's folder,
/// from one the program reached through the link, and with the column in the
/// file's folder already.
#[test]
fn a_file_the_pane_printed_opens_by_that_path() {
    for (in_door, printed, column_there) in [
        (false, "door/o.txt:1", false),
        (true, "o.txt:1", false),
        (true, "o.txt:1", true),
    ] {
        with_door(|on, door| {
            if column_there {
                let other = on.other();
                on.keys(&format!("J{}\n", other.display()));
                land_all(on);
                assert_eq!(on.dir(), other, "premise");
            }
            let at = if in_door { door } else { &on.here }.to_path_buf();
            on.app.goto_file_navigate(vec![printed.into()], at, true);
            land_all(on);
            let case = format!("{printed}, in the link {in_door}, there {column_there}");
            assert_eq!(paged(on), Some(door.join("o.txt")), "{case}");
            stands_in_other(on, &case);
        });
    }
}

/// `Enter` on a file opens it by its row's path, beneath a linked folder and as
/// a link itself.
#[test]
fn enter_opens_a_file_by_its_rows_path() {
    with_door(|on, door| {
        let note = on.here.join("note");
        std::os::unix::fs::symlink(door.join("o.txt"), &note).unwrap();
        on.app.state.refresh_listing();
        on.on(&note);
        on.keys("\n");
        land_all(on);
        assert_eq!(paged(on), Some(note));
        on.on(door);
        on.keys("\n");
        land_all(on);
        let row = on.other().join("o.txt");
        on.on(&row);
        on.keys("\n");
        land_all(on);
        assert_eq!(paged(on), Some(row));
    });
}

/// A file asked for through a link has the cursor, though its row's path is
/// another. 3.0.1 left the cursor at the top but for `J`.
#[test]
fn a_file_asked_for_through_a_link_has_the_cursor() {
    let ways: [Way; 3] = [
        ("gf", |on, _| print(on, "see door/o.txt:1", false)),
        ("^a u", |on, _| on.app.jump_to_pane_path("door/o.txt")),
        ("J", |on, _| on.keys("Jdoor/o.txt\n")),
    ];
    for (way, go) in ways {
        with_door(|on, door| {
            go(on, door);
            land_all(on);
            assert_eq!(under_cursor(on), on.other().join("o.txt"), "{way}");
        });
    }
}
