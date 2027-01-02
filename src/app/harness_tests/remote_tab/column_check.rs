//! What must hold of a column on another host however it is worked (#2182): no
//! key and no command changes a file there or the file here of the same name,
//! and what it began on the host ends with it.

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt as _;

use strum::IntoEnumIterator as _;

use super::column::{Column, with_column};
use super::*;
use crate::app::command_table::COMMAND_TABLE;
use crate::app::graveyard_ops::GraveyardOp;
use crate::remote::far_path;

/// Each path under `dir`, with what a write would change of it.
fn tree(dir: &Path) -> BTreeMap<PathBuf, (u32, i64, i64, Vec<u8>)> {
    let mut found = BTreeMap::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let at = path.symlink_metadata().unwrap();
            let held = if at.is_file() {
                std::fs::read(&path).unwrap()
            } else {
                Vec::new()
            };
            if at.is_dir() {
                dirs.push(path.clone());
            }
            found.insert(path, (at.mode(), at.mtime(), at.mtime_nsec(), held));
        }
    }
    found
}

/// Give the folder here files of the same names as the host's.
fn same_names_here(on: &Column) {
    std::fs::write(on.here.join("a.rs"), "here\n").unwrap();
    std::fs::create_dir(on.here.join("sub")).unwrap();
    std::fs::write(on.here.join("sub/inner.txt"), "here\n").unwrap();
}

/// Put the user back in the host's `srv`, on `a.rs`, with one column.
fn back_there(on: &mut Column) {
    on.frame();
    on.keys("\u{1b}\u{1b}");
    on.app.clear_pager();
    if on.app.state.active_project().right.is_some() {
        on.app.apply(&Action::CloseSecondCommander).unwrap();
    }
    on.app.set_pane_focus(false);
    // One that `:limit` left hides rows.
    on.keys("=\n");
    if on.title() != on.named("srv") {
        on.far();
    }
    on.on("a.rs");
}

/// Whether `effect` reaches files or programs of this machine by the list, or
/// copies a path that would.
fn acts_here(effect: &Effect) -> bool {
    match effect {
        Effect::CopyToClipboard { text, .. } => !text.starts_with("fk-"),
        _ => matches!(
            effect,
            Effect::Graveyard(_)
                | Effect::Inventory(_)
                | Effect::ForegroundExec { .. }
                | Effect::Worktree(_)
                | Effect::Archive(_)
        ),
    }
}

#[test]
fn no_key_of_the_list_changes_a_file_there_or_here() {
    with_column("fk-keys", |on| {
        same_names_here(on);
        let was = (tree(&on.srv), tree(&on.here));
        on.far();
        // Not on the clipboard of who runs the tests.
        on.app.state.active_project_mut().config.clipboard.command = Some("cat".into());
        for action in Action::iter() {
            if matches!(action, Action::Quit | Action::Detach) {
                continue;
            }
            back_there(on);
            let effects = on.app.apply(&action).unwrap();
            assert!(!effects.iter().any(acts_here), "{action:?}: {effects:?}");
            on.run(effects);
            on.app.land_open_folders();
            // What it asks is answered with a name that is in both folders.
            if matches!(on.app.state.mode, Mode::Prompting(_)) {
                on.go("a.rs\n");
            }
            assert!(
                (tree(&on.srv), tree(&on.here)) == was,
                "{action:?} changed a file"
            );
        }
        assert!(on.app.state.inventory.items().next().is_none());
        assert!(on.app.runtime.project().pane_tabs.is_none(), "a tab opened");
    });
}

#[test]
fn no_command_changes_a_file_there_or_here() {
    with_column("fk-commands", |on| {
        same_names_here(on);
        let was = (tree(&on.srv), tree(&on.here));
        on.far();
        // These leave spyc, or are of its own set-up. `tab` starts a program there,
        // which `new_tab` has.
        let others = [
            "attach", "detach", "hooks", "lua", "name", "q", "quit", "remote", "skill", "tab",
            "upgrade",
        ];
        for spec in COMMAND_TABLE {
            if others.contains(&spec.name) {
                continue;
            }
            for args in ["", " .", " a.rs", " sub", " +x"] {
                back_there(on);
                let line = format!("{}{args}", spec.name);
                let effects = on.app.dispatch_command(&line);
                assert!(!effects.iter().any(acts_here), ":{line}: {effects:?}");
                on.run(effects);
                on.app.land_open_folders();
                assert!(
                    (tree(&on.srv), tree(&on.here)) == was,
                    ":{line} changed a file"
                );
            }
        }
        assert!(on.app.runtime.project().pane_tabs.is_none(), "a tab opened");
        assert_eq!(on.app.state.open_projects().count(), 1, "a project opened");
    });
}

/// An effect of a file there that no key or command refused, as one from a
/// prompt or a script may be, isn't run here, and says so.
#[test]
fn an_effect_of_a_far_file_is_refused_where_effects_run() {
    use crate::app::file_ops::FileOp;
    with_column("fk-effect", |on| {
        on.far();
        let far = on.app.state.cur().listing.dir.join("a.rs");
        assert!(far_path::is_far(&far), "premise: {}", far.display());
        let was = (tree(&on.srv), tree(&on.here));
        for effect in [
            Effect::FileOp(FileOp::Copy {
                paths: vec![far.clone()],
                dest: on.here.clone(),
            }),
            Effect::OpenDiskTree { root: far },
        ] {
            on.app.state.flash = None;
            on.run(vec![effect]);
            assert!(on.said().starts_with("not done:"), "{}", on.said());
        }
        assert!((tree(&on.srv), tree(&on.here)) == was, "a file changed");
    });
}

/// What was heard of a change here has no far column read again, with the keys
/// in it or not: such a path has nothing here, and the list would go.
#[test]
fn a_change_heard_here_leaves_a_far_column_as_it_is() {
    with_column("fk-heard", |on| {
        on.far();
        on.app.spawn_listing_refresh();
        assert!(!on.app.runtime.listing_refresh.inflight, "it was read here");
        let effects = on.app.apply(&Action::OpenSecondCommander).unwrap();
        on.run(effects);
        on.app.land_open_folders();
        on.go(&format!(":cd :{}\n", on.here.display()));
        let far = crate::app::state::Side::Left;
        assert!(on.app.state.col(far).is_far(), "premise");
        on.app.state.col_mut(far).heard = true;
        on.app.reread_heard();
        assert!(
            on.app.runtime.project().relists.is_empty(),
            "it was read here"
        );
        assert_eq!(on.app.state.col(far).rows.len(), 4);
    });
}

/// An agent, and a script by the same way, picks nothing there.
#[test]
fn an_agent_picks_no_file_there() {
    use crate::mcp_cmd::{McpCommand, McpResponse};
    with_column("fk-picks", |on| {
        on.far();
        let patterns = vec!["*".to_string()];
        let answer = on
            .app
            .execute_mcp_command(McpCommand::PickFiles { patterns });
        let McpResponse::Error { message } = answer else {
            panic!("files were picked: {}", on.said());
        };
        assert!(
            message.contains("can't pick files on fk-picks"),
            "{message}"
        );
        assert!(on.app.state.cur().picks.is_empty());
    });
}

/// Nothing is above the host's `/`: the key that climbs stays there.
#[test]
fn a_climb_stops_at_the_hosts_top() {
    with_column("fk-top", |on| {
        on.go(":cd fk-top:/\n");
        assert_eq!(on.title(), "fk-top:/", "{}", on.said());
        on.go("u");
        assert_eq!((on.title(), on.said()), ("fk-top:/".into(), String::new()));
    });
}

/// A line that names no command is said to be that, as it is here.
#[test]
fn a_line_that_is_no_command_isnt_refused_as_one() {
    with_column("fk-unknown", |on| {
        on.far();
        on.go(":\n");
        assert_eq!(on.said(), "", "an empty line does nothing");
        on.go(":nosuch thing\n");
        assert!(on.said().contains("unknown"), "{}", on.said());
    });
}

/// With `a` there and `b` here on files of the same names, a removal in `b` is
/// of the file here, and `a` refuses its own. A save keeps a folder here for
/// both, and a restore goes there without asking the host.
#[test]
fn two_columns_with_the_same_names_are_told_apart() {
    with_column("fk-two", |on| {
        same_names_here(on);
        let there = tree(&on.srv);
        on.far();
        let effects = on.app.apply(&Action::OpenSecondCommander).unwrap();
        on.run(effects);
        on.app.land_open_folders();
        let to = format!(":cd :{}\n", on.here.display());
        on.go(&to);
        assert_eq!(on.app.focused_side(), crate::app::state::Side::Right);
        assert_eq!(on.app.state.cur().listing.dir, on.here, "{}", on.said());

        on.app.vsplit_focus(crate::app::state::Side::Left);
        assert_eq!(on.title(), on.named("srv"));
        on.on("a.rs");
        on.go("dd");
        assert!(on.said().contains("fk-two:"), "{}", on.said());
        // A `y` that answers nothing begins a chord, which `Esc` drops.
        on.go("y\u{1b}");
        assert!(on.here.join("a.rs").exists(), "`a` removed `b`'s file");

        on.app.vsplit_focus(crate::app::state::Side::Right);
        on.on("a.rs");
        on.go("dd");
        assert!(
            matches!(on.app.state.mode, Mode::Prompting(_)),
            "{}",
            on.said()
        );
        let effects = on.app.handle_remove_confirm_key(key('y'));
        let [Effect::Graveyard(GraveyardOp::Archive { paths })] = &effects[..] else {
            panic!("nothing is removed: {effects:?}");
        };
        assert_eq!(paths, &[on.here.join("a.rs")]);
        assert!(tree(&on.srv) == there, "`b` changed a file there");

        // The other way about: `b` there, `a` here.
        on.far();
        on.app.vsplit_focus(crate::app::state::Side::Left);
        on.go(&to);
        let project = on.app.closed_snapshot(on.app.state.active).project;
        assert_eq!(project.left_cwd.as_deref(), Some(on.here.as_path()));
        let split = project.vsplit.expect("two columns are saved");
        assert_eq!(split.right_cwd.as_deref(), Some(on.here.as_path()));

        let mut manifest = on.app.build_manifest();
        left_by_a_gone_spyc(&mut manifest);
        crate::remote::ssh::hosts().end(on.scene.name);
        let mut next = on.scene.app();
        next.restore_session(&manifest);
        next.land_open_folders();
        for side in next.state.active_sides() {
            assert_eq!(next.state.col(side).listing.dir, on.here, "{side:?}");
        }
        assert!(
            crate::remote::ssh::hosts()
                .connected(on.scene.name)
                .is_none(),
            "a restore connected the host"
        );
    });
}

/// The `ssh`s this process runs for `scene`.
pub(super) fn sshs(scene: &Scene) -> usize {
    let mine = std::process::id().to_string();
    let of_it = scene.dir.path().display().to_string();
    let out = std::process::Command::new("pgrep")
        .args(["-P", &mine, "-f", &of_it])
        .fork_output()
        .expect("pgrep runs");
    String::from_utf8_lossy(&out.stdout).lines().count()
}

/// A column closed while its host lists a folder ends that `ssh`.
#[test]
fn a_closed_column_ends_what_it_asked_the_host() {
    with_column("fk-closed", |on| {
        let effects = on.app.apply(&Action::OpenSecondCommander).unwrap();
        on.run(effects);
        on.app.land_open_folders();
        on.far();
        let before = sshs(on.scene);
        let held = on.scene.ssh.hold_far("id", "");
        on.on("sub/");
        on.keys("\n");
        held.wait_began(|| on.scene.ssh.said());
        assert_eq!(sshs(on.scene), before + 1, "premise: an ssh asks");
        on.app.apply(&Action::CloseSecondCommander).unwrap();
        assert!(on.app.state.active_project().right.is_none());
        eventually("the closed column's ssh to end", || {
            sshs(on.scene) == before
        });
        on.app.land_open_folders();
        assert_eq!(on.app.state.cur().listing.dir, on.here);
    });
}

/// From the moment the user disconnects the host its column asks it for
/// nothing, though the connection is still to end. A `:cd` that names it asks
/// for it again.
#[test]
fn a_host_being_disconnected_is_asked_for_no_folder() {
    with_column("fk-going", |on| {
        on.far();
        let hosts = crate::remote::ssh::hosts();
        hosts.cut_off("fk-going");
        assert!(hosts.connected("fk-going").is_some(), "premise: it is up");
        for name in ["sub/", "a.rs"] {
            on.on(name);
            on.go("\n");
            assert!(on.app.view.project().pager.is_none(), "{name} was read");
            assert_eq!(on.title(), on.named("srv"), "{name} was opened");
            let said = on.said();
            assert!(said.contains("fk-going is disconnected"), "{said}");
        }
        on.far();
        on.on("sub/");
        on.go("\n");
        assert_eq!(on.title(), on.named("srv/sub"), "{}", on.said());
    });
}

/// A host disconnected as the user took it off is one spyc doesn't know, not one to
/// connect again.
#[test]
fn a_host_taken_off_is_said_to_be_unknown() {
    with_column("fk-gone", |on| {
        on.far();
        crate::remote::ssh::hosts().cut_off("fk-gone");
        let hosts = &mut on.app.state.active_project_mut().config.remote.hosts;
        hosts.clear();
        // Its list is still open.
        for (name, keys) in [
            ("sub/", "\n"),
            ("a.rs", "\n"),
            ("a.rs", "L"),
            ("a.rs", ":cd fk-gone:/srv\n"),
        ] {
            on.on(name);
            on.go(keys);
            let said = on.said();
            assert!(
                said.contains("knows no host named fk-gone"),
                "{keys:?} on {name}: {said}"
            );
            assert_eq!(on.title(), on.named("srv"), "{keys:?} on {name}");
        }
    });
}

/// A host that stands still in the middle: the key is done at once, the list
/// stays and `Esc` gives up. Back again, it lists.
#[test]
fn a_host_that_stands_still_and_comes_back() {
    let Some(mut scene) = Scene::new("fk-stall") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut on = Column::new(scene);
        on.far();
        let stall = scene.ssh.stall_link();
        on.on("sub/");
        on.keys("\n");
        assert!(on.app.state.a_folder_is_opening(), "{}", on.said());
        assert_eq!(on.title(), on.named("srv"));
        on.keys("\u{1b}");
        assert!(on.said().starts_with("cancelled opening"), "{}", on.said());
        on.go(&format!(":cd :{}\n", on.here.display()));
        assert_eq!(on.app.state.cur().listing.dir, on.here, "{}", on.said());
        drop(stall);
        on.far();
        on.on("sub/");
        on.go("\n");
        assert_eq!(on.rows(), ["inner.txt"], "{}", on.said());
    });
}

/// `Enter` on a file whose name can't be asked about says that, not that it is
/// no folder.
#[test]
fn a_file_with_an_odd_name_is_said_to_have_one() {
    with_column("fk-odd", |on| {
        std::fs::write(on.srv.join("a\nb"), "x").unwrap();
        on.far();
        let odd = (on.rows().into_iter())
            .find(|row| row.contains("u{a}") || row.contains("\\n"))
            .expect("its row");
        on.on(&odd);
        on.go("\n");
        assert!(on.said().contains("hidden characters"), "{}", on.said());
        assert_eq!(on.title(), on.named("srv"));
    });
}

/// Where a script or an agent went is said as the host's path.
#[test]
fn where_a_script_went_is_said_as_the_hosts_path() {
    with_column("fk-said", |on| {
        on.far();
        on.app.navigate("sub", "lua: couldn't go there");
        on.app.land_open_folders();
        assert_eq!(on.title(), on.named("srv/sub"), "{}", on.said());
        assert!(on.said().contains(&on.named("srv/sub")), "{}", on.said());
    });
}

/// The `spyc` that lists there changes nothing there, not even who else may
/// open its own folders, which a `spyc` that starts closes.
#[test]
fn listing_a_folder_leaves_the_hosts_own_folders_as_they_are() {
    use std::os::unix::fs::PermissionsExt as _;
    with_column("fk-state", |on| {
        on.far();
        let home = on.scene.ssh.remote_dir();
        let own = [".local", ".local/state", ".local/state/spyc"].map(|dir| home.join(dir));
        std::fs::create_dir_all(&own[2]).unwrap();
        for dir in &own {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        on.go(":cd .\n");
        assert_eq!(on.rows().len(), 4, "{}", on.said());
        for dir in &own {
            let mode = dir.metadata().unwrap().mode() & 0o777;
            assert_eq!(mode, 0o755, "{} was changed: {mode:o}", dir.display());
        }
    });
}

/// A click on the host's name in the top line goes to the host's `/`, and at
/// its `/`, which nothing is above, nowhere.
#[test]
fn a_click_on_the_hosts_name_goes_no_higher_than_its_top() {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    with_column("fk-mouse", |on| {
        let _one = crate::mouse_test_lock();
        crate::set_mouse_capture_for_test(true);
        let _off = std::mem::DropGuard::new((), |()| crate::set_mouse_capture_for_test(false));
        on.app.view.term_size = (200, 30);
        let top = format!("{}:/", on.scene.name);
        on.far();
        for from in [on.named("srv"), top.clone()] {
            assert_eq!(on.title(), from);
            on.app.state.flash = None;
            let buf = super::super::projects_attention::draw(&mut on.app, 200);
            let cells: Vec<&str> = (0..200).map(|x| buf[(x, 0)].symbol()).collect();
            let at = (0..200)
                .find(|&x| cells[x..].concat().starts_with("fk-mouse:"))
                .expect("the host's name in the top line");
            let press = MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: u16::try_from(at).unwrap(),
                row: 0,
                modifiers: KeyModifiers::empty(),
            };
            let effects = on.app.handle_mouse(press);
            on.run(effects);
            on.app.land_open_folders();
            assert_eq!((on.title(), on.said()), (top.clone(), String::new()));
        }
    });
}

/// A host that is away, and one that would ask for a password, each say so;
/// the column stays, and nothing is asked in the background.
#[test]
fn a_host_that_refuses_or_would_ask_leaves_the_column_where_it_is() {
    with_column("fk-refuses", |on| {
        let to = format!(":cd fk-refuses:{}\n", on.srv.display());
        on.scene.unreachable();
        on.go(&to);
        let said = on.said();
        assert!(said.contains("fk-refuses: can't connect"), "{said}");
        assert_eq!(on.app.state.cur().listing.dir, on.here);

        let keys = on.scene.ssh.remote_dir().with_file_name("authorized_keys");
        let was = std::fs::read(&keys).unwrap();
        std::fs::write(&keys, "").unwrap();
        on.scene.note_way(None, &[]);
        on.go(&to);
        let said = on.said();
        assert!(said.contains("Log in once with `ssh"), "{said}");
        assert_eq!(on.app.state.cur().listing.dir, on.here);

        std::fs::write(&keys, was).unwrap();
        on.far();
    });
}

/// `W d` counts a column that is on a host as in the last folder here, which
/// its process, its save and its way back go by.
#[test]
fn a_worktree_a_far_column_was_last_in_isnt_removed() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let tree = std::fs::canonicalize(tmp.path()).unwrap().join("wt");
        let sub = tree.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let mut app = App::test_app(tree);
        app.open_second_commander_at(&sub);
        app.vsplit_focus(crate::app::state::Side::Left);
        let project = app.state.active_project_mut();
        project.left.git.info = Some("main".to_string());
        let right = project.right.as_mut().unwrap();
        right.listing.dir = far_path::held("box", Path::new("/srv")).unwrap();
        right.last_local = Some(sub);
        app.apply(&Action::WorktreeDelete).unwrap();
        assert!(
            matches!(app.state.mode, Mode::Normal),
            "it asks to remove it"
        );
    });
}

/// Screens of two columns, one there and one here, at 80 and 200 columns: the
/// top line is of the one with the keys, and names the host of the other one too
/// where it has the room, as it has at 200.
#[test]
fn the_screen_says_which_of_two_columns_is_there() {
    with_column("buildbox", |on| {
        same_names_here(on);
        on.far();
        let effects = on.app.apply(&Action::OpenSecondCommander).unwrap();
        on.run(effects);
        on.app.land_open_folders();
        on.go(&format!(":cd :{}\n", on.here.display()));
        for (side, there) in [
            (crate::app::state::Side::Left, true),
            (crate::app::state::Side::Right, false),
        ] {
            on.app.vsplit_focus(side);
            for width in [80, 200] {
                on.app.state.flash = None;
                let buf = super::super::projects_attention::draw(&mut on.app, width);
                let row = |y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>();
                println!("--- the keys in {side:?}, {width} wide");
                for y in 0..buf.area.height {
                    println!("{}", row(y).trim_end());
                }
                let top = row(0);
                // The path gives way before the host, as with a long TMPDIR.
                let named = top.contains("buildbox:");
                assert!(named || !(there || width == 200), "{top}");
                assert_eq!(top.contains("read only"), there, "{top}");
            }
        }
    });
}
