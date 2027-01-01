//! A program still being taken back as its tab closes is ended in its own jar
//! (`jar::LeftJar`): only that tab's, in the jar its record names, never one
//! another spyc owns or an open tab has.

use super::super::super::pane_tabs::TabSlot;
use super::*;
use crate::pane::jar::LeftJar;
use crate::test_programs::cleans_up_when_asked;

/// The jar `saved` names, as a start of its tab leaves it.
fn left(app: &App, saved: &crate::state::sessions::SavedTab) -> LeftJar {
    let socket = saved.jar_socket.clone().unwrap();
    let tokens = &app.runtime.jar_place.as_ref().unwrap().tokens;
    LeftJar::new(socket, saved.jar_process, None, tokens.clone())
}

/// `left`'s end is asked for, and says whether its program `ended`.
fn ends(left: &LeftJar, ended: bool) {
    assert_eq!(left.end_its_program(END, || None).unwrap(), ended);
}

/// A tab whose spyc crashed: its program, and its save, the jar's process in
/// it.
fn crashed(app: &mut App, dir: &Path) -> (i32, crate::state::sessions::SavedTab) {
    crashed_running(app, dir, &marking(dir))
}

/// [`crashed`], its tab running `program`, which adds its pid to `dir/pid`.
fn crashed_running(
    app: &mut App,
    dir: &Path,
    program: &str,
) -> (i32, crate::state::sessions::SavedTab) {
    let (program, socket) = tab_noting_its_pid(app, dir, program);
    let mut saved = saved_tab(app, dir, &socket);
    let jar = jar_says(&socket, "pid").unwrap().parse().unwrap();
    saved.jar_process = crate::pane::jar::process_of(jar);
    assert!(saved.jar_process.is_some(), "premise: the jar's process");
    crash_away(app, &socket);
    (program, saved)
}

fn restore(app: &mut App, dir: &Path, saved: &crate::state::sessions::SavedTab) {
    assert!(app.spawn_pane_tab(
        &saved.command,
        dir,
        TabSlot::Append,
        None,
        Some(saved),
        None
    ));
}

fn jar_of(saved: &crate::state::sessions::SavedTab) -> rustix::process::Pid {
    let pid = i32::try_from(saved.jar_process.unwrap().pid).unwrap();
    rustix::process::Pid::from_raw(pid).unwrap()
}

fn close(app: &mut App) {
    app.close_active_tab();
    if matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::ClosePane)) {
        app.handle_key(key('y')).unwrap();
    }
}

#[test]
fn a_left_jars_program_is_ended_in_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, saved) = crashed(&mut app, dir.path());
        ends(&left(&app, &saved), true);
        assert!(!alive(program), "its program runs on");
    });
}

/// The record names another process than the jar at that socket now.
#[test]
fn a_jar_that_is_another_process_than_the_record_names_is_left_alone() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, saved) = crashed(&mut app, dir.path());
        // One that runs, and one that has gone, whose pid this jar has since.
        let runs = crate::pane::jar::process_of(std::process::id()).unwrap();
        let jar = saved.jar_process.unwrap();
        let gone = crate::state::sessions::JarProcess {
            started: jar.started + 1_000_000,
            exact: crate::proc_group::Exact::default(),
            ..jar
        };
        for (process, ended) in [(runs, false), (gone, true)] {
            let mut left = left(&app, &saved);
            left.process = Some(process);
            ends(&left, ended);
            assert!(alive(program), "another tab's program was ended");
        }
        ends(&left(&app, &saved), true);
    });
}

#[test]
fn a_left_jar_another_spyc_owns_is_left_alone() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, saved) = crashed(&mut app, dir.path());
        let left = left(&app, &saved);
        let other = OtherSpyc::owning(&left.socket, &token_of(&app, &left.socket));
        ends(&left, false);
        assert!(alive(program), "another spyc's program was ended");
        drop(other);
        ends(&left, true);
    });
}

/// The tab closes while its jar, stopped, holds the take-back up: once the
/// jar runs again the program ends, with no tab to say so.
#[test]
fn a_tab_closed_while_its_jar_is_silent_ends_its_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, saved) = crashed(&mut app, dir.path());
        let jar = jar_of(&saved);
        stop(jar);
        restore(&mut app, dir.path(), &saved);
        assert!(tabs(&mut app).active().starting(), "premise: it waits");
        close(&mut app);
        assert!(
            app.runtime.project().pane_tabs.is_none(),
            "premise: the tab closed"
        );
        rustix::process::kill_process(jar, rustix::process::Signal::CONT).unwrap();
        land(&mut app);
        assert!(
            app.closes().wait().is_empty(),
            "its program wasn't seen to end"
        );
        assert!(!alive(program), "its program runs on");
        assert_eq!(starts(dir.path()), vec![program], "it started again");
    });
}

/// A start whose tab is gone, for a jar an open tab has since, as a restart
/// in its place does: that tab keeps the program, which ends once no tab has
/// the jar.
#[test]
fn a_start_no_tab_wants_leaves_a_jar_an_open_tab_has() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, saved) = crashed(&mut app, dir.path());
        restore(&mut app, dir.path(), &saved);
        land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "premise: taken back");
        let unwanted = |app: &App| {
            let left = Some(("tab x".to_string(), left(app, &saved)));
            app.end_unwanted_start(Err(anyhow::anyhow!("the tab closed")), left);
            assert!(app.closes().wait().is_empty(), "named as not seen to end");
        };
        unwanted(&app);
        assert!(alive(program), "the open tab's program was ended");
        crash_away(&mut app, saved.jar_socket.as_ref().unwrap());
        unwanted(&app);
        assert!(!alive(program), "its program runs on");
    });
}

/// A tab closed as its jar's lease ends, that jar answering nothing: a quit
/// names it and its jar, as its program may run on.
#[test]
fn a_tab_closed_as_its_lease_ends_whose_jar_is_silent_is_named() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, socket) = marked_tab(&mut app, dir.path());
        let jar = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let jar = rustix::process::Pid::from_raw(jar).unwrap();
        stop(jar);
        tabs(&mut app).active().host.lapse_jar();
        close(&mut app);
        let unseen = app.closes().wait();
        rustix::process::kill_process(jar, rustix::process::Signal::CONT).unwrap();
        let [named] = &unseen[..] else {
            panic!("named otherwise than once: {unseen:?}");
        };
        for part in [program.to_string(), socket.display().to_string()] {
            assert!(named.what.contains(&part), "{part} isn't named: {named:?}");
        }
        super::survivors::end_it(program);
    });
}

/// A tab whose start failed once its program ran: a stand-in that names the
/// program and, by its start, the jar, told to end and not gone yet. The tab
/// before it had no jar there: a first start, or one of a tab left ended (#2788).
fn failed_once_it_ran(app: &mut App, dir: &Path) -> i32 {
    let (first, socket, jar) = hup_tab(app, dir);
    let process = |pid: i32| crate::pane::jar::process_of(pid.unsigned_abs());
    let left = crate::pane::earlier::LeftToEnd {
        jar: process(jar.as_raw_nonzero().get()),
        program: process(first),
    };
    assert!(left.jar.is_some(), "premise: the jar's process");
    let program = left.program.expect("premise: the program runs");
    crash_away(app, &socket);
    let size = (24, 80);
    let why = crate::pane::jar::ended("its start failed", crate::pane::jar::Lost::Unstarted, size);
    let mut pane = crate::pane::Pane::standing_in(why, false, size, app.make_pane_wake()).unwrap();
    pane.host.forget.leaves(left, socket);
    pane.host.forget.forget().unwrap();
    pane.host.set_told_to_end(true);
    pane.host.keep_looking_for(program);
    let info = crate::pane::tabs::TabInfo::new(hup_ignoring(dir), dir);
    let entry = crate::pane::tabs::TabEntry::new(pane, info);
    app.put_in_slot(entry, TabSlot::Append);
    first
}

/// `^a R` ends that program in its jar and starts the tab, as it does for any
/// tab whose jar still holds one, and never gives a `kill` for it.
#[test]
fn a_restart_after_a_start_that_failed_ends_what_it_left_in_its_jar() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let first = failed_once_it_ran(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        super::survivors::starts_one_copy(&mut app, dir.path(), first);
        assert!(!runs(first), "started beside it");
    });
}

/// A bash whose history gets a line at its first prompt, and which then runs
/// `runs`, noted in `dir/ready`.
fn bash_at_its_prompt(dir: &Path, runs: &str) -> String {
    let rc = dir.join("rc");
    let [history, pid, ready] = ["history", "pid", "ready"].map(|f| dir.join(f));
    let text = format!(
        "HISTFILE={}\necho $$ >> {}\n\
         PROMPT_COMMAND='PROMPT_COMMAND=; history -s kept-line; echo $$ > {}; {runs}'\n",
        history.display(),
        pid.display(),
        ready.display()
    );
    std::fs::write(&rc, text).unwrap();
    format!("bash --noprofile --rcfile {}", rc.display())
}

/// What the start of a tab running `command` leaves to end, its tab closed
/// and its jar stopped until that start has given up.
fn left_by_a_closed_tab(app: &mut App, dir: &Path, command: &str) -> (i32, LeftJar) {
    let (program, saved) = crashed_running(app, dir, command);
    eventually("bash's prompt", || dir.join("ready").exists());
    let jar = jar_of(&saved);
    stop(jar);
    restore(app, dir, &saved);
    assert!(tabs(app).active().starting(), "premise: it waits");
    close(app);
    app.runtime.pane_starts.wait_for_one();
    rustix::process::kill_process(jar, rustix::process::Signal::CONT).unwrap();
    let start = app.runtime.pane_starts.drain().pop().expect("it landed");
    assert!(start.pane.is_err(), "premise: the start gave up");
    (program, start.left.expect("a jar it was to take back").1)
}

/// How long a loaded machine's bash has to end once asked.
const WHILE_LOADED: Duration = Duration::from_secs(20);

/// #2650: a shell whose tab closes, or whose spyc quits, while it is still
/// being taken back, as by a `spyc shutdown` just after a `^d`.
#[test]
fn a_shell_still_being_taken_back_as_its_tab_closes_keeps_its_history() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let bash = bash_at_its_prompt(dir.path(), "");
        let (shell, left) = left_by_a_closed_tab(&mut app, dir.path(), &bash);
        assert!(left.end_its_program(WHILE_LOADED, || None).unwrap());
        assert!(!alive(shell), "the shell runs on");
        let history = std::fs::read_to_string(dir.path().join("history")).unwrap_or_default();
        assert!(history.contains("kept-line"), "it was lost: {history:?}");
    });
}

/// The program in front of such a shell ends with it, though it ignores a
/// hangup.
#[test]
fn what_ignores_a_hangup_in_front_of_a_shell_still_being_taken_back_ends() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let front = dir.path().join("front");
        let runs = format!(
            "sh -c \"trap \\\"\\\" HUP; echo \\$\\$ > {}; exec tail -f /dev/null\"",
            front.display()
        );
        let bash = bash_at_its_prompt(dir.path(), &runs);
        let (shell, left) = left_by_a_closed_tab(&mut app, dir.path(), &bash);
        let mut in_front = None;
        eventually("the program in front to run", || {
            let pid = std::fs::read_to_string(&front).unwrap_or_default();
            in_front = pid.strip_suffix('\n').and_then(|pid| pid.parse().ok());
            in_front.is_some()
        });
        assert!(left.end_its_program(END, || None).unwrap());
        assert!(!alive(shell), "the shell runs on");
        let in_front: i32 = in_front.expect("the wait saw it");
        eventually("the program in front to end", || !alive(in_front));
    });
}

/// What the line of several such a tab runs has in front is asked to end
/// (#2843), and the shell doesn't go on to the next command.
#[test]
fn what_a_line_runs_as_its_tab_closes_while_taken_back_is_asked_to_end() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let [asked, ready, pid, next] =
            ["asked", "ready", "pid", "next"].map(|f| dir.path().join(f).display().to_string());
        let (clean, start) = (format!("echo yes >{asked}"), format!("echo $$ >{ready}"));
        let server = cleans_up_when_asked("TERM", &clean, &start, dir.path());
        // As an interactive shell: a group for each command, and no end at a `TERM`.
        let line = format!("echo $$ >>{pid}; set -m; trap : TERM; sh -c '{server}'; echo >{next}");
        let (shell, left) = left_by_a_closed_tab(&mut app, dir.path(), &line);
        assert!(
            left.end_its_program(Duration::from_secs(5), || None)
                .unwrap()
        );
        assert!(!alive(shell), "the shell runs on");
        assert!(dir.path().join("asked").exists(), "it was only killed");
        assert!(!dir.path().join("next").exists(), "the shell went on");
    });
}

/// A program that notes its pid in `dir/pid`, and in `dir/asked` that it cleaned up.
fn cleans_up(dir: &Path) -> String {
    let [asked, pid] = ["asked", "pid"].map(|f| dir.join(f).display().to_string());
    let clean = format!("echo yes >{asked}");
    let start = format!("echo $$ >>{pid}; echo >{}", dir.join("ready").display());
    let body = cleans_up_when_asked("TERM", &clean, &start, dir);
    let path = super::super::jar_start::script(dir, "server", &body);
    path.display().to_string()
}

/// Stop `app`'s program, `pid`, as `^z` does.
fn suspend(app: &mut App, pid: i32) {
    tabs(app).active().host.suspend(false).unwrap();
    let pid = rustix::process::Pid::from_raw(pid).unwrap();
    eventually("the program to stop", || stopped(pid));
}

/// #2865: one that `^z` stopped, its spyc gone since, is woken to clean up. Only its
/// jar knows that it is stopped.
#[test]
fn a_left_jars_stopped_program_cleans_up() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let run = cleans_up(dir.path());
        let (program, socket) = tab_noting_its_pid(&mut app, dir.path(), &run);
        let mut saved = saved_tab(&mut app, dir.path(), &socket);
        saved.jar_process =
            crate::pane::jar::process_of(jar_says(&socket, "pid").unwrap().parse().unwrap());
        suspend(&mut app, program);
        crash_away(&mut app, &socket);
        assert!(
            left(&app, &saved)
                .end_its_program(WHILE_LOADED, || None)
                .unwrap()
        );
        assert!(!alive(program), "its program runs on");
        assert!(dir.path().join("asked").exists(), "it was only killed");
    });
}

/// So is one just taken back, its tab closed before its jar's word that it is stopped
/// was looked at.
#[test]
fn a_stopped_program_just_taken_back_cleans_up_as_its_tab_closes() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let run = cleans_up(dir.path());
        let (program, socket) = tab_noting_its_pid(&mut app, dir.path(), &run);
        let saved = saved_tab(&mut app, dir.path(), &socket);
        suspend(&mut app, program);
        crash_away(&mut app, &socket);
        restore(&mut app, dir.path(), &saved);
        super::super::jar_start::land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "premise: taken back");
        tabs(&mut app).active_mut().host.end_grace = Some(WHILE_LOADED);
        app.close_active_tab_now();
        assert!(app.closes().wait().is_empty(), "its end wasn't seen");
        assert!(!alive(program), "its program runs on");
        assert!(dir.path().join("asked").exists(), "it was only killed");
    });
}
