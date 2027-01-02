//! #1937: `^a R` on a tab whose program ended starts it again, as it always
//! has, and names what that program left running, tied to it by the jar its
//! environment names.

use super::*;
use std::io::Write as _;

/// The input of the first start's job and of the second's, held open, and what
/// lets each start exit. One input each: on macOS a FIFO's last close can wake
/// one of two readers only.
type Inputs = [std::fs::File; 3];

/// Opens a tab whose program starts a job in a group of its own, then exits 3
/// once the tab knows which program it is: a tab never knows one that ended
/// before that was read. `runs` is the job, until its input ends. The job's
/// pid, once the tab reads `exited 3`.
fn exited_leaving(app: &mut App, dir: &Path, runs: &str) -> (i32, Inputs) {
    let mut inputs = ["in1", "in2", "go"].map(|name| {
        fifo(&dir.join(name));
        (std::fs::OpenOptions::new().read(true).write(true))
            .open(dir.join(name))
            .expect("a FIFO")
    });
    // The number first: macOS often ends a job whose own redirection runs a
    // command as its shell exits.
    let body = format!(
        "set -m\necho $$ >> {at}/pid\nn=$(($(wc -l < {at}/pid)))\n{runs} < {at}/in$n > /dev/null 2>&1 &\necho $! >> {at}/left\nread go < {at}/go\nexit 3\n",
        at = dir.display()
    );
    let program = crate::app::harness_tests::jar_start::script(dir, "leaves", &body);
    assert!(app.open_pane_tab_in(&program.display().to_string(), dir));
    land(app);
    assert!(
        tabs(app).active().host.jar_facts().program().is_some(),
        "premise: the tab knows its program, which waits to exit"
    );
    // A line for each start, the second's kept for it.
    inputs[2].write_all(b"\n\n").expect("the starts let go");
    eventually("the tab to read exited 3", || {
        app.drain_pane_output();
        tabs(app).mark_exited();
        tabs(app).active_info().end_words().as_deref() == Some("exited 3")
    });
    let left = jobs(dir)[0];
    assert!(alive(left), "premise: the job outlives its program");
    (left, inputs)
}

/// The pid of each job `dir/left` names, in order.
fn jobs(dir: &Path) -> Vec<i32> {
    let text = std::fs::read_to_string(dir.join("left")).unwrap_or_default();
    text.lines().filter_map(|l| l.trim().parse().ok()).collect()
}

/// Whether `pid` is `runs`, past the shell that starts it.
fn runs_as(pid: i32, runs: &str) -> bool {
    (crate::proc_group::argv_of(pid.unsigned_abs())).is_some_and(|argv| argv.join(" ") == runs)
}

/// `^a R`: no question, and what the flash says once the program has started
/// again and `done` holds of it.
fn restarts(app: &mut App, dir: &Path, done: impl Fn(&str) -> bool) -> String {
    app.state.flash = None;
    app.restart_active_tab();
    assert!(!restart_asked(app), "^a R asked");
    eventually(
        "the program to start again, and what the flash says",
        || {
            app.apply_pane_starts();
            starts(dir).len() == 2
                && jobs(dir).len() == 2
                && done(app.flash_text().unwrap_or_default())
        },
    );
    app.flash_text().unwrap_or_default().to_owned()
}

/// The jobs, each `runs`, end with their input; the tab with it. A job is named
/// before its shell has opened that input, which waits for ever once nothing
/// writes to it: so each is first seen to run as itself, its input open.
fn over(app: &mut App, dir: &Path, inputs: Inputs, runs: &str) {
    eventually("both jobs to run as themselves", || {
        jobs(dir).len() == 2 && jobs(dir).iter().all(|pid| runs_as(*pid, runs))
    });
    drop(inputs);
    eventually("both jobs to end", || {
        jobs(dir).len() == 2 && jobs(dir).iter().all(|pid| !alive(*pid))
    });
    end(app);
}

#[test]
fn a_restart_names_what_its_ended_program_left_running() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let words = crate::pane::jar::test_dir::waits_for_its_input().join(" ");
        let (left, inputs) = exited_leaving(&mut app, dir.path(), &words);
        eventually("the job to run as itself", || runs_as(left, &words));
        let said = restarts(&mut app, dir.path(), |said| said.contains("left running"));
        assert!(said.contains("pane: restarted"), "{said}");
        assert!(
            said.contains(&format!("pid {left}: ")),
            "the restart doesn't name pid {left}: {said}"
        );
        let again = jobs(dir.path());
        assert!(
            !again[1..].iter().any(|pid| said.contains(&pid.to_string())),
            "the new program's own job is named: {said}; {again:?}"
        );
        assert!(alive(left), "the restart ended it");
        over(&mut app, dir.path(), inputs, &words);
    });
}

/// macOS hides the environment of its own programs, so nothing ties one of
/// them to the program that ended: it is said by no pid.
#[cfg(target_os = "macos")]
#[test]
fn a_restart_names_nothing_it_cant_tie_to_its_ended_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (left, inputs) = exited_leaving(&mut app, dir.path(), "cat");
        let said = restarts(&mut app, dir.path(), |said| said.contains("restarted"));
        eventually("the look at what was left to land", || {
            app.apply_pane_starts();
            app.runtime.left_running.awaited() == 0
        });
        let after = app.flash_text().unwrap_or_default().to_owned();
        assert_eq!(after, said, "something was said of pid {left}");
        over(&mut app, dir.path(), inputs, "cat");
    });
}
