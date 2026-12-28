//! A jarred tab's start, off the loop: the tab opens at once on a stand-in
//! saying it's starting while its jar is slow, goes live when the jar answers
//! with its program run once, which reads what's typed meanwhile. A jar that
//! never answers fails the tab, having run nothing, and `^a R` starts it
//! again. A restored tab whose jar is stopped is taken back once it answers.
//! Slowness comes from wrapper binaries held on a file and from `SIGSTOP`,
//! never from timing.

use crate::fork_lock::Fork;

use super::*;
use crate::pane::jar::Place;
use crate::pane::jar::test_dir::HeldElsewhere;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A test's program is ended before the test is: a pane's jar outlives it.
const END: Duration = Duration::from_millis(500);

/// A directory under `/tmp` whose jars end with it.
pub(super) fn short_dir() -> crate::pane::jar::test_dir::TestDir {
    crate::pane::jar::test_dir::TestDir::new("js")
}

/// The `spyc-jar` this build made ([`crate::pane::jar::test_dir::built_jar`]).
pub(super) fn built_jar() -> PathBuf {
    crate::pane::jar::test_dir::built_jar()
}

/// An executable shell script at `dir/name`.
pub(super) fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    crate::fork_lock::write_file(&path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// A `spyc-jar` that marks `began` and waits for `go` before it runs: its
/// start is as slow as the test makes it. It gives up once the test's
/// directory has gone: a test that ends first never makes `go`, and a jar
/// that hasn't bound its socket is one its `TestDir` can't find to end.
pub(super) fn gated_jar(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("gated-jar");
    let body =
        crate::test_programs::gated_jar(Some(&dir.join("began")), &dir.join("go"), &built_jar());
    crate::fork_lock::write_file(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

pub(super) fn jar_app(dir: &Path, binary: PathBuf, hold: Duration) -> App {
    let mut app = App::test_app(dir.to_path_buf());
    jars_in(&mut app, dir, binary, hold);
    app
}

/// Have `app` run its tabs in jars under `dir`.
pub(super) fn jars_in(app: &mut App, dir: &Path, binary: PathBuf, hold: Duration) {
    app.state.active_project_mut().config.pane.jars = true;
    app.runtime.jar_place = Some(Place {
        binary,
        dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
        tokens: dir.join("tokens"),
        hold,
        repaint_hold: Duration::from_secs(2),
    });
}

/// End the tab, its program with it, and assert that `noted` holds its pid,
/// once: the only start. Its own pid, so an earlier start's note can't pass
/// for its note, and it waits for the whole line (#1616).
///
/// The read waits on every jar under `dir` ending ([`every_jar_ended`]), so a
/// second start whose jar had bound its socket by then is noted too, though
/// it came after the tab's. One whose jar hadn't bound it, or a second
/// jarless start, which has no jar to settle on, is past what a test sees
/// without a clock deciding that none will come.
fn assert_started_once(app: &mut App, dir: &Path, noted: &Path) {
    let own = tabs(app)
        .active()
        .process_id()
        .expect("the tab's program runs");
    let line = format!("{own}\n");
    // A terminal echoes what's typed before the program behind it has read
    // anything: what it shows doesn't say the program noted its start yet.
    eventually("the tab's program noted its start", || {
        std::fs::read_to_string(noted).is_ok_and(|s| s.split_inclusive('\n').any(|l| l == line))
    });
    end(app);
    every_jar_ended(dir, noted);
    let started = std::fs::read_to_string(noted).unwrap_or_default();
    assert_eq!(started, line, "started once, as {own}");
}

/// A program that notes its pid in `pid`, a line a start, then echoes what's
/// typed.
fn noting_pid(pid: &Path) -> String {
    format!("sh -c 'echo $$ >> {}; exec cat'", pid.display())
}

/// Wait until no jar under `dir` is live, none if none ever bound its
/// socket, or until `noted` holds a second start: a jar ends only once its
/// program has, so every start those jars made is noted by then.
fn every_jar_ended(dir: &Path, noted: &Path) {
    let jars = dir.join("spyc").join("jars");
    let mut patience =
        crate::patience::Patience::new("the tab's jars to end, and their programs with them");
    loop {
        let note = std::fs::read_to_string(noted).unwrap_or_default();
        let live = live_jars(&jars);
        if live == 0 || note.lines().count() > 1 {
            return;
        }
        patience.tick(|| {
            format!(
                "{live} jar(s) still live; {} holds {note:?}",
                noted.display()
            )
        });
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// How many jars under `jars` are live.
fn live_jars(jars: &Path) -> usize {
    std::fs::read_dir(jars).map_or(0, |d| {
        d.filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|x| x == "sock"))
            .filter(|e| {
                crate::pane::jar::place::socket_state(&e.path())
                    == crate::pane::jar::place::SocketState::Live
            })
            .count()
    })
}

pub(super) fn tabs(app: &mut App) -> &mut crate::pane::PaneTabs {
    app.runtime.project_mut().pane_tabs.as_mut().unwrap()
}

fn screen(app: &mut App) -> String {
    tabs(app)
        .active()
        .with_screen(crate::pane::engine::TerminalScreen::contents)
}

/// Poll until `done` holds; a clock never decides that it won't
/// ([`crate::patience`]).
pub(super) fn eventually(what: &str, done: impl FnMut() -> bool) {
    crate::patience::until(what, Duration::from_millis(20), done);
}

/// Land the pane's output until its screen shows `needle`, through
/// [`crate::patience`].
pub(super) fn shows(app: &mut App, needle: &str) {
    let mut patience = crate::patience::Patience::new(format!("the screen to show {needle:?}"));
    loop {
        app.drain_pane_output();
        if screen(app).contains(needle) {
            return;
        }
        patience.tick(|| format!("it shows {:?}", screen(app)));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// [`App::land_started_pane`].
pub(super) fn land(app: &mut App) {
    app.land_started_pane();
}

pub(super) fn type_into(app: &mut App, bytes: &[u8]) {
    tabs(app).active_mut().send_bytes(bytes).unwrap();
}

/// Arm the tab's `/resume`, due at once, as a restore does.
fn arm_resume(app: &mut App) {
    tabs(app).tabs_mut()[0].info.pending_resume_send =
        Some(crate::pane::tabs::PendingResumeSend::Text {
            sid: "sid".into(),
            after: Instant::now(),
        });
}

/// Where the tab's `/resume` is.
#[derive(Debug, PartialEq, Eq)]
enum Resume {
    Unarmed,
    DueAt(Instant),
    Typed,
}

fn resume_due(app: &mut App) -> Resume {
    use crate::pane::tabs::PendingResumeSend;
    match &tabs(app).tabs()[0].info.pending_resume_send {
        None => Resume::Unarmed,
        Some(PendingResumeSend::Text { after, .. }) => Resume::DueAt(*after),
        Some(_) => Resume::Typed,
    }
}

pub(super) fn end(app: &mut App) {
    tabs(app).active_mut().shutdown_reporting(END, || {});
}

/// End every tab of `app`, which ran them in stand-in jars, and see those jars
/// go. Nothing takes a tab back from a stand-in, so for a restore to start
/// their programs again, `saved`, the tabs as saved, name no jar from here on.
pub(in crate::app) fn end_stand_ins<'a>(
    mut app: App,
    saved: impl IntoIterator<Item = &'a mut crate::state::sessions::SavedTab>,
) {
    let mut jars = Vec::new();
    for (_, tabs) in app.runtime.every_tab_set_mut() {
        for tab in tabs.tabs_mut().iter_mut() {
            jars.extend(tab.pane.jar_socket().map(Path::to_path_buf));
            tab.pane.shutdown_reporting(END, || {});
        }
    }
    drop(app);
    eventually("the stand-in jars to go", || {
        jars.iter().all(|jar| !jar.exists())
    });
    for tab in saved {
        tab.jar_socket = None;
    }
}

/// See the stand-in jars `saved` names go, their programs ended or ending, and
/// name them no more: nothing takes a tab back from a stand-in, so a restore
/// of `saved` then starts its programs again.
pub(super) fn stand_ins_gone<'a>(
    saved: impl IntoIterator<Item = &'a mut crate::state::sessions::SavedTab>,
) {
    for tab in saved {
        if let Some(jar) = tab.jar_socket.take() {
            eventually("a tab's stand-in jar to go", || !jar.exists());
        }
    }
}

/// Test 5 of the timer brief: a jar slow to start gives the tab a stand-in
/// at once, the loop free meanwhile; the tab goes live when the jar answers,
/// its program run once.
#[test]
fn a_tab_whose_jar_is_slow_to_start_shows_it_starting_then_goes_live() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(
            dir.path(),
            gated_jar(dir.path()),
            crate::pane::jar::place::HOLD,
        );
        let ran = dir.path().join("ran");
        // The jar waits for `go`, which only this thread makes, after this.
        assert!(app.open_pane_tab_in(&noting_pid(&ran), dir.path()));
        eventually("the jar began", || dir.path().join("began").exists());
        assert!(tabs(&mut app).active().starting(), "the tab is starting");
        shows(&mut app, "Starting this tab's jar");
        assert!(!ran.exists(), "nothing runs before the jar answers");
        arm_resume(&mut app);
        app.send_pending_resumes(Instant::now());
        assert!(
            matches!(resume_due(&mut app), Resume::DueAt(_)),
            "a starting tab's `/resume` waits for its pane"
        );

        std::fs::write(dir.path().join("go"), "").unwrap();
        let landed = Instant::now();
        land(&mut app);
        assert!(!tabs(&mut app).active().starting(), "the tab is live");
        assert!(
            matches!(resume_due(&mut app), Resume::DueAt(at) if at > landed),
            "a program started now gets its `/resume` once its banner settles"
        );
        type_into(&mut app, b"typed\r");
        shows(&mut app, "typed");
        assert_started_once(&mut app, dir.path(), &ran);
    });
}

/// Who looks at the tabs' output: a frame, or the loop and then a frame. Each
/// marks a tab by itself.
#[derive(Clone, Copy, Debug)]
enum Look {
    Frame,
    LoopThenFrame,
}

/// What the tab bar shows of each of `count` tabs after `look`: its dot, `+`
/// or a blank.
fn drawn_marks(app: &mut App, look: Look, count: usize) -> String {
    if matches!(look, Look::LoopThenFrame) {
        app.drain_pane_output();
    }
    (1..=count)
        .map(|n| super::project_tabs::tab_glyph(app, n).expect("the tab is drawn"))
        .collect()
}

/// Whether each of the first `count` tabs has gone live and shown all its jar
/// had for it.
fn live_and_read(app: &mut App, count: usize) -> bool {
    app.apply_pane_starts();
    (tabs(app).tabs().iter().take(count)).all(|t| !t.pane.starting() && t.pane.host.replay_ended())
}

/// Of the tabs out of view, only one whose program has printed is drawn with a
/// `+`: neither what spyc says there while its jar starts nor the end of an
/// empty replay is output, whoever looks.
#[test]
fn only_a_tab_whose_program_printed_is_drawn_with_a_plus() {
    for look in [Look::Frame, Look::LoopThenFrame] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let gate = gated_jar(dir.path());
            let mut app = jar_app(dir.path(), gate, crate::pane::jar::place::HOLD);
            for command in ["cat", "cat", "sh -c 'printf x; exec cat'", "cat"] {
                assert!(app.open_pane_tab_in(command, dir.path()));
            }
            eventually("what each starting tab says is looked at", || {
                drawn_marks(&mut app, look, 4);
                (tabs(&mut app).tabs().iter().take(3))
                    .all(|t| t.pane.starting() && t.pane.output_dirty)
            });
            let starting = drawn_marks(&mut app, look, 4);

            std::fs::write(dir.path().join("go"), "").unwrap();
            eventually("the tab that printed is marked", || {
                live_and_read(&mut app, 4) && drawn_marks(&mut app, look, 4).ends_with("+ ")
            });
            let live = drawn_marks(&mut app, look, 4);
            (tabs(&mut app).tabs_mut()[0].pane)
                .send_bytes(b"x")
                .unwrap();
            eventually("one byte marks a silent tab", || {
                drawn_marks(&mut app, look, 4).starts_with('+')
            });
            let printed = drawn_marks(&mut app, look, 4);
            for tab in tabs(&mut app).tabs_mut() {
                tab.pane.shutdown_reporting(END, || {});
            }
            assert_eq!(
                [starting.as_str(), &live, &printed],
                ["    ", "  + ", "+ + "],
                "{look:?}"
            );
        });
    }
}

/// An agent that has printed nothing is drawn idle, not working, while its jar
/// starts and once it runs, and working once it prints.
#[test]
fn an_agent_that_printed_nothing_is_drawn_idle() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let gate = gated_jar(dir.path());
        let mut app = jar_app(dir.path(), gate, crate::pane::jar::place::HOLD);
        let agent = script(dir.path(), "claude", "exec cat\n");
        assert!(app.open_pane_tab_in(&agent.display().to_string(), dir.path()));
        assert!(app.open_pane_tab_in("cat", dir.path()));
        let drawn = |app: &mut App| {
            app.drain_pane_output();
            app.settle_agent_activity(super::project_tabs::now(), &mut RunCtx::for_test());
            super::project_tabs::tab_glyph(app, 1)
        };
        eventually("what the starting tab says is looked at", || {
            drawn(&mut app);
            tabs(&mut app).tabs()[0].pane.output_dirty
        });
        let starting = drawn(&mut app);
        std::fs::write(dir.path().join("go"), "").unwrap();
        eventually("both tabs are live", || live_and_read(&mut app, 2));
        let live = drawn(&mut app);
        (tabs(&mut app).tabs_mut()[0].pane)
            .send_bytes(b"x")
            .unwrap();
        eventually("its output is drawn as work", || {
            drawn(&mut app) == Some('●')
        });
        for tab in tabs(&mut app).tabs_mut() {
            tab.pane.shutdown_reporting(END, || {});
        }
        assert_eq!([starting, live], [Some('·'), Some('·')]);
    });
}

/// What's typed into a starting tab goes to its program once the tab is live,
/// ahead of what's typed after. `cat` never says how it wants its input, so
/// this is the wait for that ending by itself.
#[test]
fn keys_typed_into_a_starting_tab_reach_its_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(
            dir.path(),
            gated_jar(dir.path()),
            crate::pane::jar::place::HOLD,
        );
        assert!(app.open_pane_tab_in("cat", dir.path()));
        eventually("the jar began", || dir.path().join("began").exists());
        type_into(&mut app, b"early-");
        std::fs::write(dir.path().join("go"), "").unwrap();
        land(&mut app);
        type_into(&mut app, b"late\r");
        shows(&mut app, "early-late");
        end(&mut app);
    });
}

/// Test 6 of the timer brief: a jar that ends without answering fails its
/// tab, says why, and ran nothing (one that runs on is waited for, never
/// failed on time: #1473). No owner asked that jar for its program, so
/// `^a R`, with a jar that answers, starts the tab (#2532).
#[test]
fn a_tab_whose_jar_ends_unanswered_fails_having_run_nothing_and_a_restart_starts_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        // Silent until the test makes `answers`. A mark the first start wrote
        // itself would race the hold, which kills a start slow to write it,
        // and leave the restart silent too.
        let answers = dir.path().join("answers");
        let silent_until = script(
            dir.path(),
            "silent-until",
            &format!(
                "if [ -e '{answers}' ]; then exec '{jar}' \"$@\"; fi\nexec sleep 1\n",
                answers = answers.display(),
                jar = built_jar().display(),
            ),
        );
        let mut app = jar_app(dir.path(), silent_until, Duration::from_secs(2));
        let ran = dir.path().join("ran");
        assert!(app.open_pane_tab_in(&noting_pid(&ran), dir.path()));
        land(&mut app);
        shows(&mut app, "ended before it answered");
        eventually("the tab ended", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            tabs(&mut app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest)
                .ends_with("[not started]")
        });
        assert!(!ran.exists(), "the program never ran");

        // The jar that answers gets a production hold: under load, starting
        // it takes longer than the two seconds that fail the first one fast.
        app.runtime.jar_place.as_mut().unwrap().hold = crate::pane::jar::place::HOLD;
        std::fs::write(&answers, "").unwrap();
        app.restart_active_tab_now();
        land(&mut app);
        // A verdict either way: the restart starts the program, or refuses.
        eventually("the restart to start the program or refuse", || {
            app.drain_pane_output();
            ran.exists() || screen(&mut app).contains("restart: nothing was started")
        });
        assert!(ran.exists(), "nothing had run: {}", screen(&mut app));
        end(&mut app);
    });
}

/// A tab closed while its jar starts leaves nothing running: the pane that
/// lands for it is ended, its program with it. The program may be ended
/// before it has run a line, so the test waits on the jar, which ends only
/// once its program has: then no jar of the tab's runs, and a program that
/// noted its pid no longer does.
#[test]
fn a_tab_closed_while_it_starts_leaves_nothing_running() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(
            dir.path(),
            gated_jar(dir.path()),
            crate::pane::jar::place::HOLD,
        );
        let pid = dir.path().join("pid");
        let program = noting_pid(&pid);
        assert!(app.open_pane_tab_in(&program, dir.path()));
        eventually("the jar began", || dir.path().join("began").exists());
        assert!(
            !tabs(&mut app).remove_at(0, &crate::pane::Closes::default()),
            "the only tab closed"
        );
        app.runtime.project_mut().pane_tabs = None;
        std::fs::write(dir.path().join("go"), "").unwrap();
        land(&mut app);
        every_jar_ended(dir.path(), &pid);
        let noted = std::fs::read_to_string(&pid).unwrap_or_default();
        for pid in noted.lines().filter_map(|p| p.trim().parse::<i32>().ok()) {
            assert!(!crate::running::runs(pid), "its program still runs");
        }
    });
}

/// Test 7 of the timer brief, at the tab: a restored tab whose jar is stopped
/// while it's taken back opens on its stand-in and is taken back once the jar
/// answers, the same program, typing reaching it.
#[test]
fn a_restored_tab_whose_jar_is_stopped_is_taken_back_once_it_answers() {
    use rustix::process::{Pid, Signal, kill_process};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let pid = dir.path().join("pid");
        let program = noting_pid(&pid);
        assert!(app.open_pane_tab_in(&program, dir.path()));
        land(&mut app);
        eventually("its program noted its pid", || {
            std::fs::read_to_string(&pid).is_ok_and(|p| p.ends_with('\n'))
        });
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let id = tabs(&mut app).active_info().id.clone();
        // As a crash of spyc leaves it: the jar and its program run on.
        let first = app.runtime.project_mut().pane_tabs.take().unwrap();
        first.active().host.sever_jar();
        drop(first);
        let jar = spyc_jar::client::describe(&socket)
            .unwrap()
            .into_iter()
            .find(|(k, _)| k == "pid")
            .map(|(_, v)| v.parse::<i32>().unwrap())
            .unwrap();
        let jar = Pid::from_raw(jar).unwrap();
        kill_process(jar, Signal::STOP).unwrap();

        let saved = crate::state::sessions::SavedTab {
            command: program.clone(),
            label: program.clone(),
            cwd: dir.path().to_path_buf(),
            agent_kind: crate::state::sessions::AgentKind::Other,
            agent_session_id: None,
            agent_session_name: None,
            codex_home: None,
            codex_home_unresolved: false,
            claude_home: None,
            claim_owner: String::new(),
            pane_id: id,
            agent_hint: None,
            unopened: false,
            jar_socket: Some(socket),
            live: None,
            jar_process: None,
            jar_program: None,
            program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
            copy_of: None,
            built_by_spyc: false,
            remote: None,
            vim: None,
        };
        assert!(app.spawn_pane_tab(
            &program,
            dir.path(),
            super::super::pane_tabs::TabSlot::Append,
            None,
            Some(&saved),
            None,
        ));
        assert!(tabs(&mut app).active().starting(), "the tab is starting");
        shows(&mut app, "Taking this tab's program back");
        arm_resume(&mut app);
        kill_process(jar, Signal::CONT).unwrap();
        land(&mut app);
        assert!(
            tabs(&mut app).active().adopted(),
            "the program was taken back"
        );
        assert_eq!(
            resume_due(&mut app),
            Resume::Unarmed,
            "a program taken back is in its conversation: no `/resume`"
        );
        type_into(&mut app, b"typed\r");
        shows(&mut app, "typed");
        assert_started_once(&mut app, dir.path(), &pid);
    });
}

/// Open a jarred tab running `cat` that notes its pid in `dir/pid`, landed;
/// its program's pid.
pub(super) fn live_tab(app: &mut App, dir: &Path) -> i32 {
    let pid = dir.join("pid");
    assert!(app.open_pane_tab_in(&noting_pid(&pid), dir));
    land(app);
    eventually("its program noted its pid", || {
        std::fs::read_to_string(&pid).is_ok_and(|p| p.ends_with('\n'))
    });
    let noted = std::fs::read_to_string(&pid).unwrap();
    assert_eq!(noted.lines().count(), 1, "started once: {noted}");
    noted.trim().parse().unwrap()
}

/// End the tab's connection as its jar does a lapsed lease, and wait until
/// spyc sees it.
pub(super) fn lapse(app: &mut App) {
    tabs(app).active().host.sever_jar();
    eventually("the tab's lease lapsed", || {
        app.drain_pane_output();
        tabs(app).active().lease_lapsed()
    });
}

/// A tab whose jar ended its lease (as a spyc stopped past the deadline
/// finds) is taken back, the same program, what it printed before still
/// shown, and typing reaches it.
#[test]
fn a_tab_whose_jar_ended_its_lease_is_taken_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = live_tab(&mut app, dir.path());
        type_into(&mut app, b"before\r");
        shows(&mut app, "before");
        lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        assert!(
            tabs(&mut app).active().starting(),
            "on a stand-in meanwhile"
        );
        land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "its jar was taken back");
        assert_eq!(
            tabs(&mut app).active().process_id(),
            u32::try_from(program).ok(),
            "the same program"
        );
        shows(&mut app, "before");
        type_into(&mut app, b"after\r");
        shows(&mut app, "after");
        assert!(!app.retake_lapsed_tabs(), "taken back once");
        end(&mut app);
    });
}

/// #2535: what is typed once the jar has ended its lease, before spyc has
/// taken the tab back, reaches the program whole and in order, with what is
/// typed meanwhile: never the end of a line without its start.
#[test]
fn a_line_typed_as_the_tabs_lease_has_ended_reaches_its_program_whole() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        live_tab(&mut app, dir.path());
        lapse(&mut app);
        for key in [b"a", b"-", b"w"] {
            type_into(&mut app, key);
        }
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        type_into(&mut app, b"hole-");
        land(&mut app);
        type_into(&mut app, b"line\r");
        shows(&mut app, "line");
        shows(&mut app, "a-whole-line");
        end(&mut app);
    });
}

/// A tab left detached because its jar answers to another spyc has no lease
/// of this spyc's to lapse: it's never taken back, so it can't loop.
#[test]
fn a_detached_tab_is_not_taken_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = App::test_app(dir.path().to_path_buf());
        let wake = app.make_pane_wake();
        let mut pane = crate::pane::Pane::standing_in(
            crate::pane::jar::ended("", crate::pane::jar::Lost::Held, (24, 80)),
            false,
            (24, 80),
            wake,
        )
        .unwrap();
        eventually("the detached tab ended", || {
            pane.drain_output();
            pane.is_closed()
        });
        pane.try_harvest_exit_status();
        assert!(!pane.lease_lapsed());
    });
}

/// A tab whose jar is gone by the time it's taken back ends `[jar lost]`,
/// its program never started afresh. The test waits for the jar to be gone
/// through the gap a killed jar passes through on Linux (#1786): its files
/// closed, so its lock is free, while it hasn't yet ended. A take-back in
/// that gap finds a jar that runs and can't be reached, and leaves the tab
/// detached.
#[test]
fn a_tab_whose_jar_is_gone_when_taken_back_ends_jar_lost() {
    use rustix::process::{Pid, Signal, kill_process};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = live_tab(&mut app, dir.path());
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let jar: i32 = spyc_jar::client::describe(&socket)
            .unwrap()
            .into_iter()
            .find(|(k, _)| k == "pid")
            .map(|(_, v)| v.parse().unwrap())
            .unwrap();
        let process = crate::pane::jar::process_of(u32::try_from(jar).unwrap()).unwrap();
        lapse(&mut app);
        kill_process(Pid::from_raw(program).unwrap(), Signal::KILL).unwrap();
        // The gap, held: the jar stopped, and a fresh lock file nothing holds
        // in place of the one it holds.
        kill_process(Pid::from_raw(jar).unwrap(), Signal::STOP).unwrap();
        let lock = spyc_jar::lock::path(&socket);
        let fresh = dir.path().join("fresh.lock");
        std::fs::write(&fresh, b"").unwrap();
        std::fs::rename(&fresh, &lock).unwrap();
        assert!(
            !jar_gone(process),
            "a jar whose lock is free while it still runs was taken for gone"
        );
        kill_process(Pid::from_raw(jar).unwrap(), Signal::KILL).unwrap();
        eventually("the jar is gone", || jar_gone(process));
        assert!(app.retake_lapsed_tabs());
        land(&mut app);
        shows(&mut app, "gone");
        ends_jar_lost(&mut app);
        every_jar_ended(dir.path(), &dir.path().join("pid"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("pid"))
                .unwrap()
                .lines()
                .count(),
            1,
            "the program wasn't started afresh"
        );
    });
}

/// Mark the tab once it ends, and assert that it reads `[jar lost]`. A mark
/// stays as first made, so another label is a failure, never waited out.
fn ends_jar_lost(app: &mut App) {
    eventually("the tab ended", || {
        app.drain_pane_output();
        tabs(app).active().is_closed()
    });
    tabs(app).mark_exited();
    let label = tabs(app)
        .active_info()
        .label
        .as_given(crate::pane::tabs::AsGiven::ForTest)
        .to_string();
    assert!(
        label.ends_with("[jar lost]"),
        "the tab reads {label:?}, showing {:?}",
        screen(app)
    );
}

/// A jar is gone from the moment it ends, though Linux shows its process a
/// moment more: a zombie (`Z`), then, while its parent reaps it, dead
/// (`X`). A take-back that found the zombie gone and lands while the kernel
/// shows `X` ends the tab `[jar lost]`, never `[detached]` with a program
/// said to run on in a jar that has gone.
#[cfg(target_os = "linux")]
#[test]
fn a_tab_whose_jar_is_being_reaped_as_its_take_back_lands_ends_jar_lost() {
    use crate::proc_group::{SHOWN_STAT, stat_in_state};
    use rustix::process::{Pid, Signal, kill_process};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = live_tab(&mut app, dir.path());
        let process = tabs(&mut app).active().host.jar_facts().process.unwrap();
        let jar = Pid::from_raw(i32::try_from(process.pid).unwrap()).unwrap();
        let reaped = stat_in_state(process.pid, 'X', 0);
        lapse(&mut app);
        kill_process(Pid::from_raw(program).unwrap(), Signal::KILL).unwrap();
        kill_process(jar, Signal::KILL).unwrap();
        eventually("the jar is gone", || jar_gone(process));
        assert!(app.retake_lapsed_tabs());
        eventually("the take-back to come back", || {
            app.runtime.pane_starts.wait(Duration::from_millis(50))
        });
        SHOWN_STAT.set(Some((process.pid, reaped)));
        assert!(app.apply_pane_starts());
        SHOWN_STAT.set(None);
        shows(&mut app, "gone");
        ends_jar_lost(&mut app);
    });
}

/// Whether the killed jar `process` is gone, as a take-back judges it
/// (`jar::runs`): its free lock alone isn't that (#1786).
fn jar_gone(process: crate::pane::jar::JarProcess) -> bool {
    !crate::pane::jar::runs(process)
}

/// Whether spyc is offering to run tabs without jars.
pub(super) fn offering(app: &App) -> bool {
    matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::JarlessFallback))
}

/// No usable jar, with jars on: the tab doesn't start, says to check spyc's
/// installation, and spyc offers to run tabs without jars. Taken, the tab's
/// program runs once, outside any jar, and so does a tab opened after: its
/// jar's spawn failed, so nothing ran in its place (#1792).
#[test]
fn with_no_usable_jar_a_tab_opened_once_the_user_says_so_runs_without_one() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let missing = dir.path().join("missing").join("spyc-jar");
        let mut app = jar_app(dir.path(), missing, crate::pane::jar::place::HOLD);
        let ran = dir.path().join("ran");
        assert!(app.open_pane_tab_in(&noting_pid(&ran), dir.path()));
        land(&mut app);
        shows(&mut app, "installation");
        assert!(offering(&app), "spyc offers to run tabs without jars");
        assert!(!ran.exists(), "nothing ran before the user said so");

        let fx = app.handle_key(key('y')).unwrap();
        // What the answer asks for, run as the loop's executor runs it.
        assert!(matches!(fx.as_slice(), [Effect::RunTabsWithoutJars]));
        app.run_tabs_without_jars();
        assert!(!offering(&app));
        eventually("the tab to run its program or refuse", || {
            app.drain_pane_output();
            ran.exists() || screen(&mut app).contains("nothing was started")
        });
        assert!(
            ran.exists(),
            "the tab refused to start: {}",
            screen(&mut app)
        );
        assert!(!tabs(&mut app).active().starting(), "started without a jar");
        assert!(tabs(&mut app).active().jar_socket().is_none(), "no jar");
        type_into(&mut app, b"typed\r");
        shows(&mut app, "typed");
        assert_started_once(&mut app, dir.path(), &ran);

        assert!(app.open_pane_tab_in("cat", dir.path()));
        assert!(!tabs(&mut app).active().starting(), "a later tab, unasked");
        assert!(!offering(&app));
        end(&mut app);
    });
}

/// #1611: the offer says running without jars is deprecated, and goes in 3.1.
#[test]
fn the_offer_to_run_without_jars_says_it_is_deprecated() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let missing = dir.path().join("missing").join("spyc-jar");
        let mut app = jar_app(dir.path(), missing, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in("cat", dir.path()));
        land(&mut app);
        let Mode::Prompting(p) = &app.state.mode else {
            panic!("spyc offers to run tabs without jars");
        };
        assert!(matches!(p.kind, PromptKind::JarlessFallback));
        assert!(
            p.prefix.contains("deprecated") && p.prefix.contains("3.1"),
            "{}",
            p.prefix
        );
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::empty()))
            .unwrap();
    });
}

/// Declined, a tab with no usable jar stays `[not started]`, its program
/// never run, and spyc doesn't ask again this session.
#[test]
fn with_no_usable_jar_declined_tabs_stay_not_started_and_it_asks_once() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let missing = dir.path().join("missing").join("spyc-jar");
        let mut app = jar_app(dir.path(), missing, crate::pane::jar::place::HOLD);
        let ran = dir.path().join("ran");
        assert!(app.open_pane_tab_in(&noting_pid(&ran), dir.path()));
        land(&mut app);
        assert!(offering(&app), "spyc offers to run tabs without jars");
        app.handle_key(key('x')).unwrap();
        assert!(offering(&app), "a stray key doesn't answer");
        app.handle_key(key('n')).unwrap();
        assert!(!offering(&app));
        assert!(
            app.flash_text().is_some_and(|f| f.contains("jars = false")),
            "{:?}",
            app.flash_text()
        );
        eventually("the tab ended", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            tabs(&mut app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest)
                .ends_with("[not started]")
        });

        assert!(app.open_pane_tab_in(&noting_pid(&ran), dir.path()));
        land(&mut app);
        assert!(!offering(&app), "asked once a session");
        assert!(!ran.exists(), "no program ran");
    });
}

/// A tab with no usable jar while another prompt is open waits for it to
/// close: the offer comes once nothing else is asked, never over it.
#[test]
fn with_no_usable_jar_the_offer_waits_for_an_open_prompt() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let missing = dir.path().join("missing").join("spyc-jar");
        let mut app = jar_app(dir.path(), missing, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in("cat", dir.path()));
        app.state.mode = Mode::Prompting(Prompt::shell(PromptKind::Command, ":"));
        land(&mut app);
        assert!(!offering(&app), "the open prompt keeps its keys");
        app.state.mode = Mode::Normal;
        assert!(app.offer_jarless(), "the loop's next pass offers");
        assert!(offering(&app));
    });
}

/// What the jar at `socket` says `key` is.
pub(super) fn jar_says(socket: &Path, key: &str) -> Option<String> {
    spyc_jar::client::describe(socket)
        .ok()?
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// #1781, #1793: a tab's start stays marked until a save lists its jar, so
/// no look takes the jar for one no spyc owns while this spyc runs, though it
/// stops before it saves; the save that lists the jar takes the mark. Each
/// save is the loop's own, so a take-back the loop doesn't save leaves its
/// mark.
#[test]
fn a_tabs_start_mark_stays_until_a_save_lists_its_jar() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        live_tab(&mut app, dir.path());
        let names = || -> Vec<String> {
            std::fs::read_dir(dir.path().join("tokens"))
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        };
        let kept = names();
        assert!(
            kept.iter().any(|n| !n.starts_with('.')),
            "premise: its token is kept there: {kept:?}"
        );
        assert!(
            kept.iter().any(|n| n.ends_with(".starting")),
            "the start's mark went before a save listed its jar: {kept:?}"
        );
        // Another start's mark, of a jar no session here lists.
        let other = dir.path().join("tokens").join(".0123456789abcdef.starting");
        std::fs::write(&other, b"{}").unwrap();
        saved_by_the_loop(&mut app);
        assert!(
            other.exists(),
            "a save took a mark of a jar it doesn't list"
        );
        let saved = names();
        assert_eq!(
            saved.iter().filter(|n| n.ends_with(".starting")).count(),
            1,
            "the save that lists its jar left the start's mark: {saved:?}"
        );
        // Taken back once its lease lapsed, it is marked again until the
        // next save lists it.
        lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "premise: the tab is taken back");
        land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "premise: taken back");
        let retaken = names();
        assert_eq!(
            retaken.iter().filter(|n| n.ends_with(".starting")).count(),
            2,
            "a take-back left the jar unmarked before a save listed it: {retaken:?}"
        );
        saved_by_the_loop(&mut app);
        let resaved = names();
        assert_eq!(
            resaved.iter().filter(|n| n.ends_with(".starting")).count(),
            1,
            "the save that lists the jar taken back left its mark: {resaved:?}"
        );
    });
}

/// The loop's own autosave: the change seen, then its debounce run out, on
/// instants from the start of the app rather than the clock.
fn saved_by_the_loop(app: &mut App) {
    let mut ctx = RunCtx::for_test();
    let at = app.view.started_at;
    app.settle_autosave(at, &mut ctx);
    app.settle_autosave(at + Duration::from_secs(3), &mut ctx);
    app.finish_autosave();
}

/// A tab's jar knows what it is, whose tab, in which project, so a spyc that
/// finds it with no session describing it can say. A rename reaches the jar
/// too.
#[test]
fn a_tabs_jar_knows_what_it_holds_and_hears_a_rename() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        live_tab(&mut app, dir.path());
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let id = tabs(&mut app).active_info().id.clone();
        let project = app.state.active_project().label();
        let home = app.state.active_project().anchor().display().to_string();
        app.settle_jar_info();
        // The jar takes the keys one at a time, and the last one told is
        // `project_home`: once it's there, the rest are.
        eventually("the jar knows its tab", || {
            jar_says(&socket, "project_home").as_deref() == Some(home.as_str())
        });
        assert_eq!(jar_says(&socket, "pane_id").as_deref(), Some(id.as_str()));
        assert_eq!(jar_says(&socket, "is").as_deref(), Some("pane"));
        assert_eq!(jar_says(&socket, "agent").as_deref(), Some("other"));
        assert_eq!(
            jar_says(&socket, "project").as_deref(),
            Some(project.as_str())
        );

        tabs(&mut app).active_info_mut().label = "renamed".into();
        app.settle_jar_info();
        eventually("the jar hears the rename", || {
            jar_says(&socket, "label").as_deref() == Some("renamed")
        });
        end(&mut app);
    });
}

/// A session saved while a tab's jar starts records no jar for it. The jar
/// landing changes what a save records, so the session is saved again with
/// it: otherwise, under load, a session never named the tab's jar.
#[test]
fn a_tabs_jar_landing_makes_the_session_save_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(
            dir.path(),
            gated_jar(dir.path()),
            crate::pane::jar::place::HOLD,
        );
        assert!(app.open_pane_tab_in("cat", dir.path()));
        eventually("the jar began", || dir.path().join("began").exists());
        let starting = app.session_fingerprint();
        std::fs::write(dir.path().join("go"), "").unwrap();
        land(&mut app);
        assert!(tabs(&mut app).active().jar_socket().is_some());
        assert_ne!(
            app.session_fingerprint(),
            starting,
            "a save made while the jar started is never made again"
        );
        end(&mut app);
    });
}

/// A tab demoted to a task keeps its jar and its program, which goes on
/// printing into the task, and the jar hears it holds a task; brought back as
/// a tab, a pane again.
#[test]
fn a_demoted_tab_keeps_its_jar_and_the_jar_hears_it_holds_a_task() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = live_tab(&mut app, dir.path());
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        app.settle_jar_info();
        eventually("the jar holds a pane", || {
            jar_says(&socket, "is").as_deref() == Some("pane")
        });

        app.demote_pane_to_task();
        app.settle_jar_info();
        eventually("the jar holds a task", || {
            jar_says(&socket, "is").as_deref() == Some("task")
        });
        let task = &mut app.runtime.background_tasks.tasks[0];
        assert_eq!(task.host.jar_socket(), Some(socket.as_path()));
        assert_eq!(task.host.process_id(), u32::try_from(program).ok());
        task.host.write_all(b"in the task\r").unwrap();
        eventually("the task's program printed", || {
            app.drain_background_tasks();
            String::from_utf8_lossy(&app.runtime.background_tasks.tasks[0].buffer)
                .contains("in the task")
        });

        app.promote_task_to_pane(None);
        app.settle_jar_info();
        eventually("the jar holds a pane again", || {
            jar_says(&socket, "is").as_deref() == Some("pane")
        });
        end(&mut app);
    });
}

/// A restored tab whose jar still runs is never started a second time,
/// whatever `[pane] jars` says now. With jars off (`[pane] jars = false`, or
/// a build that doesn't honour the setting) `launch_tab_pane` doesn't start
/// the saved command on a PTY of spyc's while the jar's program runs on
/// (#1344).
#[test]
fn review_c_a_restored_tab_whose_jar_runs_is_not_started_again_with_jars_off() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let pid = dir.path().join("pid");
        let program = noting_pid(&pid);
        assert!(app.open_pane_tab_in(&program, dir.path()));
        land(&mut app);
        eventually("its program noted its pid", || {
            std::fs::read_to_string(&pid).is_ok_and(|p| p.ends_with('\n'))
        });
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let id = tabs(&mut app).active_info().id.clone();
        // As a crash of spyc leaves it: the jar and its program run on.
        let first = app.runtime.project_mut().pane_tabs.take().unwrap();
        first.active().host.sever_jar();
        drop(first);
        assert_eq!(
            crate::pane::jar::place::socket_state(&socket),
            crate::pane::jar::place::SocketState::Live
        );
        // The restoring spyc runs with jars off.
        app.state.active_project_mut().config.pane.jars = false;
        let saved = crate::state::sessions::SavedTab {
            command: program.clone(),
            label: program.clone(),
            cwd: dir.path().to_path_buf(),
            agent_kind: crate::state::sessions::AgentKind::Other,
            agent_session_id: None,
            agent_session_name: None,
            codex_home: None,
            codex_home_unresolved: false,
            claude_home: None,
            claim_owner: String::new(),
            pane_id: id,
            agent_hint: None,
            unopened: false,
            jar_socket: Some(socket),
            live: None,
            jar_process: None,
            jar_program: None,
            program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
            copy_of: None,
            built_by_spyc: false,
            remote: None,
            vim: None,
        };
        app.spawn_pane_tab(
            &program,
            dir.path(),
            super::super::pane_tabs::TabSlot::Append,
            None,
            Some(&saved),
            None,
        );
        // Until the tab has started its program again, or been left to its jar.
        eventually(
            "the restored tab started its program or was left to its jar",
            || {
                app.drain_pane_output();
                std::fs::read_to_string(&pid).is_ok_and(|p| p.lines().count() > 1)
                    || tabs(&mut app).active().detached()
            },
        );
        let started = std::fs::read_to_string(&pid).unwrap();
        if let Some(tabs) = app.runtime.project_mut().pane_tabs.as_mut() {
            tabs.active_mut().shutdown_reporting(END, || {});
        }
        assert_eq!(
            started.lines().count(),
            1,
            "its program ran twice: {started}"
        );
    });
}

/// #2537: a tab whose jar is slow to be ready (held before it listens, as one
/// waiting for its lock is) says that it waits for its jar. The helper that
/// starts the program isn't blamed: nothing has asked it to run yet.
#[test]
fn a_tab_whose_jar_is_slow_to_be_ready_says_it_waits_for_the_jar() {
    let dir = short_dir();
    let fifo = dir.path().join("lock-taken");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .fork_status()
            .unwrap()
            .success()
    );
    let held = script(
        dir.path(),
        "held-jar",
        &format!(
            "SPYC_JAR_PAUSE=lock-taken SPYC_JAR_PAUSE_DIR='{}' exec '{}' \"$@\"\n",
            dir.path().display(),
            built_jar().display()
        ),
    );
    let mut app = jar_app(dir.path(), held, crate::pane::jar::place::HOLD);
    let pid = dir.path().join("pid");
    assert!(app.open_pane_tab_in(&noting_pid(&pid), dir.path()));
    // No writer opens it until the jar reads it.
    let mut holding = None;
    eventually("the jar to stop before it listens", || {
        holding = spyc_jar::pause::Gate::open_now(&fifo).ok();
        holding.is_some()
    });
    shows(&mut app, "hasn't started");
    let shown = screen(&mut app).replace('\n', "");
    assert!(
        shown.contains("its jar isn't ready") && !shown.contains("pty-child"),
        "the notice blames what hasn't been asked to run: {shown}"
    );
    let _copy = HeldElsewhere::hold(&fifo);
    drop(holding);
    land(&mut app);
    assert_started_once(&mut app, dir.path(), &pid);
}

/// #1473: a tab whose program is slow to start (its jar held at the
/// program's spawn, a debug build's pause point) says so on its screen once
/// it has waited a while, and keeps waiting: once the program starts, the
/// tab lands with it running, once.
#[test]
fn a_tab_whose_program_is_slow_to_start_says_so_and_keeps_waiting() {
    let dir = short_dir();
    let fifo = dir.path().join("program-spawn");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .fork_status()
            .unwrap()
            .success()
    );
    let held = script(
        dir.path(),
        "held-jar",
        &format!(
            "SPYC_JAR_PAUSE=program-spawn SPYC_JAR_PAUSE_DIR='{}' exec '{}' \"$@\"\n",
            dir.path().display(),
            built_jar().display()
        ),
    );
    let mut app = jar_app(dir.path(), held, crate::pane::jar::place::HOLD);
    let pid = dir.path().join("pid");
    assert!(app.open_pane_tab_in(&noting_pid(&pid), dir.path()));
    let (tx, rx) = std::sync::mpsc::channel();
    let opening = fifo.clone();
    std::thread::spawn(move || {
        let _ = tx.send(spyc_jar::pause::Gate::open(&opening));
    });
    spyc_jar::patience::install_hang_sampler();
    let holding = rx
        .recv_timeout(crate::patience::HANG_GUARD)
        .expect("hang guard, not a verdict: the jar never stopped at its program's spawn");
    shows(&mut app, "hasn't started");
    let shown = screen(&mut app).replace('\n', "");
    assert!(
        shown.contains("pty-child") && !shown.contains("its jar isn't ready"),
        "the notice blames the jar, which is ready, not the helper it waits for: {shown}"
    );
    assert!(tabs(&mut app).active().starting(), "the tab still waits");
    let _copy = HeldElsewhere::hold(&fifo);
    drop(holding);
    land(&mut app);
    assert_started_once(&mut app, dir.path(), &pid);
}
