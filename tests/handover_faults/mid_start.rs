//! #2586: a save made before a tab's jar was asked for says the tab was
//! starting and names no jar. The spyc then crashes, the jar and the program
//! running on: `spyc -r` finds the jar by the tab's own name and takes it
//! back, starting nothing.

use super::*;

/// Change the one saved tab on disk.
fn change_saved_tab(world: &World, change: impl Fn(&mut serde_json::Value)) {
    let sessions = std::fs::read_dir(world.state().join("spyc/sessions")).unwrap();
    let files: Vec<PathBuf> = (sessions.flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    assert_eq!(files.len(), 1, "premise: one session is saved");
    let text = std::fs::read_to_string(&files[0]).unwrap();
    let mut saved: serde_json::Value = serde_json::from_str(&text).unwrap();
    change(&mut saved["projects"][0]["tabs"][0]);
    std::fs::write(&files[0], serde_json::to_string(&saved).unwrap()).unwrap();
}

/// Leave each start's mark as a spyc older than #2541 writes it: the spyc
/// that made it, and nothing of the start.
fn marks_say_no_start(world: &World) {
    let marks: Vec<PathBuf> = std::fs::read_dir(world.state().join("spyc/jar-tokens"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "starting"))
        .collect();
    assert_eq!(marks.len(), 1, "premise: the tab's start is marked");
    let text = std::fs::read_to_string(&marks[0]).unwrap();
    let mut mark: serde_json::Value = serde_json::from_str(&text).unwrap();
    let start = mark.as_object_mut().unwrap().remove("start");
    assert!(start.is_some(), "premise: the mark says what it started");
    std::fs::write(&marks[0], serde_json::to_string(&mark).unwrap()).unwrap();
}

/// A spyc saves its session as its tab's start stands before its jar, the
/// start goes on, and the spyc crashes with no other save. The program it
/// started, which runs on.
fn crashed_past_its_save(world: &World) -> i32 {
    let go = fifo(world, "jar-marked");
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (home, alpha) = (world.home("ha", 1), world.project("alpha"));
    let mut a = Spyc::start(world, spyc, (&home, &alpha), &[], None);
    let held = hold(&go, "the tab's start stands before its jar");
    saved_as(world, "starting", &a);
    let before = saved_tabs(world);
    assert!(
        before[0]["jar_socket"].is_null() && before[0]["jar_process"].is_null(),
        "premise: the save names no jar: {before:?}"
    );
    // A later save stands here, never made.
    let later = fifo(world, "autosave");
    drop(held);
    started(world, 1, &a);
    let program = world.starts()[0].0;
    crash(&mut a);
    std::fs::remove_file(later).unwrap();
    assert_eq!(saved_tabs(world), before, "premise: no save since");
    marks_say_no_start(world);
    program
}

/// The tab, its save changed by `change`, comes back in its own jar.
fn comes_back_in_its_jar(change: impl Fn(&mut serde_json::Value)) {
    let _turn = Turn::take();
    let world = world_pausing_at("jar-marked,autosave");
    let program = crashed_past_its_save(&world);
    change_saved_tab(&world, change);
    let r = restored(&world);
    let refused = || squeezed(&r.text()).contains("can'tberestarted");
    let owned = || {
        world.jars().iter().any(|s| {
            pid_of(s, "program_pid") == Some(program) && pid_of(s, "owner_pid") == Some(r.pid())
        })
    };
    eventually(
        "the -r spyc has the tab's program, starts another, or refuses to",
        || owned() || refused() || world.starts().len() > 1,
        || format!("starts {:?}\n{}", world.starts(), r.tail()),
    );
    assert_eq!(
        (refused(), world.starts().len(), running_programs(&world)),
        (false, 1, vec![program]),
        "(refused, started, running): {}",
        r.tail()
    );
    no_jar_left_over(&world, &r);
    no_check_fired(&world, "after the -r");
}

#[test]
fn a_shell_tab_saved_before_its_jar_started_is_taken_back() {
    comes_back_in_its_jar(|_| {});
}

/// So for an agent's tab, with a conversation to resume.
#[test]
fn a_claude_tab_saved_before_its_jar_started_is_taken_back() {
    comes_back_in_its_jar(|tab| {
        tab["agent_kind"] = "claude".into();
        tab["agent_session_id"] = "jar-thread".into();
    });
}
