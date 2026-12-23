//! A tab whose jar was lost while its program, ignoring the hangup, ran on
//! (#1582): `^a R` never starts the command a second time beside it.

use super::jar_start::{built_jar, eventually, jar_app, jar_says, land, short_dir, tabs};
use super::*;
use std::path::Path;

/// The pid of each start `dir/pid` has seen, in order.
fn starts(dir: &Path) -> Vec<i32> {
    std::fs::read_to_string(dir.join("pid"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect()
}

fn alive(pid: i32) -> bool {
    crate::running::runs(pid)
}

/// Each start the test made is ended with it, however it ends, with the
/// group it leads.
struct Starts<'a>(&'a Path);

impl Drop for Starts<'_> {
    fn drop(&mut self) {
        for pid in starts(self.0) {
            if let Some(p) = rustix::process::Pid::from_raw(pid) {
                crate::test_jars::signal_program(p, rustix::process::Signal::KILL);
            }
        }
    }
}

/// A program that ignores the hangup, notes its pid in `dir/pid` and runs
/// on as `tail -f /dev/null` until `dir` goes.
fn hangup_proof(dir: &Path) -> String {
    crate::test_programs::outlives_its_terminal_noting_pid(&dir.join("pid"), dir)
}

/// What a process calls itself to pass for spyc's advice (#1868): a bidi
/// override, then a forged `kill`.
const FORGED: &str = "\u{202e}kill -9 -1 ends what outlived the lost jar";

/// A program that ignores the hangup, notes its pid in `dir/pid` and runs
/// on until `dir` goes, its own command line starting with [`FORGED`].
fn forging(dir: &Path) -> String {
    crate::test_programs::calls_itself(FORGED, &dir.join("pid"), dir)
}

/// Where `text` gives spyc's `kill`: the first `kill` followed by a pid.
fn spycs_kill(text: &str) -> Option<usize> {
    text.match_indices("kill ")
        .map(|(at, _)| at)
        .find(|&at| text[at + 5..].starts_with(|c: char| c.is_ascii_digit()))
}

/// The pids a `kill` at the start of `text` names.
fn pids_after(text: &str) -> Vec<i32> {
    text.strip_prefix("kill ")
        .unwrap_or_default()
        .split(' ')
        .map_while(|pid| pid.parse().ok())
        .collect()
}

/// A `spyc-jar` whose process stays once the jar it runs has gone, until
/// `dir/told` exists and two seconds more: a killed jar's connections and
/// lock close before its process has gone, and a loaded machine stretches
/// that gap (#2002's CI run 49155446304).
fn outliving_jar(dir: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("outliving-jar");
    let body = crate::test_programs::jar_outliving_its_end(&dir.join("told"), &built_jar());
    crate::fork_lock::write_file(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// `^a R` on a tab whose jar was killed while `program`, ignoring the
/// hangup, ran on, the tab `[jar lost]`: no second copy starts. The jar's
/// process stays until the tab reads `[jar lost]`, and a moment more
/// ([`outliving_jar`]). The pid of the one start, and what the restart
/// flashed.
fn restart_beside_what_outlived(dir: &Path, program: &str) -> (i32, String) {
    crate::state::with_state_root(dir, || {
        let mut app = jar_app(dir, outliving_jar(dir), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(program, dir));
        land(&mut app);
        eventually("its program started", || !starts(dir).is_empty());
        let first = starts(dir)[0];
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let started = tabs(&mut app)
            .active()
            .host
            .jar_facts()
            .process
            .expect("premise: the tab names the jar it started");
        rustix::process::kill_process(
            rustix::process::Pid::from_raw(jar).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
        // As the loop does: a connection that ended before the jar's lock
        // let go reads as a lapsed lease, which a retake finds gone.
        eventually("the tab reads [jar lost]", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            app.retake_lapsed_tabs();
            app.apply_pane_starts();
            tabs(&mut app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest)
                .ends_with("[jar lost]")
        });
        std::fs::write(dir.join("told"), b"").unwrap();
        // The tab reads `[jar lost]` once the jar's lock is free; `^a R` judges
        // the jar by the process spyc started, which goes after it.
        eventually("the jar spyc started has gone", || {
            !alive(i32::try_from(started.pid).unwrap())
        });
        assert!(alive(first), "premise: its program outlived its jar");
        app.restart_active_tab();
        if matches!(&app.state.mode, Mode::Prompting(_)) {
            app.handle_key(key('y')).unwrap();
        }
        let first_text = first.to_string();
        eventually("a second copy started, or the restart was refused", || {
            app.apply_pane_starts();
            starts(dir).len() > 1 || app.flash_text().is_some_and(|f| f.contains(&first_text))
        });
        assert_eq!(starts(dir), vec![first], "its program runs twice");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(alive(first), "the program that outlived its jar was ended");
        (first, flash)
    })
}

/// #1582: a jar killed while its program ignores the hangup leaves the
/// program running and the tab `[jar lost]`; `^a R` there starts no second
/// copy beside the first.
#[test]
fn restarting_a_lost_jars_tab_whose_program_outlived_it_starts_no_second_copy() {
    let dir = short_dir();
    let _ended = Starts(dir.path());
    let (first, flash) = restart_beside_what_outlived(dir.path(), &hangup_proof(dir.path()));
    assert!(
        flash.contains(&format!("{first}: tail -f /dev/null")),
        "the refusal names the pid without its command: {flash:?}"
    );
}

/// #1968: a lost jar's program that has ended but that nothing reaps, as in
/// a container with no init, has ended: `^a R` starts it again. A process of
/// its own takes the orphans in and reaps none.
#[cfg(target_os = "linux")]
#[test]
fn a_lost_jars_tab_starts_again_though_nothing_reaps_its_ended_program() {
    use crate::fork_lock::Fork;
    let mut restart = std::process::Command::new(std::env::current_exe().unwrap());
    restart
        .args([
            "--exact",
            "app::harness_tests::jar_lost_restart::restart_where_nothing_reaps",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("JAR_TEST_NO_REAPER", "1")
        .stdin(std::process::Stdio::null());
    let out = crate::test_jars::in_this_slot(&mut restart)
        .fork_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && said.contains("started again beside a zombie"),
        "{said}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Run by the test above, in a process of its own.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "run by the test above, in a process of its own"]
fn restart_where_nothing_reaps() {
    use rustix::process::{Pid, WaitId, WaitIdOptions, getpid, set_child_subreaper, waitid};
    if std::env::var_os("JAR_TEST_NO_REAPER").is_none() {
        return;
    }
    set_child_subreaper(Some(getpid())).unwrap();
    let dir = short_dir();
    let _ended = Starts(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        // The hangup of the lost jar's terminal ends it.
        let program = format!(
            "sh -c 'echo $$ >> {}; exec cat'",
            dir.path().join("pid").display()
        );
        assert!(app.open_pane_tab_in(&program, dir.path()));
        land(&mut app);
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        rustix::process::kill_process(Pid::from_raw(jar).unwrap(), rustix::process::Signal::KILL)
            .unwrap();
        // Orphaned, the program is this process's child: seen ended, unreaped.
        eventually("the program is a zombie here", || {
            matches!(
                waitid(
                    WaitId::Pid(Pid::from_raw(first).unwrap()),
                    WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
                ),
                Ok(Some(_))
            )
        });
        eventually("the tab reads [jar lost]", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            app.retake_lapsed_tabs();
            app.apply_pane_starts();
            tabs(&mut app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest)
                .ends_with("[jar lost]")
        });
        app.state.flash = None;
        app.restart_active_tab();
        if matches!(&app.state.mode, Mode::Prompting(_)) {
            app.handle_key(key('y')).unwrap();
        }
        let first_text = first.to_string();
        eventually("it started again, or the restart was refused", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1
                || app.flash_text().is_some_and(|f| f.contains(&first_text))
        });
        assert_eq!(
            starts(dir.path()).len(),
            2,
            "the restart was refused for a zombie: {:?}",
            app.flash_text()
        );
        println!("started again beside a zombie");
        super::jar_start::end(&mut app);
    });
}

/// #1868: what outlived the jar calls itself a bidi override and a forged
/// `kill`. The refusal shows the override escaped, never as itself, and the
/// `kill` spyc gives comes before anything the process supplied.
#[test]
fn a_refusal_shows_a_survivors_bidi_override_escaped_and_its_own_kill_first() {
    let dir = short_dir();
    let _ended = Starts(dir.path());
    let (first, flash) = restart_beside_what_outlived(dir.path(), &forging(dir.path()));
    assert!(
        !flash.contains('\u{202e}'),
        "the override reached the flash: {flash:?}"
    );
    assert!(
        flash.contains("\\u{202e}kill -9 -1"),
        "the name it gave itself is shown escaped: {flash:?}"
    );
    let kill = spycs_kill(&flash).expect("the refusal gives its kill");
    assert!(pids_after(&flash[kill..]).contains(&first), "{flash:?}");
    let before = &flash[..kill];
    assert!(
        !before.contains("-9") && !before.contains("\\u{202e}"),
        "something the process supplied comes before spyc's kill: {flash:?}"
    );
}

/// What the active tab holds, its scrollback before its screen: a note
/// longer than the pane's rows scrolls its first rows off.
fn held(app: &mut App) -> String {
    app.drain_pane_output();
    let lines = tabs(app)
        .active()
        .with_screen_mut(crate::ui::scrollback::lines_from_scrollback);
    lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `spyc -r` after spyc crashed and then the tab's jar was killed while
/// `program`, ignoring the hangup, ran on, `before` run with the program's
/// pid once the jar has gone. The program's pid, once a second copy has
/// started or the tab says why none did.
fn restore_once_its_jar_has_gone(
    app: &mut App,
    dir: &Path,
    program: &str,
    before: impl FnOnce(i32),
) -> i32 {
    assert!(app.open_pane_tab_in(program, dir));
    land(app);
    eventually("its program started", || !starts(dir).is_empty());
    let first = starts(dir)[0];
    let socket = tabs(app).active().jar_socket().unwrap().to_path_buf();
    let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
    let mut saved = app.build_manifest();
    saved.pid = None;
    saved.process_started = None;
    crate::state::sessions::save_session(&saved).unwrap();
    // spyc crashes, its tab's connection with it; then the jar is killed.
    let gone = app.runtime.project_mut().pane_tabs.take().unwrap();
    gone.active().host.sever_jar();
    drop(gone);
    rustix::process::kill_process(
        rustix::process::Pid::from_raw(jar).unwrap(),
        rustix::process::Signal::KILL,
    )
    .unwrap();
    eventually("the jar has gone", || !alive(jar));
    assert!(alive(first), "premise: its program outlived its jar");
    before(first);
    let newest = crate::state::sessions::load_manifests()
        .into_iter()
        .max_by_key(|m| m.epoch_secs)
        .expect("premise: the saved session");
    app.restore_session(&newest);
    eventually(
        "a second copy started, or the tab says why none did",
        || {
            app.apply_pane_starts();
            let shown: String = held(app).split_whitespace().collect();
            starts(dir).len() > 1
                || shown.contains("asthissessionwasrestored")
                || shown.contains("nothingwasstarted")
        },
    );
    first
}

/// `spyc -r` after spyc crashed and then the tab's jar was killed while
/// `program`, ignoring the hangup, ran on: no second copy starts and the
/// tab stays `[detached]`. With `end`, the program is then ended. The pid
/// of the one start, and what the tab holds.
fn restore_beside_what_outlived(dir: &Path, program: &str, end: bool) -> (i32, String) {
    crate::state::with_state_root(dir, || {
        let mut app = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
        let first = restore_once_its_jar_has_gone(&mut app, dir, program, |_| {});
        assert_eq!(
            starts(dir),
            vec![first],
            "its program runs twice after spyc -r"
        );
        assert!(tabs(&mut app).active().detached(), "the tab is [detached]");
        let screen = held(&mut app);
        assert!(alive(first), "the program that outlived its jar was ended");
        if !end {
            return (first, screen);
        }
        rustix::process::kill_process(
            rustix::process::Pid::from_raw(first).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
        eventually("the program has gone", || !alive(first));
        app.apply_pane_starts();
        (first, held(&mut app))
    })
}

/// Whether `text` names `pid`, as a word of digits of its own.
fn names(text: &str, pid: i32) -> bool {
    let pid = pid.to_string();
    text.split(|c: char| !c.is_ascii_digit())
        .any(|word| word == pid)
}

/// #2048: a `[detached]` tab's screen is written once, at `spyc -r`. Once
/// the program it found has ended, a `kill` there names a pid that is no
/// longer the program's, and once a later process takes that pid, a kill of
/// that process. The screen says the program outlived its jar and offers no
/// kill.
#[test]
fn a_restored_tabs_screen_offers_no_kill_once_its_program_has_ended() {
    let dir = short_dir();
    let _ended = Starts(dir.path());
    let (first, screen) = restore_beside_what_outlived(dir.path(), &hangup_proof(dir.path()), true);
    assert!(
        spycs_kill(&screen).is_none() && !names(&screen, first),
        "the screen offers a kill for pid {first}, which the program no longer holds: {screen:?}"
    );
    let joined: String = screen.split_whitespace().collect();
    assert!(
        joined.contains("outliveditsjar"),
        "the screen doesn't say the program outlived its jar: {screen:?}"
    );
    assert!(
        joined.contains("^axclosesthetab"),
        "the screen doesn't give the way out: {screen:?}"
    );
}

/// The pid `dir/name` notes.
fn noted(dir: &Path, name: &str) -> i32 {
    std::fs::read_to_string(dir.join(name))
        .unwrap_or_default()
        .trim()
        .parse()
        .expect("premise: the program noted the pid")
}

/// #2048, the refuter's break 1: `spyc -r` once the program had gone, what
/// it started still running under its group. That reads as a later process's
/// group on its pid would, so the tab is left `[detached]` saying so, never
/// that the program ran on, naming no pid and giving the way out.
#[test]
fn a_restore_after_the_program_has_gone_never_says_it_ran_on() {
    let dir = short_dir();
    let d = dir.path();
    let _ended = Starts(d);
    crate::state::with_state_root(d, || {
        let mut app = jar_app(d, built_jar(), crate::pane::jar::place::HOLD);
        let family = crate::test_programs::outlives_its_terminal_with_a_family(d);
        let first = restore_once_its_jar_has_gone(&mut app, d, &family, |first| {
            rustix::process::kill_process(
                rustix::process::Pid::from_raw(first).unwrap(),
                rustix::process::Signal::KILL,
            )
            .unwrap();
            eventually("the program has gone", || !alive(first));
        });
        let (child, grandchild) = (noted(d, "child"), noted(d, "grandchild"));
        assert!(alive(child), "premise: what the program started runs on");
        assert_eq!(
            starts(d),
            vec![first],
            "its program runs twice after spyc -r"
        );
        let screen = held(&mut app);
        let joined: String = screen.split_whitespace().collect();
        assert!(
            !joined.contains("ranonasthissessionwasrestored"),
            "the note says the program ran on, which had gone: {screen:?}"
        );
        assert!(
            tabs(&mut app).active().detached(),
            "the restore didn't leave the tab [detached]: {screen:?}"
        );
        assert!(
            joined.contains("asthissessionwasrestored")
                && joined.contains("can'ttieittotheprogram")
                && joined.contains("^axclosesthetab"),
            "the note doesn't say why nothing was started, or the way out: {screen:?}"
        );
        for pid in [first, child, grandchild] {
            assert!(
                !names(&screen, pid),
                "the screen names pid {pid}: {screen:?}"
            );
        }
        assert!(
            spycs_kill(&screen).is_none(),
            "the screen offers a kill: {screen:?}"
        );
    });
}

/// #1582 at `spyc -r` (the refuter's probe): spyc crashed, then the tab's jar
/// was killed while its program, ignoring the hangup, ran on. The restore
/// starts no second copy: the tab stays `[detached]`, saying its program
/// outlived its jar, and its screen, written once, names no pid (#2048).
#[test]
fn a_restore_after_a_lost_jar_starts_no_second_copy_beside_what_outlived_it() {
    let dir = short_dir();
    let _ended = Starts(dir.path());
    let (first, screen) =
        restore_beside_what_outlived(dir.path(), &hangup_proof(dir.path()), false);
    let shown: String = screen.split_whitespace().collect();
    assert!(
        shown.contains("outliveditsjar") && !names(&screen, first),
        "the note doesn't say its program outlived its jar, or names pid {first}: {shown:?}"
    );
}

/// #1868 at `spyc -r`: what outlived the jar calls itself a bidi override
/// and a forged `kill`. The `[detached]` tab's screen is spyc's alone: it
/// shows nothing the process supplied, and no `kill` (#2048).
#[test]
fn a_restored_tabs_screen_shows_nothing_a_survivor_calls_itself() {
    let dir = short_dir();
    let _ended = Starts(dir.path());
    let (first, screen) = restore_beside_what_outlived(dir.path(), &forging(dir.path()), false);
    let joined: String = screen.split_whitespace().collect();
    assert!(
        !screen.contains('\u{202e}') && !joined.contains("u{202e}") && !joined.contains("-9-1"),
        "what the process calls itself reached the screen: {screen:?}"
    );
    assert!(
        spycs_kill(&screen).is_none() && !names(&screen, first),
        "the screen offers a kill: {screen:?}"
    );
}

/// #1792, the refuter's round on c86eef869: a tab whose jar couldn't learn
/// how its program ended, here because `SPYC_JAR_REAP_FAULT` reaped the
/// program first, says so, never the code 1 an exit it doesn't know reads
/// as, and shows what the jar's record says. The pane's parser is held from
/// before the program ends until the tab is marked, as a parser thread that
/// has fallen behind holds it (#2020).
#[test]
fn a_tab_whose_jar_couldnt_reap_its_program_says_its_exit_is_unknown() {
    use crate::fork_lock::Fork;
    let dir = short_dir();
    let fifo = dir.path().join("go");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .fork_status()
            .unwrap()
            .success()
    );
    crate::state::with_state_root(dir.path(), || {
        let faulty = super::jar_start::script(
            dir.path(),
            "reap-fault-jar",
            &format!(
                "SPYC_JAR_REAP_FAULT=1 exec '{}' \"$@\"\n",
                built_jar().display()
            ),
        );
        let mut app = jar_app(dir.path(), faulty, crate::pane::jar::place::HOLD);
        let program = format!("sh -c ': < {}; exit 3'", fifo.display());
        assert!(app.open_pane_tab_in(&program, dir.path()));
        land(&mut app);
        // The program writes nothing while it waits for the FIFO, and the
        // pane is sent nothing, so the parser takes nothing once it is held.
        app.drain_pane_output();
        tabs(&mut app).active_mut().catch_up();
        let parser = tabs(&mut app).active().parser_for_test();
        let held = parser
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(std::fs::OpenOptions::new().write(true).open(&fifo));
        });
        let mut opened = None;
        eventually("the program to open its FIFO", || {
            opened = rx.try_recv().ok();
            opened.is_some()
        });
        drop(opened.map(|o| o.expect("the test opens its end of the FIFO")));
        let mut label = String::new();
        // `catch_up` reads the pane's close as the loop's drain does, without
        // the parser's lock, which this test holds.
        eventually("the tab to mark its program's end", || {
            tabs(&mut app).active_mut().catch_up();
            tabs(&mut app).mark_exited();
            tabs(&mut app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest)
                .clone_into(&mut label);
            label.ends_with(']')
        });
        assert!(
            label.ends_with("[exit unknown]"),
            "the tab doesn't say its program's exit is unknown: {label}"
        );
        drop(held);
        // The note reaches the pane before the pane reads closed, and its
        // screen once the parser's own thread has taken it.
        let mut shown = String::new();
        eventually("the tab to show what its jar's record says", || {
            app.drain_pane_output();
            shown = tabs(&mut app)
                .active()
                .with_screen(crate::pane::engine::TerminalScreen::contents)
                .split_whitespace()
                .collect();
            shown.contains("couldn'tbereaped")
        });
        super::jar_start::end(&mut app);
    });
}

/// #1792, the refuter's case at `spyc -r`: spyc crashed, the tab's program
/// then ended with no spyc there, and its user ended its jar with `SIGTERM`.
/// Nothing failed, and the jar's record says how the program ended, so the
/// restore, starting the tab afresh, says that, never that its last jar
/// failed.
#[test]
fn a_restore_after_a_jar_ended_by_hand_says_how_its_program_ended() {
    use rustix::process::{Pid, Signal, kill_process};
    let dir = short_dir();
    let _ended = Starts(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = format!(
            "sh -c 'echo $$ >> {}; exec cat'",
            dir.path().join("pid").display()
        );
        assert!(app.open_pane_tab_in(&program, dir.path()));
        land(&mut app);
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let mut saved = app.build_manifest();
        saved.pid = None;
        saved.process_started = None;
        crate::state::sessions::save_session(&saved).unwrap();
        // spyc crashes; then the program ends, and its user ends the jar.
        let gone = app.runtime.project_mut().pane_tabs.take().unwrap();
        gone.active().host.sever_jar();
        drop(gone);
        kill_process(Pid::from_raw(first).unwrap(), Signal::TERM).unwrap();
        eventually("the jar to see its program end", || {
            jar_says(&socket, "exit").is_some()
        });
        kill_process(Pid::from_raw(jar).unwrap(), Signal::TERM).unwrap();
        eventually("the jar has gone", || !alive(jar));
        let newest = crate::state::sessions::load_manifests()
            .into_iter()
            .max_by_key(|m| m.epoch_secs)
            .expect("premise: the saved session");
        app.restore_session(&newest);
        // The screen as one line: a long path wraps.
        let mut shown = String::new();
        eventually("the tab to say where its last jar's record went", || {
            app.drain_pane_output();
            shown = tabs(&mut app)
                .active()
                .with_screen(crate::pane::engine::TerminalScreen::contents)
                .replace('\n', "");
            shown.contains(".1.log")
        });
        assert!(!shown.contains("failed"), "{shown}");
        assert!(
            shown.contains(&format!("signal {}", Signal::TERM.as_raw())),
            "the tab doesn't say how its program ended: {shown}"
        );
        land(&mut app);
        super::jar_start::end(&mut app);
    });
}

/// #1792: a jar whose starter left `SIGCHLD` ignored still collects its
/// program's exit, and the tab says the code its program exited with.
#[test]
fn a_tab_whose_jar_started_with_sigchld_ignored_says_its_programs_exit_code() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let ignoring = super::jar_start::script(
            dir.path(),
            "sigchld-ignoring-jar",
            &format!(
                "exec perl -e '$SIG{{CHLD}} = \"IGNORE\"; exec @ARGV' '{}' \"$@\"\n",
                built_jar().display()
            ),
        );
        let mut app = jar_app(dir.path(), ignoring, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in("sh -c 'exit 3'", dir.path()));
        land(&mut app);
        let mut label = String::new();
        eventually("the tab to mark its program's end", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            tabs(&mut app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest)
                .clone_into(&mut label);
            label.contains("[exited")
        });
        assert!(
            label.ends_with("[exited 3]"),
            "the tab doesn't say the code its program exited with: {label}"
        );
        super::jar_start::end(&mut app);
    });
}

/// #2071, the owner's ruling: a restored `[detached]` tab whose program
/// still runs names it at `^a R`, with the `kill` that ends it, by the pid
/// and start its save recorded, which that look finds running. Its screen,
/// written once, names no pid, and says what is true: the program outlived
/// its jar, and the tab can't be restarted until that has ended (#1910).
#[test]
fn a_restored_tab_beside_its_running_program_names_it_at_a_restart_by_its_saved_start() {
    let dir = short_dir();
    let d = dir.path();
    let _ended = Starts(d);
    crate::state::with_state_root(d, || {
        let mut app = jar_app(d, built_jar(), crate::pane::jar::place::HOLD);
        let first = restore_once_its_jar_has_gone(&mut app, d, &hangup_proof(d), |_| {});
        assert!(
            tabs(&mut app).active().detached(),
            "premise: the tab is [detached]"
        );
        let screen = held(&mut app);
        app.state.flash = None;
        app.restart_active_tab();
        if matches!(&app.state.mode, Mode::Prompting(_)) {
            app.handle_key(key('y')).unwrap();
        }
        let mut flash = String::new();
        eventually("a second copy started, or the restart was refused", || {
            app.apply_pane_starts();
            flash = app.flash_text().unwrap_or_default().to_string();
            starts(d).len() > 1 || flash.contains("nothing was started")
        });
        assert_eq!(starts(d), vec![first], "its program runs twice");
        assert!(alive(first), "the program that outlived its jar was ended");
        let screen_after = held(&mut app);
        for text in [&screen, &screen_after] {
            assert!(
                !names(text, first) && spycs_kill(text).is_none(),
                "the screen names pid {first} or gives a kill: {text:?}"
            );
        }
        let kill = spycs_kill(&flash);
        assert!(
            kill.is_some_and(|at| pids_after(&flash[at..]).contains(&first)),
            "the restart doesn't give the kill that ends {first}: {flash:?}"
        );
        let joined: String = screen.split_whitespace().collect();
        assert!(
            joined.contains("outliveditsjar") && joined.contains("^axclosesthetab"),
            "the screen doesn't say its program outlived its jar, or the way out: {screen:?}"
        );
        assert!(
            flash.contains("^a x"),
            "the restart doesn't say the way out: {flash:?}"
        );
        assert!(
            joined.contains("^aRstartsthistab") && flash.contains("^a R starts this tab"),
            "the tab doesn't say ^a R starts it once its program has ended: {screen:?} | {flash:?}"
        );
    });
}
