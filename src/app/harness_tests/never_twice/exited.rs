//! A restart of a tab that has just seen its program exit, its jar still
//! ending (#2177): the jar's exit reaches the tab before the jar takes its
//! socket away, then its lock file, then ends. Between those steps the jar's
//! files and process read as a running jar's, but its program has ended, so
//! `^a R` and `:hooks on!` start the tab again, as they do once the jar has
//! gone: neither refuses, asks, or waits on that jar.

use super::*;

/// How the tab is started again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    /// `^a R`.
    Key,
    /// `^a R` once `[pane] jars = false` has been read.
    KeyJarsOff,
    /// `:hooks on!`'s restart of a claude tab.
    Hooks,
}

/// What spyc asks, or else flashes, once the active tab has been started
/// again `by` that way.
fn started_again(app: &mut App, by: By) -> String {
    app.state.flash = None;
    if by == By::Hooks {
        let id = tabs(app).active_info().id.clone();
        app.restart_claude_tab(&id);
    } else {
        app.state.active_project_mut().config.pane.jars = by == By::Key;
        app.restart_active_tab();
    }
    match &app.state.mode {
        Mode::Prompting(p) => format!("asked: {}", p.prefix),
        Mode::Normal => app.flash_text().unwrap_or_default().to_string(),
    }
}

/// A tab whose program has exited, the tab reading `[exited 0]`, while its
/// jar is held at `point` of its end: started again `by` that way, its
/// program runs again, once, the old jar still held there, and nothing asks,
/// refuses, or says the program that ended still runs.
fn a_tab_starts_again_while_its_jar_ends(point: &str, by: By) {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), point);
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&claude_in(dir.path()), dir.path()));
        land(&mut app);
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let process = tabs(&mut app).active().host.jar_facts().process;
        // The end of what's typed: its program exits.
        tabs(&mut app).active_mut().send_bytes(b"\x04").unwrap();
        let holding = reached(&dir.path().join(point));
        eventually("the tab to read [exited 0]", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            tabs(&mut app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest)
                .ends_with("[exited 0]")
        });
        assert!(
            crate::pane::jar::held(Some(&socket), process).is_some(),
            "premise: its jar reads as a running one"
        );
        assert!(!alive(first), "premise: its program has ended");

        let said = started_again(&mut app, by);
        assert!(
            !said.starts_with("asked") && !said.contains("restart:"),
            "{by:?} at {point} refused or asked about a program that has ended: {said}"
        );
        eventually("its program started again, or the start to end", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1 || !tabs(&mut app).active().starting()
        });
        eventually("the tab to show its program or say why not", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1 || all_shown(&mut app).contains("nothing was started")
        });
        let shown = all_shown(&mut app);
        assert_eq!(
            starts(dir.path()).len(),
            2,
            "{by:?} at {point} didn't start it again: {shown}"
        );
        assert!(!says_it_may_still_run(&shown), "{by:?} at {point}: {shown}");
        let old = process.expect("the tab knows its jar's process");
        assert!(
            crate::pane::jar::runs(old),
            "premise: the old jar was still held at {point}"
        );

        drop(holding);
        eventually("the old jar to end", || !crate::pane::jar::runs(old));
        eventually("the start to land", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
        });
        let restarted = tabs(&mut app).active().host.jar_facts().process;
        end(&mut app);
        if let Some(restarted) = restarted {
            eventually("the restarted tab's jar to go with the test", || {
                !crate::pane::jar::runs(restarted)
            });
        }
        assert_eq!(starts(dir.path()).len(), 2, "started again more than once");
    });
}

/// Its socket and lock file gone, its process not yet: `^a R` doesn't say that
/// the jar "still runs but can't be reached".
#[test]
fn a_restart_right_after_its_programs_exit_is_not_refused_as_its_jar_ends() {
    a_tab_starts_again_while_its_jar_ends("files-gone", By::Key);
}

/// Its lock file still held: `^a R` doesn't ask whether to end a program that
/// "still runs in its jar".
#[test]
fn a_restart_right_after_its_programs_exit_asks_nothing_as_its_jar_ends() {
    a_tab_starts_again_while_its_jar_ends("socket-gone", By::Key);
}

/// With jars off since the tab started, as with them on: not refused.
#[test]
fn a_restart_without_jars_right_after_its_programs_exit_is_not_refused() {
    a_tab_starts_again_while_its_jar_ends("files-gone", By::KeyJarsOff);
}

/// With jars off since the tab started, as with them on: nothing is asked.
#[test]
fn a_restart_without_jars_right_after_its_programs_exit_asks_nothing() {
    a_tab_starts_again_while_its_jar_ends("socket-gone", By::KeyJarsOff);
}

/// `:hooks on!` starts the tab too, its jar's files gone, and doesn't leave it
/// alone as one whose program still runs.
#[test]
fn a_hooks_restart_right_after_its_programs_exit_starts_it_as_its_jar_goes() {
    a_tab_starts_again_while_its_jar_ends("files-gone", By::Hooks);
}

/// The same while the jar's lock file is still held.
#[test]
fn a_hooks_restart_right_after_its_programs_exit_starts_it_while_its_jar_is_locked() {
    a_tab_starts_again_while_its_jar_ends("socket-gone", By::Hooks);
}
