//! `^a R` and `:hooks on!` on a tab whose start is under way (#2639): what each
//! says, and that the tab starts once.

use super::super::jar_start::{lapse, shows};
use super::survivors::end_it;
use super::*;

/// `^a R` on the active tab, `y` if that asks. What it says.
fn presses(app: &mut App) -> String {
    app.state.flash = None;
    app.restart_active_tab();
    if restart_asked(app) {
        app.handle_key(key('y')).unwrap();
    }
    app.flash_text().unwrap_or_default().to_owned()
}

/// Do what the loop does until the active tab's start has landed, and its program
/// runs or its end shows.
fn lands_or_ends(app: &mut App, dir: &Path, count: usize) {
    eventually("the tab to have started or not", || {
        app.apply_pane_starts();
        !tabs(app).active().starting()
    });
    eventually("its program to run, or its end to show", || {
        app.drain_pane_output();
        starts(dir).len() >= count || tabs(app).active().exit_status().is_some()
    });
}

/// A tab whose jar ended its lease, its program ended as it is taken back: that
/// starts nothing, so `^a R` doesn't leave the tab to it, and starts it.
#[test]
fn a_restart_as_a_lapsed_tab_is_taken_back_starts_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        lapse(&mut app);
        let (go, held) = std::sync::mpsc::channel::<()>();
        let id = tabs(&mut app).active_info().id.clone();
        let holds = Box::new(move || _ = held.recv());
        (crate::app::pane_starts::BEFORE_LAUNCH.lock().unwrap()).push((id, holds));
        assert!(app.retake_lapsed_tabs(), "premise: it is taken back");
        end_it(first);
        eventually("the program to end", || !runs(first));
        let said = presses(&mut app);
        drop(go);
        lands_or_ends(&mut app, dir.path(), 2);
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert!(!said.contains("already restarting"), "{said}");
        assert_eq!(all.len(), 2, "{said}\n{}", all_shown(&mut app));
    });
}

/// `:hooks on!` on a claude that `^a R` is starting already, which may have read
/// its settings: it isn't said to read the hooks as it starts.
#[test]
fn the_hooks_come_too_late_for_a_start_already_begun() {
    let dir = short_dir();
    let jar = pausing_jar(dir.path(), "program-spawn", "");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (first, _) = tab_noting_its_pid(&mut app, dir.path(), &claude_in(dir.path()));
        let _ends = Ends(vec![first]);
        let point = dir.path().join("program-spawn");
        fifo(&point);
        presses(&mut app);
        let holding = reached(&point);
        assert!(tabs(&mut app).active().starting(), "premise");
        let id = tabs(&mut app).active_info().id.clone();
        app.restart_claude_tab(&id);
        let said = app.flash_text().unwrap_or_default().to_owned();
        drop(holding);
        lands_or_ends(&mut app, dir.path(), 2);
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert!(said.contains("its next turn picks the hooks up"), "{said}");
        assert_eq!(all.len(), 2, "{said}");
    });
}

/// A tab whose first start ran nothing, `^a R` pressed again as the first press
/// starts it: it starts once, and isn't refused for good.
#[test]
fn a_second_restart_of_a_tab_that_never_ran_leaves_it_to_start() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let missing = dir.path().join("missing").join("spyc-jar");
        let mut app = jar_app(dir.path(), missing, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&marking(dir.path()), dir.path()));
        land(&mut app);
        shows(&mut app, "^a R starts it again");
        let jar = pausing_at(dir.path(), "program-spawn");
        app.runtime.jar_place.as_mut().unwrap().binary = jar;
        presses(&mut app);
        let holding = reached(&dir.path().join("program-spawn"));
        assert!(tabs(&mut app).active().starting(), "premise");
        let said = presses(&mut app);
        drop(holding);
        lands_or_ends(&mut app, dir.path(), 1);
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        let shown = all_shown(&mut app);
        assert_eq!(all.len(), 1, "{said}\n{shown}");
        assert!(runs(all[0]), "{said}\n{shown}");
        let pid = tabs(&mut app).active().process_id();
        assert_eq!(pid, u32::try_from(all[0]).ok(), "{said}\n{shown}");
        assert!(!said.contains("has ended"), "nothing had run: {said}");
    });
}
