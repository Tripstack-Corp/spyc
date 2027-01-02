//! The spyc in a moved session's own jar, started by `:detach project` or
//! `:detach tab`: it restores the save the move made, named by its id, as a
//! `^d`'s does (#2159), and an `:upgrade` of it while a tab is still being
//! taken back from the spyc it left is refused, so the tab is never left as
//! another spyc's (#2153).

use super::detach_window::hold;
use super::*;

/// A save of a spyc that crashed, going by `moved`'s name and a second
/// newer: no tab, its project `gamma` where the moved one's is `alpha`.
fn crashed_save_under_the_name_of(world: &World, moved: &Saved, gamma: &Path) {
    let dir = world.state().join("spyc/sessions");
    let mut json = std::fs::read_dir(&dir)
        .expect("premise: the sessions directory")
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .find(|v| {
            v.get("name").and_then(|n| n.as_str()) == Some(moved.name.as_str())
                && v.get("pid").is_none()
        })
        .expect("premise: the moved session's record");
    let mut ended = std::process::Command::new(crate::fork_lock::tool("true"))
        .fork_spawn()
        .expect("spawn true");
    let dead = ended.id();
    let _ = ended.wait();
    let id = json["id"].as_u64().expect("premise: its id") + 1;
    json["id"] = id.into();
    json["epoch_secs"] = (moved.epoch + 1).into();
    json["pid"] = dead.into();
    json["process_started"] = 1.into();
    for project in json["projects"].as_array_mut().expect("its projects") {
        project["tabs"] = serde_json::json!([]);
    }
    let alpha = world.root.join("alpha");
    let text = json
        .to_string()
        .replace(&alpha.display().to_string(), &gamma.display().to_string());
    assert!(
        text.contains(&gamma.display().to_string()),
        "premise: the moved session's record names its project's directory: {text}"
    );
    std::fs::write(dir.join(format!("{id}.json")), text).expect("write the crashed save");
}

/// #2159: with the detaching spyc's worker held before it starts the moved
/// session's jar, a newer save goes by that session's name, a crashed
/// spyc's. Let go on, the moved session's spyc restores the save the move
/// made and takes its jars back, never the newer one. With `project`, the
/// spyc runs beta too, the project that stays.
fn a_moved_session_is_the_save_its_move_made(detach: &[u8], project: bool) {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("move.jar-starting");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (a, mut jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    if project {
        let beta = world.project("beta");
        a.type_keys(b" n\x15");
        a.type_keys(format!("{}\r", beta.display()).as_bytes());
        a.wait_drawn("beta-files.txt");
        jars += TABS;
    }
    let before = running(&world, &[(a.pid(), jars)]);
    let gamma = world.project("gamma");
    a.type_keys(detach);
    let gate = hold(&go, "the detaching spyc stands before the jar starts");
    let moved = world
        .saved()
        .into_iter()
        .find(|m| m.pid != Some(a.pid()))
        .unwrap_or_else(|| panic!("premise: the moved session saved: {:?}", world.saved()));
    assert!(
        !moved.jars.is_empty(),
        "premise: the moved session names its jars: {moved:?}"
    );
    crashed_save_under_the_name_of(&world, &moved, &gamma);
    let under_it = world
        .saved()
        .into_iter()
        .filter(|m| m.name == moved.name)
        .count();
    assert_eq!(under_it, 2, "premise: two saves go by {}", moved.name);
    drop(gate);
    eventually(
        "the moved session's own jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || a.tail(),
    );
    let socket = world.sessions().remove(0);
    let taker = answered_pid(&socket, "program_pid");
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "the moved session's spyc draws a project",
        || {
            let t = terminal.text();
            t.contains("alpha-files.txt") || t.contains("gamma-files.txt")
        },
        || terminal.text(),
    );
    assert!(
        !terminal.text().contains("gamma-files.txt"),
        "the moved session's spyc restored a newer save under its name, a crashed spyc's, not \
         the one its move made"
    );
    wait_owned(&world, &moved.jars, taker);
    for (jar, program) in &before.jars {
        if let Err(why) = program_held(jar, *program) {
            panic!("after the move: {why}");
        }
    }
    no_check_fired(&world, "a move beside a crashed save under its name");
}

#[test]
fn a_detached_tabs_session_is_the_save_its_move_made() {
    a_moved_session_is_the_save_its_move_made(b":detach tab 1\r", false);
}

#[test]
fn a_detached_projects_session_is_the_save_its_move_made() {
    a_moved_session_is_the_save_its_move_made(b":detach project alpha\r", true);
}

/// How an upgrade is asked of the moved session's spyc.
#[derive(Clone, Copy, Debug)]
enum Asked {
    /// `:upgrade`, typed in it.
    Typed,
    /// `spyc/upgrade` on its MCP socket, as `spyc attach`'s offer asks.
    ByAttach,
}

impl Asked {
    /// What the moved session's spyc notes while the tab is taken back: a
    /// `:upgrade` waits (#2414), and so does a request, until it is refused.
    const fn noted(self) -> &'static str {
        match self {
            Self::Typed => "upgrade: waiting for the tab",
            Self::ByAttach => "is still being restored",
        }
    }
}

/// `spyc/upgrade` asked of spyc `pid` in the jar at `socket`: its reply.
fn ask_upgrade(world: &World, pid: i32, socket: &Path) -> serde_json::Value {
    let name = socket.file_stem().expect("the session's name");
    let token = std::fs::read_to_string(world.state().join("spyc/jar-tokens").join(name))
        .expect("the session's token");
    ask_spyc(
        world,
        pid,
        "spyc/upgrade",
        serde_json::json!({ "token": token.trim() }),
    )
}

/// #2153: a moved tab's jar, held as the spyc the tab left lets it go, still
/// names that spyc, which runs on. Asked to upgrade then, the spyc the tab
/// moved to says the tab is still being taken back and stays: the image an
/// upgrade `exec`s knows nothing of the spyc the tab left, so it would take
/// the jar for another spyc's and leave the tab detached. Once the jar is
/// let on, the tab is taken back, and a typed upgrade goes ahead by itself
/// (#2414), one `spyc attach` asked for once asked again, the tab's program
/// the one that ran.
fn an_upgrade_never_strands_a_tab_still_taken_back(asked: Asked) {
    let _turn = Turn::take();
    let world = World::pausing_at("owner-leaving");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let _ = std::process::Command::new(&installed)
        .arg("--version")
        .fork_output();
    let (a, jars) = plain(&world, &installed, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(&world, &[(a.pid(), jars)]);
    let fifo = world.pause_fifo();
    a.type_keys(b":detach tab 1\r");
    eventually(
        "the moved session's own jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || a.tail(),
    );
    let socket = world.sessions().remove(0);
    let own = answered_pid(&socket, "program_pid");
    let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
    let moved = world
        .saved()
        .into_iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("premise: {name} saved: {:?}", world.saved()))
        .jars;
    assert_eq!(moved.len(), 1, "premise: one tab moved: {moved:?}");
    let terminal = Terminal::attach(&world, &socket);
    let waits = format!("thissessioncamefrom(pid{})", a.pid());
    // The screen where the upgrade is typed: a frame skips each letter that
    // the tab's line before it had at the same place.
    let shown = || match asked {
        Asked::Typed => squeezed(&screen::shown(&terminal.text(), (30, 120))),
        Asked::ByAttach => squeezed(&terminal.text()),
    };
    eventually(
        "the moved session's spyc waits for the spyc the tab left",
        || shown().contains(&waits),
        || terminal.text(),
    );
    // A newer install: another file at the path spyc runs from.
    let file = std::fs::File::open(&installed).unwrap();
    file.set_modified(std::time::SystemTime::now() + Duration::from_secs(3600))
        .unwrap();
    let log = world.state().join(format!("spyc/events/{name}.log"));
    let logged = || std::fs::read_to_string(&log).unwrap_or_default();
    let anothers = format!("isrunninginanotherspyc(pid{})", a.pid());
    let left = || shown().contains(&anothers) || squeezed(&terminal.text()).contains(&anothers);
    match asked {
        // The moved tab's session comes back with its pane focused.
        Asked::Typed => terminal.type_keys(b"\x01k:upgrade\r"),
        Asked::ByAttach => {
            let reply = ask_upgrade(&world, own, &socket);
            eprintln!("spyc/upgrade with the jar held: {reply}");
        }
    }
    eventually(
        "the moved session's spyc waits or refuses, or its new image says what it made of the jar",
        || logged().contains(asked.noted()) || left(),
        || format!("{}\n{}", logged(), terminal.text()),
    );
    assert!(
        !left(),
        "{asked:?}: an upgrade while the tab was still being taken back from the spyc it left \
         ({}) left the tab detached as that spyc's: {}",
        a.pid(),
        squeezed(&terminal.text())
    );
    assert_eq!(
        logged().matches(&format!("started, pid {own}")).count(),
        1,
        "{asked:?}: it upgraded all the same: {}",
        logged()
    );
    let mut go = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&fifo)
        .unwrap();
    go.write_all(&[0; TABS]).unwrap();
    std::fs::remove_file(&fifo).unwrap();
    drop(go);
    wait_owned(&world, &moved, own);
    if matches!(asked, Asked::ByAttach) {
        // Asked until the tab has landed: the jar names its owner just before.
        eventually(
            "an upgrade asked again goes ahead",
            || ask_upgrade(&world, own, &socket).get("error").is_none(),
            logged,
        );
    }
    eventually(
        "the upgraded spyc starts in the session's jar",
        || logged().matches(&format!("started, pid {own}")).count() >= 2,
        || terminal.text(),
    );
    wait_owned(&world, &moved, own);
    for (jar, program) in &before.jars {
        if let Err(why) = program_held(jar, *program) {
            panic!("{asked:?}: after the upgrade: {why}");
        }
    }
    no_check_fired(&world, "an upgrade once the tab was taken back");
}

#[test]
fn an_upgrade_typed_while_a_moved_tab_is_taken_back_never_strands_it() {
    an_upgrade_never_strands_a_tab_still_taken_back(Asked::Typed);
}

#[test]
fn an_upgrade_from_spyc_attach_while_a_moved_tab_is_taken_back_never_strands_it() {
    an_upgrade_never_strands_a_tab_still_taken_back(Asked::ByAttach);
}
