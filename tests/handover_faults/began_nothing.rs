//! A spyc killed once a tab's first start is marked and before its jar is
//! started, a save made in between (#2563): that save names no program, and the
//! mark says that the start got no further, so `spyc -r` starts the tab. The
//! mark says so only until something else is started in the tab's place.

use super::*;

/// A spyc whose one tab, `home`'s, stands at its start's `jar-marked`, a save
/// made meanwhile, and is then killed. The session's name.
fn killed_as_marked(world: &World, home: &Path) -> String {
    let go = fifo(world, "jar-marked");
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let mut a = Spyc::start(world, spyc, (home, &world.project("alpha")), &[], None);
    let held = hold(&go, "the tab's first start stands, marked");
    saved_as(world, "starting", &a);
    let tab = saved_tabs(world).remove(0);
    assert!(tab["jar_program"].is_null(), "premise: no program: {tab}");
    let name = session_name(world);
    crash(&mut a);
    drop(held);
    std::fs::remove_file(&go).unwrap();
    assert!(world.starts().is_empty(), "premise: nothing ran");
    assert!(world.jars().is_empty(), "premise: no jar was started");
    name
}

/// Nothing was started, so `spyc -r` starts the tab, once.
#[test]
fn a_crash_after_a_save_between_a_first_starts_mark_and_its_jar_starts_the_tab() {
    let _turn = Turn::take();
    let world = world_pausing_at("jar-marked");
    let name = killed_as_marked(&world, &world.home("ha", 1));
    comes_back_as_the_start(&world, &name, 1);
}

/// A spyc `killed` before its tab's start began anything. The next one starts
/// the tab, and is killed as it stands at `point`, before it saves: the program
/// it started is never passed over for the start before it.
pub fn started_since_and_killed(jars: bool, point: &str, killed: fn(&World, &Path) -> String) {
    let _turn = Turn::take();
    let world = world_pausing_at("jar-marked");
    let home = home_running(&world, STUBBORN, true);
    let name = killed(&world, &home);
    let rc = home.join(".spycrc.toml");
    let text = std::fs::read_to_string(&rc).unwrap();
    std::fs::write(&rc, text.replace("jars = true", &format!("jars = {jars}"))).unwrap();
    let marks = std::fs::read_dir(world.state().join("spyc/jar-tokens"));
    let marked = (marks.into_iter().flatten().flatten())
        .any(|e| e.path().extension().is_some_and(|x| x == "starting"));
    let names_nothing = || {
        let tabs = saved_tabs(&world);
        tabs.len() == 1
            && tabs[0]["program_state"] == "starting"
            && tabs[0]["jar_program"].is_null()
    };
    assert!(names_nothing(), "premise: {:?}", saved_tabs(&world));
    let go = fifo(&world, point);
    let mut r = Spyc::start_with(
        &world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.root),
        &["-r"],
        &[("SPYC_PAUSE", point)],
    );
    let (_, number) = judged_row(&r, &name);
    r.type_keys(&[number]);
    let held = hold(&go, "the -r spyc stands before its save");
    started(&world, 1, &r);
    let first = world.starts()[0].0;
    // A start with jars off is marked only in the place of a mark.
    if jars || marked {
        marked_as_running(&world, first, &r);
    }
    if jars {
        let jar = jar_of_program(&world, first);
        crash(&mut r);
        kill_now(jar);
    } else {
        crash(&mut r);
    }
    drop(held);
    std::fs::remove_file(&go).unwrap();
    assert!(alive(first), "premise: the program runs on");
    assert!(
        names_nothing(),
        "premise: no save since: {:?}",
        saved_tabs(&world)
    );
    none_starts_beside(&world, &name, first);
}

/// `spyc -r` of the session `name` starts nothing beside `first`, the program
/// of its one tab, which runs on and is ended here.
pub fn none_starts_beside(world: &World, name: &str, first: i32) {
    let r = restored_as(world, name);
    eventually(
        "the last -r spyc refuses beside it, or starts another",
        || {
            let said = squeezed(&r.text());
            said.contains("can'tberestarted")
                || said.contains(&format!("kill{first}"))
                || world.starts().len() > 1
        },
        || format!("starts {:?}\n{}", world.starts(), r.tail()),
    );
    let running = running_programs(world);
    for pid in &running {
        kill_now(*pid);
    }
    assert_eq!(running, vec![first], "{}", r.tail());
}

#[test]
fn a_start_since_in_a_jar_is_never_passed_over_for_the_one_that_began_nothing() {
    started_since_and_killed(true, "autosave", killed_as_marked);
}

/// With jars off too, whose start has no jar to mark.
#[test]
fn a_start_since_with_jars_off_is_never_passed_over_for_the_one_that_began_nothing() {
    started_since_and_killed(false, "autosave", killed_as_marked);
}
