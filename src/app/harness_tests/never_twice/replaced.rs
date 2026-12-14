//! A path that replaces a starting tab gives it a new id, and a landing
//! from the start it replaced finds nothing (#1792). A start's landing finds
//! its tab by id and lands only on the start that launched it: each guards
//! the other. Each test takes one such path while an earlier start's landing
//! is outstanding (`^a R` again after a failed start, `^a R` while a failed
//! start's landing waits, the fallback to running tabs without a jar,
//! `:hooks on!`'s restart of a claude tab, and `spawn_agent_into_tab`), and
//! the landing then arrives, oldest first. It lands neither on the tab the
//! path made nor on that tab's start, nothing says `^a R` starts the tab
//! again while what the earlier start ran still runs, and no two copies of
//! the tab's program run at once, counted as processes. Then `^a R` once
//! more starts no copy beside what runs.

use super::*;
use crate::state::sessions::AgentKind;

/// What the earlier start leaves outstanding.
#[derive(Clone, Copy, Debug)]
enum Stale {
    /// Its jar welcomed spyc and runs the program: a pane lands.
    Ran,
    /// Its jar started the program, which ignores the hangup, and was
    /// killed before it answered: "ended before it answered" lands, the
    /// program running on.
    KilledUnanswered,
}

/// A `spyc-jar` that numbers its starts
/// ([`crate::test_programs::jar_numbering_its_starts`]): each waits for
/// `dir/go-N`, and an `orphan` start runs [`hup_ignoring`] and never
/// answers.
fn numbered_jar(dir: &Path) -> PathBuf {
    let path = dir.join("numbered-jar");
    let body = crate::test_programs::jar_numbering_its_starts(
        &dir.join("began"),
        &hup_ignoring(dir),
        &built_jar(),
    );
    crate::fork_lock::write_program(&path, body).unwrap();
    path
}

/// The pids of the starts [`numbered_jar`] has begun, in order.
fn begun(dir: &Path) -> Vec<i32> {
    std::fs::read_to_string(dir.join("began"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect()
}

/// Let start `n` go as `what` says, written whole before it is seen.
fn go(dir: &Path, n: usize, what: &str) {
    let part = dir.join(format!("go-{n}.part"));
    std::fs::write(&part, what).unwrap();
    std::fs::rename(&part, dir.join(format!("go-{n}"))).unwrap();
}

/// Start `n` of the active tab, in flight, left as `stale` says, its
/// landing kept for the next drain: the pid of the program it started.
fn leave_outstanding(app: &mut App, dir: &Path, n: usize, stale: Stale) -> i32 {
    eventually("the earlier start's jar to begin", || begun(dir).len() >= n);
    let before = starts(dir).len();
    go(
        dir,
        n,
        match stale {
            Stale::Ran => "run",
            Stale::KilledUnanswered => "orphan",
        },
    );
    eventually("the earlier start's program to start", || {
        starts(dir).len() > before
    });
    let program = starts(dir)[before];
    if matches!(stale, Stale::KilledUnanswered) {
        let jar = rustix::process::Pid::from_raw(begun(dir)[n - 1]).unwrap();
        rustix::process::kill_process(jar, rustix::process::Signal::KILL).unwrap();
    }
    let mut patience = crate::patience::Patience::new("the earlier start's landing");
    while !app.runtime.pane_starts.wait(Duration::from_millis(50)) {
        patience.tick(|| "nothing has landed".to_string());
    }
    assert!(
        tabs(app).active().starting(),
        "premise: the earlier start's landing is outstanding"
    );
    program
}

/// The pids of `all` that run.
fn running(all: &[i32]) -> Vec<i32> {
    all.iter().copied().filter(|p| runs(*p)).collect()
}

/// The most copies seen running at once: those started, and those running.
#[derive(Debug, Default)]
struct Most(Vec<i32>, Vec<i32>);

impl Most {
    fn note(&mut self, dir: &Path) {
        let all = starts(dir);
        let now = running(&all);
        if now.len() > self.1.len() {
            *self = Self(all, now);
        }
    }
}

/// What the active tab holds, and the flash.
fn said(app: &mut App) -> String {
    format!(
        "{} | flash: {}",
        held_text(app).replace('\n', ""),
        app.flash_text().unwrap_or_default()
    )
}

/// The active tab's identity before a path: its id and its claim owner,
/// which a new `TabInfo` makes afresh.
fn identity(app: &mut App) -> (String, String) {
    let info = tabs(app).active_info();
    (info.id.clone(), info.claim_owner.clone())
}

/// After `path` gave the active tab a new `TabInfo` (`before` its identity
/// till then), the earlier start's landing, outstanding, arrives, oldest
/// first, so before anything the path's own start has landed; then the tab
/// settles, and `^a R` is taken once more. The landing never lands on what
/// the path made, nothing says `^a R` starts the tab again while a copy
/// runs, and no two copies run at once.
fn arrives(
    app: &mut App,
    dir: &Path,
    path: &str,
    before: &(String, String),
    stale: Stale,
    program: i32,
) {
    let now = identity(app);
    assert_ne!(
        now.1,
        before.1,
        "premise: {path} made the tab anew: {}",
        said(app)
    );
    let made = format!(
        "starting={} id_reused={} said={}",
        tabs(app).active().starting(),
        now.0 == before.0,
        said(app)
    );
    let _jars = Ends(begun(dir));
    let mut most = Most::default();
    most.note(dir);
    app.apply_pane_starts();
    most.note(dir);
    let landed = |app: &mut App| {
        tabs(app).active().process_id() == u32::try_from(program).ok()
            || held_text(app).contains("ended before it answered")
    };
    let first = said(app);
    assert!(
        !landed(app),
        "{path}: the earlier start's landing ({stale:?}) landed on what the path made: {first}; \
         the path made {made}"
    );
    eventually(&format!("{path}: the tab to settle"), || {
        app.apply_pane_starts();
        app.drain_pane_output();
        most.note(dir);
        !tabs(app).active().starting()
    });
    let settled = said(app);
    let all = starts(dir);
    let _started = Ends(all.clone());
    let live = running(&all);
    let tab = tabs(app).active().process_id();
    assert!(
        !landed(app),
        "{path}: the earlier start's landing ({stale:?}) landed once the tab settled: {settled}"
    );
    assert!(
        live.is_empty() || tab.is_some() || !settled.contains("starts it again"),
        "{path}: the tab says ^a R starts it again while {live:?} run: {settled}"
    );
    assert!(
        tab.is_none_or(|p| live.iter().all(|l| u32::try_from(*l).ok() == Some(p))),
        "{path}: the tab runs {tab:?} while {live:?} run: {settled}"
    );
    // ^a R once more.
    app.state.flash = None;
    let ran_before = starts(dir).len();
    app.restart_active_tab();
    if restart_asked(app) {
        app.handle_key(key('y')).unwrap();
    }
    eventually(&format!("{path}: ^a R once more to settle"), || {
        app.apply_pane_starts();
        app.drain_pane_output();
        most.note(dir);
        !tabs(app).active().starting()
    });
    most.note(dir);
    let again = said(app);
    let all = starts(dir);
    let _again_started = Ends(all.clone());
    let _again_jars = Ends(begun(dir));
    let live_after = running(&all);
    assert!(
        most.1.len() <= 1,
        "{path}: two copies at once: started {:?}, running {:?}; the path made {made}; first: \
         {first}; settled: {settled}; ^a R again started {} (running {live_after:?}): {again}",
        most.0,
        most.1,
        all.len() - ran_before
    );
}

/// `^a R` again while a start is in flight, that start being `^a R`'s
/// after a start that failed for want of a usable jar (declined to run
/// without one). The earlier start's pane, landing late, finds nothing of
/// the tab `^a R` made, and nothing says `^a R` starts it again while that
/// pane's program runs.
#[test]
fn restarting_again_after_a_failed_start_lands_nothing_stale_on_the_new_start() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let missing = dir.path().join("missing").join("spyc-jar");
        let mut app = jar_app(dir.path(), missing, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&marking(dir.path()), dir.path()));
        land(&mut app);
        assert!(
            crate::app::harness_tests::jar_start::offering(&app),
            "premise: the first start failed for want of a usable jar"
        );
        app.handle_key(key('n')).unwrap();
        eventually("the failed start's tab to end", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            tabs(&mut app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest)
                .ends_with("[not started]")
        });
        app.runtime.jar_place.as_mut().unwrap().binary = numbered_jar(dir.path());
        app.state.flash = None;
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        assert!(
            tabs(&mut app).active().starting(),
            "premise: ^a R after the failed start starts it: {}",
            said(&mut app)
        );
        let program = leave_outstanding(&mut app, dir.path(), 1, Stale::Ran);
        let _ends = Ends(vec![program]);
        let before = identity(&mut app);
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        arrives(
            &mut app,
            dir.path(),
            "^a R again after a failed start",
            &before,
            Stale::Ran,
            program,
        );
    });
}

/// `^a R` on a starting tab whose jar was killed before it answered, the
/// program running on and that failure not yet landed. The failure, landing
/// late, is never shown on the tab `^a R` made, and no second copy starts
/// beside the program that outlived the jar.
#[test]
fn restarting_while_a_failed_starts_landing_waits_lands_nothing_on_the_new_start() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(
            dir.path(),
            numbered_jar(dir.path()),
            crate::pane::jar::place::HOLD,
        );
        assert!(app.open_pane_tab_in(&marking(dir.path()), dir.path()));
        let program = leave_outstanding(&mut app, dir.path(), 1, Stale::KilledUnanswered);
        let _ends = Ends(vec![program]);
        let before = identity(&mut app);
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        arrives(
            &mut app,
            dir.path(),
            "^a R while a failed start's landing is outstanding",
            &before,
            Stale::KilledUnanswered,
            program,
        );
    });
}

/// The fallback to running tabs without a jar (`start_without_jar` →
/// `restart_tab_now`), taken from the offer while the tab's start is in
/// flight. That start's pane, landing late, finds nothing of the tab the
/// fallback made, and no second copy runs beside its program.
#[test]
fn running_without_a_jar_beside_a_start_in_flight_lands_nothing_stale_on_the_tab() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(
            dir.path(),
            numbered_jar(dir.path()),
            crate::pane::jar::place::HOLD,
        );
        assert!(app.open_pane_tab_in(&marking(dir.path()), dir.path()));
        let program = leave_outstanding(&mut app, dir.path(), 1, Stale::Ran);
        let _ends = Ends(vec![program]);
        let before = identity(&mut app);
        let project = app.state.active;
        app.tab_has_no_usable_jar(
            project,
            before.0.clone(),
            (None, None),
            "no usable spyc-jar here",
        );
        assert!(
            crate::app::harness_tests::jar_start::offering(&app),
            "premise: spyc offers to run tabs without jars"
        );
        let fx = app.handle_key(key('y')).unwrap();
        assert!(matches!(fx.as_slice(), [Effect::RunTabsWithoutJars]));
        app.run_tabs_without_jars();
        arrives(
            &mut app,
            dir.path(),
            "the fallback to a start without a jar",
            &before,
            Stale::Ran,
            program,
        );
    });
}

/// `:hooks on!`'s restart of a claude tab (`restart_claude_tab` →
/// `spawn_agent_into_tab`) while its start is in flight, its jar killed
/// before it answered. The failure, landing late, is never shown on the tab
/// the restart made, and no second copy starts beside the program.
#[test]
fn a_hooks_restart_of_a_starting_claude_tab_lands_nothing_stale_on_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(
            dir.path(),
            numbered_jar(dir.path()),
            crate::pane::jar::place::HOLD,
        );
        let cmd = format!(
            "env sh -c 'echo $$ >> {}; exec cat' wrap",
            dir.path().join("pid").display()
        );
        assert!(app.open_pane_tab_as(&cmd, dir.path(), Some(AgentKind::Claude)));
        app.state.mode = Mode::Normal;
        let program = leave_outstanding(&mut app, dir.path(), 1, Stale::KilledUnanswered);
        let _ends = Ends(vec![program]);
        let before = identity(&mut app);
        app.state.flash = None;
        app.restart_claude_tab(&before.0);
        arrives(
            &mut app,
            dir.path(),
            ":hooks on!'s restart",
            &before,
            Stale::KilledUnanswered,
            program,
        );
    });
}

/// `spawn_agent_into_tab`, as `:hooks on!` reaches it once nothing refuses,
/// while the tab's start is in flight. That start's pane, landing late,
/// finds nothing of the tab it made, and the tab settles rather than wait
/// on a jar that is not its own.
#[test]
fn spawning_an_agent_into_a_starting_tab_lands_nothing_stale_on_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(
            dir.path(),
            numbered_jar(dir.path()),
            crate::pane::jar::place::HOLD,
        );
        assert!(app.open_pane_tab_in(&marking(dir.path()), dir.path()));
        let program = leave_outstanding(&mut app, dir.path(), 1, Stale::Ran);
        let _ends = Ends(vec![program]);
        let before = identity(&mut app);
        let idx = tabs(&mut app).active_index();
        assert!(
            !app.refuses_restart_beside_its_jar(idx),
            "premise: nothing refuses"
        );
        if app.held_jar_of(idx).is_none() {
            tabs(&mut app).tabs_mut()[idx].pane.end_for_restart();
        }
        let cmd = tabs(&mut app).active_info().command.clone();
        assert!(app.spawn_agent_into_tab(idx, &cmd, dir.path(), None));
        arrives(
            &mut app,
            dir.path(),
            "spawn_agent_into_tab",
            &before,
            Stale::Ran,
            program,
        );
    });
}
