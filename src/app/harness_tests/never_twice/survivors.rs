//! A tab refused beside what its lost program left starts once that has
//! gone (#1910), judged by pid and exact start: after a refused restart,
//! after a restore beside a survivor, and after one more save and restore.
//! While anything of it runs a restart refuses, and a tab whose save names
//! nobody refuses for good.

use super::saved::{restored, saved_now};
use super::*;
use crate::state::sessions::{SavedProgramState, SavedTab};

/// `^a R` on the active tab, answering `y` where it asks: what the tab and
/// the flash say once it has started a copy past the `before` started
/// already, or refused; watched a moment more for a copy too many.
pub(super) fn restart_shows(app: &mut App, dir: &Path, before: usize) -> String {
    app.state.flash = None;
    app.restart_active_tab();
    if restart_asked(app) {
        app.handle_key(key('y')).unwrap();
    }
    let shows = |app: &mut App| {
        format!(
            "{} | flash: {}",
            held_text(app).replace('\n', ""),
            app.flash_text().unwrap_or_default()
        )
    };
    eventually("^a R to start the tab or refuse", || {
        app.apply_pane_starts();
        starts(dir).len() > before || (!tabs(app).active().starting() && says_refused(&shows(app)))
    });
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(100));
        app.apply_pane_starts();
    }
    shows(app)
}

/// Kill `pid` and wait until it has gone.
pub(super) fn end_it(pid: i32) {
    let _ = rustix::process::kill_process(
        rustix::process::Pid::from_raw(pid).unwrap(),
        rustix::process::Signal::KILL,
    );
    eventually("what outlived the jar to have gone", || !runs(pid));
}

/// `^a R` starts the active tab, once: `first`, its only copy so far, has
/// gone.
pub(super) fn starts_one_copy(app: &mut App, dir: &Path, first: i32) {
    let shown = restart_shows(app, dir, 1);
    let all = starts(dir);
    let _started = Ends(all.clone());
    assert_eq!(
        all.len(),
        2,
        "once what outlived the program's jar had gone, ^a R started {} copies: {shown}",
        all.len() - 1
    );
    assert_eq!(all[0], first);
}

/// Have `app`'s place for its jars need a folder made in the one given here,
/// in `dir`: once that has gone, a start that was let begin finds no place.
pub(super) fn place_that_can_go(app: &mut App, dir: &Path) -> PathBuf {
    let gate = dir.join("gate");
    std::fs::create_dir(&gate).unwrap();
    let place = app.runtime.jar_place.as_mut().unwrap();
    place.dirs.insert(0, gate.join("spyc"));
    gate
}

/// `app`'s place as it was before [`place_that_can_go`].
pub(super) fn place_is_back(app: &mut App) {
    app.runtime.jar_place.as_mut().unwrap().dirs.remove(0);
}

/// `^a R` on the active tab starts nothing while `first` runs.
pub(super) fn refuses_beside(app: &mut App, dir: &Path, first: i32) -> String {
    let shown = restart_shows(app, dir, 1);
    assert_eq!(
        starts(dir),
        vec![first],
        "a second copy started beside the program: {shown}"
    );
    assert!(runs(first), "the refusal ended the program: {shown}");
    shown
}

/// A live tab whose program ignores the hangup, restarted: its jar is
/// killed while the restart waits on it, so the start refuses beside the
/// program. The program's pid.
fn refused_mid_restart(app: &mut App, dir: &Path) -> i32 {
    let (first, socket, jar) = hup_tab(app, dir);
    app.restart_active_tab();
    assert!(restart_asked(app), "premise: ^a R asks");
    stop(jar);
    app.handle_key(key('y')).unwrap();
    eventually("the restart to wait on its jar", || {
        app.apply_pane_starts();
        held_text(app).contains("Ending its program in its jar first")
    });
    killed(&socket, jar);
    let said = settled_shows(app, dir);
    assert_eq!(starts(dir), vec![first], "premise: nothing started: {said}");
    assert!(runs(first), "premise: the program outlived its jar");
    first
}

/// A live tab running `program`, saved, its spyc crashed and then its jar
/// killed, the program running on: its pid and the save.
pub(super) fn outlived_its_spyc_and_jar(
    app: &mut App,
    dir: &Path,
    program: &str,
) -> (i32, SavedTab) {
    assert!(app.open_pane_tab_in(program, dir));
    land(app);
    eventually("its program started", || !starts(dir).is_empty());
    let first = starts(dir)[0];
    let socket = tabs(app).active().jar_socket().unwrap().to_path_buf();
    let saved = saved_now(app);
    assert!(
        saved.jar_program.is_some(),
        "premise: the save names the program"
    );
    // Not asked of the jar, which may stand still past a lookup's bound.
    let jar = saved.jar_process.expect("premise: the save names the jar");
    let jar = i32::try_from(jar.pid).unwrap();
    crash_away(app, &socket);
    killed(&socket, rustix::process::Pid::from_raw(jar).unwrap());
    eventually("the jar to have gone", || {
        !runs(jar) && crate::pane::jar::held(Some(&socket), None).is_none()
    });
    assert!(runs(first), "premise: the program outlived its jar");
    (first, saved)
}

/// A jar that stands still answers nobody, and a save taken meanwhile still
/// names it and its program, as a restore needs to start neither again.
#[test]
fn a_save_names_a_jar_that_stands_still_and_its_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        stop(jar);
        let said = jar_says(&socket, "pid");
        let saved = saved_now(&mut app);
        rustix::process::kill_process(jar, rustix::process::Signal::CONT).unwrap();
        assert_eq!(said, None, "premise: it answers nobody");
        let pid = |of: Option<crate::state::sessions::JarProcess>| {
            of.map(|p| i32::try_from(p.pid).unwrap())
        };
        assert_eq!(pid(saved.jar_process), Some(jar.as_raw_nonzero().get()));
        assert_eq!(pid(saved.jar_program), Some(first));
    });
}

/// A crash of spyc's with the active tab's program running nowhere of its:
/// the tab's save, the tab gone.
pub(super) fn saved_and_crashed(app: &mut App) -> SavedTab {
    let saved = saved_now(app);
    std::mem::forget(app.runtime.project_mut().pane_tabs.take());
    saved
}

/// A restart refused beside a survivor refuses again while that runs,
/// giving its `kill` and what comes after it, and starts the tab, one copy,
/// once it has gone.
#[test]
fn a_restart_refused_beside_a_survivor_starts_once_it_has_gone() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let first = refused_mid_restart(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let shown = refuses_beside(&mut app, dir.path(), first);
        end_it(first);
        starts_one_copy(&mut app, dir.path(), first);
        assert!(
            names_what_outlived(&shown, first),
            "the second refusal doesn't name what still ran: {shown}"
        );
    });
}

/// A tab refused beside a survivor, saved and restored once that has gone,
/// starts at the restore, one copy: its save still names its program.
#[test]
fn a_refused_tabs_save_names_what_it_was_refused_beside() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let first = refused_mid_restart(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let saved = saved_and_crashed(&mut app);
        assert_eq!(
            saved.jar_program.map(|p| p.pid),
            u32::try_from(first).ok(),
            "the refused tab's save doesn't name its program ({:?})",
            saved.program_state
        );
        end_it(first);
        let shown = restored(&mut app, dir.path(), &saved, 1);
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all.len(), 2, "the restore started nothing: {shown}");
    });
}

/// A tab restored `detached` beside its program, which outlived its jar,
/// refuses `^a R` while that runs and starts once it has gone.
fn restored_beside_a_survivor(saves: usize) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = hup_ignoring(dir.path());
        let (first, mut saved) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        let _ends = Ends(vec![first]);
        for _ in 0..saves {
            restored(&mut app, dir.path(), &saved, 1);
            saved = saved_and_crashed(&mut app);
        }
        let shown = restored(&mut app, dir.path(), &saved, 1);
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "the restore started a copy beside the program: {shown}"
        );
        assert!(
            tabs(&mut app).active().detached(),
            "premise: left detached beside the program: {shown}"
        );
        refuses_beside(&mut app, dir.path(), first);
        end_it(first);
        starts_one_copy(&mut app, dir.path(), first);
    });
}

#[test]
fn a_tab_restored_beside_a_survivor_starts_once_it_has_gone() {
    restored_beside_a_survivor(0);
}

/// Saved from its `detached` stand-in and restored once more.
#[test]
fn a_tab_restored_twice_beside_a_survivor_starts_once_it_has_gone() {
    restored_beside_a_survivor(1);
}

/// A tab that ran without a jar, its program outliving its spyc: the
/// restore's own start refuses beside it, `^a R` refuses while it runs, and
/// starts the tab once it has gone.
#[test]
fn a_jarless_tab_restored_into_a_jar_beside_what_it_left_starts_once_that_has_gone() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.open_tab_outside_a_jar(&hup_ignoring(dir.path()), dir.path());
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        let saved = saved_and_crashed(&mut app);
        assert!(saved.jar_socket.is_none(), "premise: the tab has no jar");
        let shown = restored(&mut app, dir.path(), &saved, 1);
        assert_eq!(starts(dir.path()), vec![first], "{shown}");
        assert!(says_refused(&shown), "premise: {shown}");
        let shown = refuses_beside(&mut app, dir.path(), first);
        end_it(first);
        starts_one_copy(&mut app, dir.path(), first);
        let flash = shown.split(" | flash: ").nth(1).unwrap_or_default();
        assert!(
            !flash.to_lowercase().contains("jar"),
            "a refusal names a jar the tab never had: {flash}"
        );
    });
}

/// A tab restored beside its gone program's child, which runs on in the
/// program's group, and `^a R` refused there: the program.
fn refused_beside_its_programs_child(
    app: &mut App,
    dir: &Path,
) -> crate::state::sessions::JarProcess {
    let family = crate::test_programs::outlives_its_terminal_with_a_family(dir);
    let (first, saved) = outlived_its_spyc_and_jar(app, dir, &family);
    end_it(first);
    let shown = restored(app, dir, &saved, 1);
    assert!(
        tabs(app).active().detached(),
        "premise: left detached beside the child: {shown}"
    );
    let shown = restart_shows(app, dir, 1);
    assert_eq!(
        starts(dir),
        vec![first],
        "a copy started beside what the program left: {shown}"
    );
    saved.jar_program.unwrap()
}

/// What a look finds left of `program`.
fn left_of(program: crate::state::sessions::JarProcess) -> crate::proc_group::Left {
    crate::proc_group::left_of_exactly(program.pid, program.started, program.exact)
}

/// Wait until `program`'s group, killed, has gone. A look finding nothing left
/// isn't that. macOS signals the members it listed, so a child one was forking
/// lives on, and a look that lists only the parent, then reads it as ended,
/// misses it too.
fn group_has_gone(program: crate::state::sessions::JarProcess) {
    let gone = crate::proc_group::zombie_tests::killed_group_gone(program.pid);
    eventually("the program's group to have gone", gone);
    let left = left_of(program);
    assert!(left.is_empty(), "premise: nothing of it runs: {left:?}");
}

/// #2662: a killed group whose processes nobody has reaped has gone. Here the
/// test itself is the parent that doesn't reap, as a container with no init
/// is for an orphan.
#[test]
fn a_group_nobody_has_reaped_has_gone() {
    use std::os::unix::process::CommandExt as _;
    let mut leader = std::process::Command::new("sleep")
        .arg("60")
        .process_group(0)
        .fork_spawn()
        .expect("a group's leader starts");
    let program = crate::pane::jar::process_of(leader.id()).expect("premise: its start reads");
    leader.kill().expect("kill it");
    group_has_gone(program);
    leader.wait().expect("reap it");
}

/// `^a R` starts the tab, its `program`'s group gone; that copy's group is
/// killed after.
fn starts_once_its_group_has_gone(
    app: &mut App,
    dir: &Path,
    program: crate::state::sessions::JarProcess,
) {
    starts_one_copy(app, dir, i32::try_from(program.pid).unwrap());
    let again = rustix::process::Pid::from_raw(starts(dir)[1]).unwrap();
    let _ = rustix::process::kill_process_group(again, rustix::process::Signal::KILL);
}

/// The program gone and its child running on in its group: `^a R` refuses
/// while the child runs, and starts the tab once the whole group has gone.
#[test]
fn a_tab_restored_beside_its_programs_child_starts_once_that_has_gone() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = refused_beside_its_programs_child(&mut app, dir.path());
        let group = rustix::process::Pid::from_raw(i32::try_from(program.pid).unwrap()).unwrap();
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        group_has_gone(program);
        starts_once_its_group_has_gone(&mut app, dir.path(), program);
    });
}

/// The same, one of the group escaping the kill and missed by a look, as
/// macOS can miss one being forked: `^a R` starts the tab once that one has
/// gone too. The escape is made: all but one are killed, and this thread is
/// shown that one as ended until it is.
#[cfg(target_os = "linux")]
#[test]
fn a_tab_beside_a_child_that_escaped_the_groups_kill_starts_once_that_has_gone() {
    use crate::proc_group::{SHOWN_STAT, stat_in_state};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = refused_beside_its_programs_child(&mut app, dir.path());
        let noted = std::fs::read_to_string(dir.path().join("grandchild")).unwrap();
        let escaped: u32 = noted.trim().parse().unwrap();
        eventually("the rest of the group to have gone", || {
            let left = left_of(program).pids;
            for pid in left.iter().filter(|p| **p != escaped) {
                let pid = rustix::process::Pid::from_raw(i32::try_from(*pid).unwrap()).unwrap();
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
            }
            left == [escaped]
        });
        SHOWN_STAT.set(Some((escaped, stat_in_state(escaped, 'Z', 1))));
        assert!(left_of(program).is_empty(), "premise: a look misses it");
        let ends = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            end_it(i32::try_from(escaped).unwrap());
        });
        group_has_gone(program);
        SHOWN_STAT.set(None);
        starts_once_its_group_has_gone(&mut app, dir.path(), program);
        ends.join().unwrap();
    });
}

/// A restore keeps a kill that went to the program, so its next save says
/// it too, and the tab starts once the program has gone.
#[test]
fn a_told_tab_restored_beside_its_program_saves_as_told() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = hup_ignoring(dir.path());
        let (first, mut saved) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        let _ends = Ends(vec![first]);
        saved.program_state = SavedProgramState::ToldToEnd;
        restored(&mut app, dir.path(), &saved, 1);
        assert_eq!(
            saved_now(&mut app).program_state,
            SavedProgramState::ToldToEnd
        );
        end_it(first);
        starts_one_copy(&mut app, dir.path(), first);
    });
}

/// A later process holds the pid of the program a tab was refused beside:
/// by its exact start it isn't that program, so `^a R` starts the tab, one
/// copy, and leaves that process running.
#[test]
fn a_tab_whose_programs_pid_a_later_process_took_starts() {
    use std::os::unix::process::CommandExt as _;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let first = refused_mid_restart(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let earlier = tabs(&mut app).active().host.jar_facts().looks_for();
        let earlier = earlier.expect("premise: the tab looks for its program");
        // The later process's start differs, whatever a second's rounding hides.
        // It leads its group, as a tab's program does, so only its start says
        // that it isn't one.
        std::thread::sleep(Duration::from_millis(1100));
        let mut later = std::process::Command::new("sleep")
            .arg("60")
            .process_group(0)
            .fork_spawn()
            .expect("a later process starts");
        let _later = Ends(vec![i32::try_from(later.id()).unwrap()]);
        end_it(first);
        tabs(&mut app)
            .active_mut()
            .host
            .keep_looking_for(crate::pane::jar::JarProcess {
                pid: later.id(),
                ..earlier
            });
        starts_one_copy(&mut app, dir.path(), first);
        assert!(
            later.try_wait().unwrap().is_none(),
            "the later process was ended"
        );
    });
}

/// A save that names nobody spyc can look for, though its record holds a
/// pid: `^a R` refuses before and after the program it names has gone.
fn names_nobody(app: &mut App, dir: &Path, first: i32) {
    refuses_beside(app, dir, first);
    never_starts_again(app, dir, first);
}

/// A save taken mid-start, that start gone ahead, names no program, so a tab
/// restored from it refuses for good.
#[test]
fn a_tab_restored_from_a_mid_start_save_beside_a_survivor_never_restarts() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = hup_ignoring(dir.path());
        let (first, mut saved) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        let _ends = Ends(vec![first]);
        saved.program_state = SavedProgramState::Starting;
        saved.jar_program = None;
        restored(&mut app, dir.path(), &saved, 1);
        names_nobody(&mut app, dir.path(), first);
    });
}

/// Whether `shown` gives the `kill` that ends `pid`, however it wraps.
pub(super) fn gives_its_kill(shown: &str, pid: i32) -> bool {
    let bare: String = shown.split_whitespace().collect();
    bare.match_indices(&format!("kill{pid}"))
        .any(|(at, found)| !bare[at + found.len()..].starts_with(|c: char| c.is_ascii_digit()))
}

/// Whether `shown` says `^a R` starts the tab, however it wraps.
fn promises_a_start(shown: &str) -> bool {
    let bare: String = shown.split_whitespace().collect();
    bare.contains("^aRstarts")
}

/// Once `first` has gone, `^a R` on the active tab still starts nothing,
/// saying the tab can't be restarted and how to close it.
fn never_starts_again(app: &mut App, dir: &Path, first: i32) {
    end_it(first);
    let shown = restart_shows(app, dir, 1);
    let all = starts(dir);
    let _started = Ends(all.clone());
    assert_eq!(all, vec![first], "a start nothing vouched for: {shown}");
    assert!(says_no_restart(&shown) && shown.contains("^a x"), "{shown}");
}

/// #2025: a restart's kill its jar never acted on, the jar then dead, and
/// the program, which ignores the hangup, running on: the tab and the next
/// `^a R` give the `kill` that ends it, promising no restart after it, and
/// once it has gone `^a R` still refuses, as another spyc may have started
/// the program again.
#[test]
fn an_unacted_restart_kill_then_a_dead_jar_names_the_program_that_runs() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "signal-looked");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (first, _socket) = told_and_outlived(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let tab = held_text(&mut app);
        let restart = refuses_beside(&mut app, dir.path(), first);
        for (what, said) in [("tab", tab), ("^a R", restart)] {
            assert!(
                gives_its_kill(&said, first),
                "the {what} doesn't name {first}, which runs on: {said}"
            );
            assert!(!promises_a_start(&said), "the {what}: {said}");
        }
        never_starts_again(&mut app, dir.path(), first);
    });
}

/// #2025, by another way: a restart refused as its stopped jar didn't
/// answer, nothing sent, and the jar then killed under it. The program runs
/// on, and `^a R` gives its `kill`, then refuses once it has gone.
#[test]
fn a_refused_tab_whose_jar_then_dies_names_the_program_that_outlived_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        stop(jar);
        app.handle_key(key('y')).unwrap();
        eventually("the restart to refuse, its jar silent", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
        });
        killed(&socket, jar);
        eventually("the jar to have gone", || !runs(jar.as_raw_nonzero().get()));
        let said = refuses_beside(&mut app, dir.path(), first);
        assert!(
            gives_its_kill(&said, first),
            "^a R doesn't name {first}, which outlived the jar: {said}"
        );
        assert!(!promises_a_start(&said), "{said}");
        never_starts_again(&mut app, dir.path(), first);
    });
}

/// A tab whose restart its stopped jar refused, that jar then as one that
/// ends stands a moment before its process has gone, its files let go of,
/// and gone after spyc's first look: the program, which runs on.
fn refused_and_its_jar_going(app: &mut App, dir: &Path) -> i32 {
    let (first, socket, jar) = hup_tab(app, dir);
    app.restart_active_tab();
    assert!(restart_asked(app), "premise: ^a R asks");
    stop(jar);
    app.handle_key(key('y')).unwrap();
    eventually("the restart to refuse, its jar silent", || {
        app.apply_pane_starts();
        !tabs(app).active().starting()
    });
    std::fs::remove_file(&socket).unwrap();
    std::fs::remove_file(spyc_jar::lock::path(&socket)).unwrap();
    crate::pane::jar::AS_IT_GOES.set(Some(Box::new(move || {
        killed(&socket, jar);
        eventually("the jar to have gone", || !runs(jar.as_raw_nonzero().get()));
    })));
    first
}

/// `^a R` as the tab's killed jar goes, its lock free and its process not
/// yet gone, never says that jar runs and can't be reached: it gives the
/// `kill` for the program that outlives it.
#[test]
fn a_restart_as_its_jar_goes_names_the_program_that_outlives_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let first = refused_and_its_jar_going(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let said = refuses_beside(&mut app, dir.path(), first);
        assert!(gives_its_kill(&said, first), "{said}");
        let bare: String = said.split_whitespace().collect();
        assert!(
            !bare.contains("can'tbereached") && !bare.contains("can'tfind"),
            "{said}"
        );
    });
}

/// So for a restart nobody confirmed (`:hooks on!`), which never sends the
/// user to `^a R` for a program that jar no longer holds.
#[test]
fn an_unconfirmed_restart_as_its_jar_goes_never_says_the_jar_holds_the_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let first = refused_and_its_jar_going(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        app.state.flash = None;
        app.refuses_restart_beside_its_jar(0);
        let said = app.flash_text().unwrap_or_default();
        assert!(!said.contains("in its jar"), "{said}");
    });
}

/// The tab restored `detached`, once `end` has ended what kept it from
/// starting: its label and its text say that `^a R` starts it now, with no key
/// pressed, and nothing starts by itself (#2815).
fn says_it_can_start(app: &mut App, dir: &Path, end: impl FnOnce()) {
    let before = starts(dir);
    let mut resting = crate::app::harness_tests::stays_old::Resting::new(app);
    resting.until_shown("── detached");
    end();
    resting.until_shown("── not started");
    assert!(!resting.shown.contains("── detached"), "{}", resting.shown);
    for _ in 0..10 {
        resting.step();
    }
    let said = held_text(app).replace('\n', "");
    assert!(said.contains("^a R starts this tab"), "{said}");
    assert!(!said.contains("ran on"), "what it said before: {said}");
    assert_eq!(starts(dir), before, "it started by itself: {said}");
}

#[test]
fn a_restored_tabs_label_follows_the_end_of_its_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = hup_ignoring(dir.path());
        let (first, saved) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        let _ends = Ends(vec![first]);
        restored(&mut app, dir.path(), &saved, 1);
        says_it_can_start(&mut app, dir.path(), || end_it(first));
        let again = saved_now(&mut app);
        assert_eq!(again.jar_program, saved.jar_program, "what a save names");
        assert_eq!(again.jar_process, saved.jar_process, "what a save names");
        starts_one_copy(&mut app, dir.path(), first);
    });
}

/// What is left can be the program's children, each of which has to end.
#[test]
fn a_restored_tabs_label_follows_the_end_of_what_its_program_left() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let family = crate::test_programs::outlives_its_terminal_with_a_family(dir.path());
        let (first, saved) = outlived_its_spyc_and_jar(&mut app, dir.path(), &family);
        end_it(first);
        restored(&mut app, dir.path(), &saved, 1);
        let program = saved.jar_program.unwrap();
        says_it_can_start(&mut app, dir.path(), || {
            let group = rustix::process::Pid::from_raw(first).unwrap();
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            group_has_gone(program);
        });
        starts_once_its_group_has_gone(&mut app, dir.path(), program);
    });
}

/// #2565: `^a R` on a tab whose program has let go of its terminal ends what it
/// started in its own group too, so none of that runs on beside the new one.
#[test]
fn a_restart_ends_the_child_of_a_program_that_let_go_of_its_terminal() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let at = dir.path().display();
        let body = format!(
            "trap '' HUP\nexec < /dev/null > /dev/null 2>&1\n\
             tail -f /dev/null &\necho $! >> {at}/child\necho $$ >> {at}/pid\nwait\n"
        );
        let program = crate::app::harness_tests::jar_start::script(dir.path(), "lets-go", &body);
        assert!(app.open_pane_tab_in(&program.display().to_string(), dir.path()));
        land(&mut app);
        let children = || -> Vec<i32> {
            let named = std::fs::read_to_string(dir.path().join("child")).unwrap_or_default();
            named
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .collect()
        };
        eventually("its program started", || !starts(dir.path()).is_empty());
        let _first = Ends(vec![children()[0], starts(dir.path())[0]]);
        assert!(runs(children()[0]), "premise: its child runs");
        let shown = restart_shows(&mut app, dir.path(), 1);
        let _second = Ends([children(), starts(dir.path())].concat());
        assert_eq!(starts(dir.path()).len(), 2, "it started again: {shown}");
        eventually("the first one's child to have gone", || {
            !runs(children()[0])
        });
        end(&mut app);
    });
}

/// `body` while no look made on this thread can list a process, so none can say
/// that nothing of a program runs.
fn no_look_can_tell<R>(body: impl FnOnce() -> R) -> R {
    struct Listed;
    impl Drop for Listed {
        fn drop(&mut self) {
            crate::proc_group::NONE_LISTED.set(false);
        }
    }
    let _listed = Listed;
    crate::proc_group::NONE_LISTED.set(true);
    body()
}

/// What `^a R` on the active tab flashes, having started nothing: `first` is the
/// only copy there has been.
fn refusal_flashed(app: &mut App, dir: &Path, first: i32) -> String {
    let shown = restart_shows(app, dir, 1);
    assert_eq!(starts(dir), vec![first], "a second copy started: {shown}");
    let (_, flash) = shown.split_once(" | flash: ").expect("a flash");
    flash.to_owned()
}

/// The active tab's `program` gone and its child running on: a `^a R` whose look
/// can't tell starts nothing and says that the next looks again, which it does.
/// That one finds the child, and starts the tab once the child has gone.
fn each_restart_looks_again(
    app: &mut App,
    dir: &Path,
    program: crate::state::sessions::JarProcess,
) {
    let first = i32::try_from(program.pid).unwrap();
    for _ in 0..2 {
        let unsure = no_look_can_tell(|| refusal_flashed(app, dir, first));
        assert!(
            unsure.contains("couldn't tell") && unsure.contains("^a R looks again"),
            "{unsure}"
        );
        let found = refusal_flashed(app, dir, first);
        assert!(found.contains("can't tell which process"), "{found}");
    }
    let group = rustix::process::Pid::from_raw(first).unwrap();
    let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    group_has_gone(program);
    starts_once_its_group_has_gone(app, dir, program);
}

/// A restore whose look can't tell leaves the tab `detached`, and says so.
#[test]
fn a_restored_tab_no_look_could_tell_of_looks_again_at_each_restart() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let family = crate::test_programs::outlives_its_terminal_with_a_family(dir.path());
        let (first, saved) = outlived_its_spyc_and_jar(&mut app, dir.path(), &family);
        end_it(first);
        let said = no_look_can_tell(|| restored(&mut app, dir.path(), &saved, 1));
        assert_eq!(starts(dir.path()), vec![first], "{said}");
        assert!(tabs(&mut app).active().detached(), "premise: {said}");
        assert!(said.contains("couldn't tell"), "{said}");
        assert!(!said.contains("something runs"), "{said}");
        each_restart_looks_again(&mut app, dir.path(), saved.jar_program.unwrap());
    });
}

/// A tab of this spyc's, its jar lost under it.
#[test]
fn a_tab_whose_jar_was_lost_looks_again_at_each_restart() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let family = crate::test_programs::outlives_its_terminal_with_a_family(dir.path());
        assert!(app.open_pane_tab_in(&family, dir.path()));
        land(&mut app);
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let saved = saved_now(&mut app);
        let jar = i32::try_from(saved.jar_process.unwrap().pid).unwrap();
        killed(&socket, rustix::process::Pid::from_raw(jar).unwrap());
        eventually("the tab to lose its jar", || {
            app.drain_pane_output();
            !runs(jar) && tabs(&mut app).active().exit_status().is_some()
        });
        end_it(first);
        each_restart_looks_again(&mut app, dir.path(), saved.jar_program.unwrap());
    });
}

/// A tab whose program ran in no jar.
#[test]
fn a_tab_restored_from_outside_a_jar_looks_again_at_each_restart() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let family = crate::test_programs::outlives_its_terminal_with_a_family(dir.path());
        app.open_tab_outside_a_jar(&family, dir.path());
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        let saved = saved_and_crashed(&mut app);
        assert!(saved.jar_socket.is_none(), "premise: the tab has no jar");
        end_it(first);
        let said = restored(&mut app, dir.path(), &saved, 1);
        assert_eq!(starts(dir.path()), vec![first], "{said}");
        each_restart_looks_again(&mut app, dir.path(), saved.jar_program.unwrap());
    });
}
