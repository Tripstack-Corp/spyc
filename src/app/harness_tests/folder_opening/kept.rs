//! What a column keeps as its rows change under the user: the cursor its file,
//! whoever rebuilt the rows, and the picks of an operation that failed (#60).

use std::os::unix::fs::PermissionsExt as _;

use super::super::archive::{build_zip, mount_inline};
use super::jumps::serve;
use super::*;
use crate::mcp_cmd::McpCommand;

/// `here` with a hidden file listed above `z.txt` and a file below, the cursor on
/// `z.txt`.
fn on_z_below_a_dotfile(on: &mut Loop) -> PathBuf {
    std::fs::write(on.here.join(".a.txt"), "").unwrap();
    std::fs::write(on.here.join("zz.txt"), "").unwrap();
    let hidden = |on: &Loop| {
        let mut rows = on.app.state.cur().rows.iter();
        !rows.any(|row| row.path.ends_with(".a.txt"))
    };
    on.app.state.refresh_listing();
    if hidden(on) {
        on.app.state.cur_mut().masks.toggle_mask1();
        on.app.state.refresh_listing();
    }
    assert!(!hidden(on), "premise");
    let z = on.here.join("z.txt");
    on.on(&z);
    z
}

/// Each way the rows above it go: the cursor is on its file after.
#[test]
fn the_cursor_stays_on_its_file_whoever_rebuilds_the_rows() {
    type Change = fn(&mut Loop);
    let ways: [(&str, Change); 2] = [
        ("a mask", |on| {
            on.app.apply(&crate::keymap::Action::ToggleMask(1)).unwrap();
        }),
        ("an agent's filter", |on| {
            let pattern = Some("z*".into());
            serve(on, McpCommand::SetFilter { pattern }, None);
        }),
    ];
    for (way, change) in ways {
        with_loop(|on| {
            let z = on_z_below_a_dotfile(on);
            let before = on.app.state.cur().rows.len();
            change(on);
            let col = on.app.state.cur();
            assert!(col.rows.len() < before, "premise: {way}");
            assert_eq!(col.rows[col.cursor.index].path, z, "{way}");
        });
    }
}

fn pick(on: &mut Loop, pattern: &str) {
    let patterns = vec![pattern.to_owned()];
    serve(on, McpCommand::PickFiles { patterns }, None);
}

fn picks(on: &Loop) -> usize {
    on.app.state.cur().picks.len()
}

fn ten(on: &mut Loop) {
    for n in 0..10 {
        std::fs::write(on.here.join(format!("f{n}.txt")), "text\n").unwrap();
    }
    on.app.state.refresh_listing();
    pick(on, "f*.txt");
    assert_eq!(picks(on), 10, "premise");
}

fn says(on: &mut Loop, word: &str) {
    crate::patience::until("its word", Duration::from_millis(5), || {
        on.pass();
        on.said().contains(word)
    });
}

/// A copy or a move to a folder with no right to write.
#[test]
fn an_operation_that_fails_keeps_its_picks() {
    for keys in [
        "c../locked\n",
        "M../locked\n",
        "c../locked/%.bak\n",
        "M../locked/%.bak\n",
    ] {
        with_loop(|on| {
            let locked = on.here.parent().unwrap().join("locked");
            std::fs::create_dir(&locked).unwrap();
            let mode = std::fs::Permissions::from_mode;
            std::fs::set_permissions(&locked, mode(0o555)).unwrap();
            ten(on);
            on.keys(keys);
            says(on, "error");
            std::fs::set_permissions(&locked, mode(0o755)).unwrap();
            assert_eq!(picks(on), 10, "{keys:?}: {:?}", on.said());
        });
    }
}

/// A rename that fails half-way has moved some. Those have no file here to be
/// picked, and the rest are still to do.
#[test]
fn a_move_that_fails_half_way_keeps_the_picks_of_the_rest() {
    with_loop(|on| {
        ten(on);
        let to = on.here.parent().unwrap().join("to");
        std::fs::create_dir(&to).unwrap();
        on.keys("M../to/%\n");
        says(on, "renamed");
        assert_eq!(picks(on), 0, "all of it done");
    });
    with_loop(|on| {
        ten(on);
        let to = on.here.parent().unwrap().join("to");
        // `f5.txt` can't be put over a folder of its name that holds a file.
        std::fs::create_dir_all(to.join("f5.txt/f5.txt/kept")).unwrap();
        on.keys("M../to/%\n");
        says(on, "error");
        for n in 0..10 {
            let file = on.here.join(format!("f{n}.txt"));
            let is_picked = on.app.state.cur().picks.contains(&file);
            assert_eq!(is_picked, file.exists(), "f{n}: {:?}", on.said());
        }
    });
}

/// The members can't be read out of the archive, so nothing is copied.
#[test]
fn a_copy_whose_extraction_fails_keeps_its_picks() {
    with_loop(|on| {
        let root = on.here.parent().unwrap().to_path_buf();
        std::fs::create_dir(root.join("to")).unwrap();
        let archive = on.here.join("pkg.zip");
        build_zip(&archive);
        mount_inline(&mut on.app, &archive, &root.join("staging"));
        on.app.state.chdir(&archive).unwrap();
        pick(on, "README.md");
        assert_eq!(picks(on), 1, "premise");
        std::fs::write(&archive, "not an archive").unwrap();
        on.keys(&format!("c{}\n", root.join("to").display()));
        crate::patience::until("its word", Duration::from_millis(5), || {
            on.pass();
            let said = on.said();
            !(said.is_empty() || said.contains("extracting") || said.contains("picked"))
        });
        assert!(!root.join("to/README.md").exists(), "premise");
        assert_eq!(picks(on), 1, "{:?}", on.said());
    });
}
