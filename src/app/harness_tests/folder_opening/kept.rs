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
    let ways: [(&str, Change); 4] = [
        ("a filter", |on| on.keys("=z*\n")),
        (":limit", |on| on.keys(":limit z*\n")),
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

/// No thread is to be had to read the members on, so nothing is copied.
#[test]
fn a_copy_whose_extraction_gets_no_thread_keeps_its_picks() {
    with_loop(|on| {
        let root = on.here.parent().unwrap().to_path_buf();
        std::fs::create_dir(root.join("to")).unwrap();
        let archive = on.here.join("pkg.zip");
        build_zip(&archive);
        mount_inline(&mut on.app, &archive, &root.join("staging"));
        on.app.state.chdir(&archive).unwrap();
        pick(on, "README.md");
        assert_eq!(picks(on), 1, "premise");
        crate::threads::with_no_threads(|| {
            on.keys(&format!("c{}\n", root.join("to").display()));
            says(on, "no thread could be started for it");
        });
        assert!(!root.join("to/README.md").exists(), "premise");
        assert_eq!(picks(on), 1, "{:?}", on.said());
    });
}

/// What the user picks as a copy runs is for what they do next, so that copy's
/// failure adds nothing to it. One of the file under the cursor picks nothing.
#[test]
fn an_operation_that_fails_picks_nothing_new() {
    for picked_since in [true, false] {
        with_loop(|on| {
            let locked = on.here.parent().unwrap().join("locked");
            std::fs::create_dir(&locked).unwrap();
            let mode = std::fs::Permissions::from_mode;
            std::fs::set_permissions(&locked, mode(0o555)).unwrap();
            if picked_since {
                ten(on);
            }
            let z = on.here.join("z.txt");
            on.on(&z);
            // Begun without the keys, whose loop would hear it fail.
            let paths: Vec<_> = (on.app.state.selection_paths().into_iter())
                .map(Path::to_path_buf)
                .collect();
            let picked: Vec<_> = paths.iter().map(PathBuf::as_path).collect();
            on.app.state.will_work_on(&picked);
            on.app.spawn_file_op(crate::app::file_ops::FileOp::Copy {
                paths,
                dest: locked.clone(),
            });
            assert_eq!(picks(on), 0, "premise: they go as it starts");
            if picked_since {
                pick(on, "z.txt");
            }
            says(on, "error");
            std::fs::set_permissions(&locked, mode(0o755)).unwrap();
            let now: Vec<_> = on.app.state.cur().picks.iter().cloned().collect();
            assert_eq!(now, if picked_since { vec![z] } else { vec![] });
        });
    }
}

/// A key the user binds is one key, so no chord of theirs is under way for an
/// agent's picks to end.
#[test]
fn a_bound_control_key_leaves_no_chord_open() {
    assert!(crate::config::dsl::parse_key("^xd").is_err());
    with_loop(|on| {
        let bound = crate::config::dsl::parse("map ^x remove_prompt");
        let bound = bound.unwrap().expect("a binding");
        on.app.state.active_project_mut().user_keymap.push(bound);
        on.ctrl('x');
        assert!(on.app.state.resolver.pending_display().is_none());
        let asks = matches!(on.app.state.mode, crate::app::Mode::Prompting(_));
        assert!(asks, "it acted at once: {:?}", on.said());
    });
}

/// A copy begun before the user picked and used others, or left the folder and
/// came back, gives nothing back: a `dd` would take it.
#[test]
fn an_operation_that_fails_late_picks_nothing() {
    for back in [false, true] {
        with_loop(|on| {
            ten(on);
            let paths = on.app.state.selection_paths().into_iter();
            let paths: Vec<_> = paths.map(Path::to_path_buf).collect();
            let reads: Vec<_> = paths.iter().map(PathBuf::as_path).collect();
            on.app.state.will_work_on(&reads);
            let work = on.app.state.folders.work.take(&reads).unwrap();
            let work = on.app.state.unpick_worked_on(work).unwrap();
            assert_eq!(picks(on), 0, "premise");
            if back {
                let (here, other) = (on.here.clone(), on.other());
                on.app.state.chdir(&other).unwrap();
                on.app.state.chdir(&here).unwrap();
            } else {
                let z = on.here.join("z.txt");
                on.app.state.cur_mut().picks.toggle(&z);
                on.app.state.cur_mut().picks.toggle(&z);
            }
            on.app.pick_again(&work);
            assert_eq!(picks(on), 0, "left the folder: {back}");
        });
    }
}

/// Two copies that wait for their files to be extracted, landing together:
/// each has its own picks.
#[test]
fn copies_that_land_together_keep_their_own_picks() {
    with_loop(|on| {
        let [y, z] = ["y.txt", "z.txt"].map(|name| on.here.join(name));
        for file in [&y, &z] {
            on.app.state.will_work_on(&[file.as_path()]);
        }
        let work = &mut on.app.state.folders.work;
        let of = |work: Option<_>| format!("{work:?}");
        let (first, second) = (of(work.take(&[&y])), of(work.take(&[&z])));
        assert!(
            first.contains("y.txt") && !first.contains("z.txt"),
            "{first}"
        );
        assert!(second.contains("z.txt"), "{second}");
        assert!(work.take(&[&z]).is_none());
    });
}

/// `Esc` in a search puts the cursor back on the file it was on, though a file
/// has come above it since.
#[test]
fn a_search_given_up_goes_back_to_its_file() {
    with_loop(|on| {
        let z = on_z_below_a_dotfile(on);
        on.keys("/zz");
        std::fs::write(on.here.join("b.txt"), "").unwrap();
        on.app.state.refresh_listing();
        super::check10::key(on, KeyCode::Esc);
        let col = on.app.state.cur();
        assert!(matches!(on.app.state.mode, crate::app::Mode::Normal));
        assert_eq!(col.rows[col.cursor.index].path, z);
    });
}

/// Start a copy as the user's of `paths`, each picked.
fn copy_picks(on: &mut Loop, paths: &[PathBuf], op: crate::app::file_ops::FileOp) {
    for path in paths {
        on.on(path);
        on.keys("t");
    }
    assert_eq!(picks(on), paths.len(), "premise");
    let of: Vec<_> = paths.iter().map(PathBuf::as_path).collect();
    on.app.state.will_work_on(&of);
    on.run(vec![Effect::FileOp(op)]);
}

/// `done`, which is a folder or a file, then one nobody can read, then another.
fn one_unreadable(on: &mut Loop, a_folder: bool) -> [PathBuf; 3] {
    let paths = ["done", "shut.txt", "after.txt"].map(|name| on.here.join(name));
    let [done, shut, after] = &paths;
    if a_folder {
        std::fs::create_dir(done).unwrap();
        std::fs::write(done.join("in.txt"), "text\n").unwrap();
    } else {
        std::fs::write(done, "text\n").unwrap();
    }
    std::fs::write(shut, "text\n").unwrap();
    std::fs::write(after, "text\n").unwrap();
    std::fs::set_permissions(shut, std::fs::Permissions::from_mode(0o000)).unwrap();
    on.app.state.refresh_listing();
    paths
}

fn picked_now(on: &Loop) -> Vec<PathBuf> {
    let mut picked: Vec<_> = on.app.state.cur().picks.iter().cloned().collect();
    picked.sort();
    picked
}

/// A copy stops at the first file it can't make. What it made is done with, so the
/// picks that come back are the rest's, whichever way it copies.
#[test]
fn a_copy_that_fails_part_way_keeps_the_picks_of_the_rest() {
    use crate::app::file_ops::FileOp;
    for way in ["to a folder", "each to a name", "into an archive"] {
        with_loop(|on| {
            let root = on.here.parent().unwrap().to_path_buf();
            let (to, archive) = (root.join("to"), root.join("pkg.zip"));
            std::fs::create_dir(&to).unwrap();
            build_zip(&archive);
            mount_inline(&mut on.app, &archive, &root.join("state/staging"));
            let here = on.here.clone();
            on.app.state.chdir(&here).unwrap();
            let paths = one_unreadable(on, way != "into an archive");
            let op = match way {
                "each to a name" => FileOp::RenameEach {
                    pairs: (paths.iter())
                        .map(|path| (path.clone(), to.join(path.file_name().unwrap())))
                        .collect(),
                    is_move: false,
                },
                _ => FileOp::Copy {
                    paths: paths.to_vec(),
                    dest: if way == "to a folder" { to } else { archive },
                },
            };
            copy_picks(on, &paths, op);
            assert_eq!(picks(on), 0, "{way}: they go as it starts");
            says(on, "ermission denied");
            let [_, shut, after] = paths;
            assert_eq!(picked_now(on), [after, shut], "{way}: {:?}", on.said());
        });
    }
}

/// `n` files, of which each but the first goes to the first's place, and one after them.
/// They go to a folder where a link stands for each that is one name with the first.
fn one_place(on: &mut Loop, n: usize) -> (Vec<PathBuf>, PathBuf) {
    let to = on.here.parent().unwrap().join("to");
    std::fs::create_dir(&to).unwrap();
    let mut paths: Vec<_> = (0..n).map(|i| on.here.join(format!("a{i}.txt"))).collect();
    for path in &paths[1..] {
        std::os::unix::fs::symlink("a0.txt", to.join(path.file_name().unwrap())).unwrap();
    }
    paths.push(on.here.join("after.txt"));
    for path in &paths {
        std::fs::write(path, path.file_name().unwrap().as_encoded_bytes()).unwrap();
    }
    on.app.state.refresh_listing();
    (paths, to)
}

/// Two names that are one there: the second is skipped, said and stays picked, and what
/// is after it is brought.
#[test]
fn a_copy_goes_past_a_name_that_is_taken_and_keeps_it_picked() {
    use crate::app::file_ops::FileOp;
    for way in ["to a folder", "each to a name"] {
        with_loop(|on| {
            let (paths, to) = one_place(on, 3);
            let pairs = paths.iter().map(|path| (path.clone(), to.clone()));
            let op = match way {
                "to a folder" => FileOp::Copy {
                    paths: paths.clone(),
                    dest: to.clone(),
                },
                _ => FileOp::RenameEach {
                    pairs: pairs.collect(),
                    is_move: false,
                },
            };
            copy_picks(on, &paths, op);
            says(on, "2 not copied: ");
            for name in ["a1.txt", "a2.txt", "a0.txt"] {
                assert!(on.said().contains(name), "{way}: {:?}", on.said());
            }
            assert_eq!(picked_now(on), paths[1..3], "{way}: {:?}", on.said());
            assert_eq!(std::fs::read(to.join("a0.txt")).unwrap(), b"a0.txt");
            assert_eq!(std::fs::read(to.join("after.txt")).unwrap(), b"after.txt");
        });
    }
}

/// The message names a few, and the event log all of them, by their whole paths.
#[test]
fn all_that_a_copy_skipped_can_be_read_in_the_event_log() {
    use crate::app::file_ops::FileOp;
    with_loop(|on| {
        let (paths, dest) = one_place(on, 9);
        let op = FileOp::Copy {
            paths: paths.clone(),
            dest,
        };
        copy_picks(on, &paths, op);
        says(on, "and 5 more");
        let log = &mut on.app.state.events;
        let pending = log.take_pending();
        log.keep(pending);
        let noted: Vec<_> = log.iter().map(|e| e.text.as_str()).collect();
        for path in &paths[1..9] {
            let path = path.display().to_string();
            assert!(noted.iter().any(|text| text.contains(&path)), "{noted:?}");
        }
    });
}
