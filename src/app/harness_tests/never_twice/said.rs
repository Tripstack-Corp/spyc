//! What a tab says once a start in its place has refused, or once a kill
//! has gone to its program (#1792, the last refuter's RL1, RL3 and RL4): a
//! kill line that leaves the tab unstartable says so and gives `^a x`;
//! nothing says the tab restarted or started when nothing did; and once a
//! kill has gone, nothing says its program still runs.

use super::*;

/// A restart of a live tab whose program ignores the hangup, its jar
/// stopped and then killed while the restart waits on it: nothing starts,
/// and the refusal's kill line says the kill ends what still runs but
/// doesn't make the tab startable, and gives `^a x`, since the start has
/// made the tab forget its program (option 1). Nothing in the flash or the
/// session's log says the tab restarted or started (the last refuter's RL1).
#[test]
fn a_kill_line_beside_a_lost_jar_says_it_leaves_the_tab_unstartable() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        // The first start's own note.
        app.state.events.take_pending();
        app.state.flash = None;
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        stop(jar);
        app.handle_key(key('y')).unwrap();
        eventually("the restart to wait on its jar", || {
            app.apply_pane_starts();
            held_text(&mut app).contains("Ending its program in its jar first")
        });
        killed(&socket, jar);
        let said = settled_shows(&mut app, dir.path());
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "premise: nothing started: {said}"
        );
        let flat: String = said.split_whitespace().collect();
        let kill_line = flat.contains(&format!("kill{first}"))
            && flat.contains("doesn'tmakethistabstartable")
            && flat.contains("can'tberestarted")
            && flat.contains("^ax");
        let noted_a_start = said.contains("pane: restarted") || said.contains("tab started:");
        assert!(
            kill_line && !noted_a_start,
            "the kill line says it doesn't make the tab startable, with ^a x ({kill_line}), \
             and nothing says the tab restarted or started (said so: {noted_a_start}): {said}"
        );
    });
}

/// `^a R` on a `[jar lost]` tab whose program, ignoring the hangup,
/// outlived its jar refuses before any start in its place, giving the kill
/// that ends what still runs, and the tab still names its program: once
/// that has ended, `^a R` starts the tab, one copy (#1582). Its kill line
/// says nothing of the tab staying unstartable, since it doesn't.
#[test]
fn a_lost_jars_tab_refused_before_any_start_starts_once_what_outlived_has_ended() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        killed(&socket, jar);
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
        // A jar killed can close its connection before it has gone.
        eventually("the jar to have gone", || !runs(jar.as_raw_nonzero().get()));
        assert!(runs(first), "premise: the program outlived its jar");
        app.state.flash = None;
        app.restart_active_tab();
        let refused = app.flash_text().unwrap_or_default().to_string();
        assert!(
            !restart_asked(&app) && refused.contains(&format!("kill {first}")),
            "premise: ^a R refuses before any start, giving the kill: {refused}"
        );
        assert!(
            !refused.contains("doesn't make this tab startable"),
            "a kill line said the tab stays unstartable, though it starts once that has ended: {refused}"
        );
        rustix::process::kill_process(
            rustix::process::Pid::from_raw(first).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
        eventually("the first copy to have gone", || !runs(first));
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        eventually("^a R to start the tab or refuse", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1
                || held_text(&mut app)
                    .replace('\n', "")
                    .contains("nothing was started")
        });
        let _started = Ends(starts(dir.path()));
        assert_eq!(
            starts(dir.path()).len(),
            2,
            "once what outlived its jar had ended, ^a R didn't start the tab: {} | {}",
            held_text(&mut app).replace('\n', ""),
            app.flash_text().unwrap_or_default()
        );
    });
}

/// A live jarred tab running [`marking`], saved as told to end (a restart's
/// kill went, its end unseen), its save naming its program: the program's
/// pid, the jar's socket and the save.
fn told_save(app: &mut App, dir: &Path) -> (i32, PathBuf, crate::state::sessions::SavedTab) {
    let (first, socket) = marked_tab(app, dir);
    let mut saved = saved_tab(app, dir, &socket);
    saved.jar_program = tabs(app).active().host.jar_facts().program();
    saved.program_state = crate::state::sessions::SavedProgramState::ToldToEnd;
    assert!(
        saved.jar_program.is_some(),
        "premise: the save names the program"
    );
    (first, socket, saved)
}

/// Restore `saved` as a new tab, then what it says once it has said why it
/// wasn't started, or started a copy past the first.
fn restored_says(app: &mut App, dir: &Path, saved: &crate::state::sessions::SavedTab) -> String {
    assert!(app.spawn_pane_tab(
        &saved.command,
        dir,
        crate::app::pane_tabs::TabSlot::Append,
        None,
        Some(saved),
        None,
    ));
    eventually("the restored tab to say what it did", || {
        app.drain_pane_output();
        app.apply_pane_starts();
        let shown = held_text(app).replace('\n', "");
        shown.contains("wasn't") || shown.contains("token") || starts(dir).len() > 1
    });
    held_text(app).replace('\n', "")
}

/// Whether `said`, read without whitespace, says a program still runs.
fn says_it_runs(said: &str) -> bool {
    said.split_whitespace()
        .collect::<String>()
        .contains("stillruns")
}

/// What `^a R` on the active tab asks or flashes, and what `:hooks on!`'s
/// restart, which asks nothing, flashes instead; the question is let go.
fn restart_says(app: &mut App) -> String {
    app.state.flash = None;
    app.restart_active_tab();
    let asked = match &app.state.mode {
        Mode::Prompting(p) if matches!(p.kind, PromptKind::RestartPane) => p.prefix.clone(),
        _ => String::new(),
    };
    app.state.mode = Mode::Normal;
    let flashed = app.flash_text().unwrap_or_default().to_string();
    app.state.flash = None;
    let idx = tabs(app).active_index();
    app.refuses_restart_beside_its_jar(idx);
    let hooks = app.flash_text().unwrap_or_default().to_string();
    format!("^a R: {asked}{flashed} | :hooks on!: {hooks}")
}

/// A tab saved as told to end whose jar still runs, restored by a spyc that
/// runs tabs without jars, is left to its jar, and never says its program
/// still runs, nor do `^a R` and `:hooks on!` on it: a kill went, its end
/// wasn't seen, and the jar is held (the never-twice rule; the last
/// refuter's RL3).
#[test]
fn a_told_tab_restored_with_jars_off_never_says_its_program_still_runs() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, saved) = told_save(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        crash_away(&mut app, &socket);
        app.state.active_project_mut().config.pane.jars = false;
        let said = restored_says(&mut app, dir.path(), &saved);
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "premise: nothing started: {said}"
        );
        let then = restart_says(&mut app);
        assert!(
            !says_it_runs(&said) && !says_it_runs(&then),
            "a tab whose kill went, its end unseen, said its program still runs: {said} || {then}"
        );
    });
}

/// The same tab restored with jars on by a spyc without its jar's token: it
/// is left to its jar, and never says its program still runs, nor do `^a R`
/// and `:hooks on!` on it (the last refuter's RL4).
#[test]
fn a_told_tab_restored_without_its_token_never_says_its_program_still_runs() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, saved) = told_save(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let token = token_of(&app, &socket);
        crash_away(&mut app, &socket);
        std::fs::remove_file(&token).unwrap();
        let said = restored_says(&mut app, dir.path(), &saved);
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "premise: nothing started: {said}"
        );
        assert!(
            said.contains("token"),
            "premise: it says it has no token: {said}"
        );
        let then = restart_says(&mut app);
        assert!(
            !says_it_runs(&said) && !says_it_runs(&then),
            "a tab whose kill went, its end unseen, said its program still runs: {said} || {then}"
        );
    });
}
