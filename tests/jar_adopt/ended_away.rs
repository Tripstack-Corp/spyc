//! #2788: a tab's command that ended with no spyc there isn't run again by
//! `spyc -r`: it may be a deploy. A shell and an agent start again. The design is
//! `docs/drafts/ENDED_WHILE_AWAY.md`.

use super::*;

/// Longer than a jar keeps an end nobody reads (`EXIT_LINGER`, 60 s), in looks
/// of [`eventually`]'s 50 ms.
const PAST_THE_LINGER: u32 = 1300;

/// Directories for a spyc whose one tab adds its pid to the pidfile each time
/// it runs, then runs what `rest` gives for them.
fn dirs_counting(rest: impl FnOnce(&Dirs) -> String) -> Dirs {
    let dirs = dirs();
    let rest = rest(&dirs);
    std::fs::write(
        dirs.home.join(".spycrc.toml"),
        format!(
            "[pane]\ntabs = [\"sh -c 'echo $$ >> {}; {rest}'\"]\n",
            dirs.pidfile.display()
        ),
    )
    .unwrap();
    dirs
}

/// [`dirs_counting`], for a program that ends by itself once [`finish`] says.
fn dirs_with_a_deploy() -> Dirs {
    dirs_counting(|dirs| test_programs::held_until(&finished(dirs)))
}

fn finished(dirs: &Dirs) -> PathBuf {
    dirs.project.join("finish")
}

fn finish(dirs: &Dirs) {
    std::fs::write(finished(dirs), "").unwrap();
}

/// The one saved tab, once a session names one.
fn saved_tab(dirs: &Dirs) -> Option<serde_json::Value> {
    saved_session_files(&dirs.state)
        .into_iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .filter_map(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .find_map(|v| v["projects"][0]["tabs"].get(0).cloned())
}

/// A spyc whose tab runs, saved so: the spyc, the program, its jar and the
/// jar's socket.
fn running(dirs: &Dirs, left: &mut Leftovers) -> (Spyc, i32, i32, PathBuf) {
    let spyc = Spyc::start(dirs, &[]);
    left.0.push(spyc.pid());
    spyc.eventually("the tab's program starts", || {
        !noted(&dirs.pidfile).is_empty()
    });
    let program = noted(&dirs.pidfile)[0];
    left.0.push(program);
    spyc.eventually("a save that names the running program", || {
        saved_tab(dirs).is_some_and(|tab| {
            tab["program_state"] == "running" && tab["jar_program"]["pid"] == program
        })
    });
    let socket = tab_jar(dirs);
    let jar = described(&socket, "pid").unwrap().parse().unwrap();
    left.0.push(jar);
    (spyc, program, jar, socket)
}

/// Restore the session with `spyc -r` until its tab, whose program was
/// `program`, shows its end or has run its command again: that spyc, and each run
/// by now.
fn restored(dirs: &Dirs, left: &mut Leftovers, program: i32) -> (Spyc, Vec<i32>) {
    assert_eq!(noted(&dirs.pidfile), [program], "premise: it ran once");
    let back = Spyc::start(dirs, &["-r"]);
    left.0.push(back.pid());
    back.eventually("the restore picker", || back.shows("[n]"));
    // A startup probe still waiting may take a key: again, while the picker is up.
    let mut looks = 0;
    back.eventually("the tab back, ended, or its command run again", || {
        let shown = drawn(&back);
        if looks % 40 == 0 && shown.contains("Enter restore") {
            back.type_keys(b"\r");
        }
        looks += 1;
        let ended = [
            "── exited ",
            "── ended by signal ",
            "── exit unknown ",
            "── not started ",
        ];
        noted(&dirs.pidfile).len() > 1 || ended.iter().any(|label| shown.contains(label))
    });
    let runs = noted(&dirs.pidfile);
    left.0.extend(&runs);
    (back, runs)
}

/// What `spyc` shows now.
fn drawn(spyc: &Spyc) -> String {
    let seen = String::from_utf8_lossy(&spyc.seen.lock().unwrap()).into_owned();
    screen::shown(&seen, (30, 100))
}

/// Restore the session with `spyc -r`, and check that it left the tab, whose
/// program was `program`, ended rather than run its command again.
fn comes_back_without_a_second_run(dirs: &Dirs, left: &mut Leftovers, program: i32) {
    let (back, runs) = restored(dirs, left, program);
    assert_eq!(
        runs,
        [program],
        "`spyc -r` ran the command a second time; it drew:\n{}",
        drawn(&back)
    );
}

/// The issue itself: the command ends by itself after spyc was killed, and
/// `spyc -r` comes more than a minute later. Whether the jar has gone by then
/// is the mend's to choose.
#[test]
fn a_command_that_ended_over_a_minute_ago_isnt_run_again() {
    let dirs = dirs_with_a_deploy();
    let mut left = Leftovers(Vec::new());
    let (spyc, program, _, socket) = running(&dirs, &mut left);
    spyc.crash();
    finish(&dirs);
    eventually("the program ends by itself", || !alive(program));
    let mut looks = 0;
    eventually("over a minute, or the jar gone", || {
        looks += 1;
        !socket.exists() || looks > PAST_THE_LINGER
    });
    comes_back_without_a_second_run(&dirs, &mut left, program);
}

/// A signal ended the command, and no quit sent it: the system short of
/// memory, or a `kill`. Its jar is still there to say so.
#[test]
fn a_command_killed_with_no_spyc_there_isnt_run_again() {
    let dirs = dirs_counting(|_| "exec cat".into());
    let mut left = Leftovers(Vec::new());
    let (spyc, program, _, socket) = running(&dirs, &mut left);
    spyc.crash();
    kill(program);
    eventually("the jar has the end", || {
        described(&socket, "exit").is_some_and(|exit| exit == "signal 9")
    });
    comes_back_without_a_second_run(&dirs, &mut left, program);
}

/// The command ended by itself, then the machine went down: the jar died with
/// it, and what was in the runtime directory has gone.
#[test]
fn a_command_that_ended_before_the_machine_went_down_isnt_run_again() {
    let dirs = dirs_with_a_deploy();
    let mut left = Leftovers(Vec::new());
    let (spyc, program, jar, socket) = running(&dirs, &mut left);
    spyc.crash();
    finish(&dirs);
    eventually("the jar has the end", || {
        described(&socket, "exit").is_some_and(|exit| exit == "0")
    });
    the_machine_goes_down(&dirs, &[jar]);
    comes_back_without_a_second_run(&dirs, &mut left, program);
}

/// The machine went down with the command still running: nothing says how far
/// it got.
#[test]
fn a_command_the_machine_went_down_with_isnt_run_again() {
    let dirs = dirs_counting(|_| "exec cat".into());
    let mut left = Leftovers(Vec::new());
    let (spyc, program, jar, _) = running(&dirs, &mut left);
    // The jar first: it would note its program's end.
    kill(jar);
    spyc.crash();
    the_machine_goes_down(&dirs, &[jar, program]);
    comes_back_without_a_second_run(&dirs, &mut left, program);
}

/// As a power cut and a start leave the disk: `pids` gone at once, and the
/// runtime directory empty.
fn the_machine_goes_down(dirs: &Dirs, pids: &[i32]) {
    for pid in pids {
        kill(*pid);
    }
    eventually("all of it gone", || !pids.iter().any(|pid| alive(*pid)));
    std::fs::remove_dir_all(dirs.runtime.join("spyc")).unwrap();
}

/// spyc saw the command end and saved it so, then its terminal was killed.
#[test]
fn a_command_seen_to_end_before_a_crash_isnt_run_again() {
    let dirs = dirs_with_a_deploy();
    let mut left = Leftovers(Vec::new());
    let (spyc, program, ..) = running(&dirs, &mut left);
    finish(&dirs);
    spyc.eventually("a save that says it ended", || {
        saved_tab(&dirs).is_some_and(|tab| tab["program_state"] == "ended")
    });
    spyc.crash();
    comes_back_without_a_second_run(&dirs, &mut left, program);
}

/// Directories for a spyc whose one tab is a stand-in for the program `name`: it
/// adds its pid to the pidfile each time it runs, then shows what it is typed.
/// spyc is told not to wire any agent up.
fn dirs_with_a_stand_in(name: &str) -> Dirs {
    let dirs = dirs();
    let state = dirs.state.join("spyc");
    std::fs::create_dir_all(&state).unwrap();
    let no = r#"{"claude": false, "codex": false, "agy": false, "zot": false}"#;
    std::fs::write(state.join("wiring.json"), no).unwrap();
    let program = dirs.root.path().join(name);
    write_program(
        &program,
        format!(
            "#!/bin/sh\necho $$ >> {}\nexec cat\n",
            dirs.pidfile.display()
        ),
    )
    .unwrap();
    std::fs::write(
        dirs.home.join(".spycrc.toml"),
        format!("[pane]\ntabs = [\"{}\"]\n", program.display()),
    )
    .unwrap();
    dirs
}

/// A signal that no quit sent ends the one tab's program, a stand-in for `name`,
/// its jar still there to say so, and `spyc -r` starts it again: a second
/// program once the first has ended, and no third. That spyc.
fn starts_again_after_a_kill(dirs: &Dirs, left: &mut Leftovers, agent: bool) -> Spyc {
    let (spyc, program, _, socket) = running(dirs, left);
    spyc.crash();
    kill(program);
    eventually("the jar has the end", || {
        described(&socket, "exit").is_some_and(|exit| exit == "signal 9")
    });
    if agent {
        as_claude_tab(&dirs.state, &socket);
    }
    let (back, runs) = restored(dirs, left, program);
    assert_eq!(runs.len(), 2, "it was left ended:\n{}", drawn(&back));
    back.eventually("a save that names the second program", || {
        saved_tab(dirs).is_some_and(|tab| {
            tab["program_state"] == "running" && tab["jar_program"]["pid"] == runs[1]
        })
    });
    assert_eq!(noted(&dirs.pidfile), runs, "it was started twice");
    assert!(alive(runs[1]), "it doesn't run");
    back
}

/// A shell does no work by itself, so it isn't left for the user to start.
#[test]
fn a_shell_killed_with_no_spyc_there_starts_again() {
    let dirs = dirs_with_a_stand_in("bash");
    let mut left = Leftovers(Vec::new());
    starts_again_after_a_kill(&dirs, &mut left, false);
}

/// Nor is an agent: it goes back to its conversation.
#[test]
fn an_agent_killed_with_no_spyc_there_goes_back_to_its_conversation() {
    let dirs = dirs_with_a_stand_in("claude");
    let mut left = Leftovers(Vec::new());
    let back = starts_again_after_a_kill(&dirs, &mut left, true);
    back.eventually("it goes back to its conversation", || {
        drawn(&back).contains("/resume jar-thread")
    });
}
