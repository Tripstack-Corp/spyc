//! `^a R`, pressed and answered with `y`, where spyc can't keep the next
//! start's token or has nowhere for its socket: it ends nothing, names the
//! folder, and the tab stays as it was. Once the folder can be written, the same
//! keys end the program and start one copy.

use super::saved::{restored, saved_now};
use super::survivors::{
    end_it, place_is_back, place_that_can_go, restart_shows, saved_and_crashed, starts_one_copy,
};
use super::*;
use crate::state::sessions::SavedProgramState;
use std::fs::{Permissions, set_permissions};
use std::os::unix::fs::PermissionsExt as _;

/// Whether this user writes in any directory, so no case here can be made.
fn writes_anywhere() -> bool {
    rustix::process::geteuid().is_root()
}

fn mode(path: &Path, mode: u32) {
    set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

/// `^a R`, then `y` to its question.
fn restart_by_keys(app: &mut App) {
    let prefix = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
    app.handle_key(prefix).unwrap();
    app.handle_key(key('R')).unwrap();
    assert!(restart_asked(app), "premise: ^a R asks");
    app.handle_key(key('y')).unwrap();
}

/// What spyc keeps in `dir` of its tabs' starts: each file, and what it says.
fn kept_in(dir: &Path) -> Vec<String> {
    let mut kept: Vec<String> = ["tokens", "jar-token-owners"]
        .iter()
        .flat_map(|folder| std::fs::read_dir(dir.join(folder)).into_iter().flatten())
        .map(|file| {
            let path = file.unwrap().path();
            format!("{} {:?}", path.display(), std::fs::read_to_string(&path))
        })
        .collect();
    kept.sort();
    kept
}

/// What the active tab is to the user, what it holds of its program and what
/// a save says of it.
fn as_it_is(app: &mut App) -> String {
    app.apply_pane_starts();
    let saved = saved_now(app);
    let tabs = tabs(app);
    let (label, pane) = (tabs.active_info().shown_with_end(), tabs.active());
    format!(
        "{label} starting {} detached {} closed {} pid {:?} jar {:?} connected {} saved {saved:?}",
        pane.starting(),
        pane.detached(),
        pane.is_closed(),
        pane.process_id(),
        pane.jar_socket(),
        pane.host.own_link().is_some(),
    )
}

/// `spoil` a folder a start needs and give what it was: `^a R` then changes
/// nothing and names it, and works once `mend` has put it right.
fn refused_until_mended<T>(
    spoil: impl FnOnce(&mut App, &Path) -> (PathBuf, T),
    mend: impl FnOnce(&mut App, &Path, T),
) {
    if writes_anywhere() {
        return;
    }
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let before = as_it_is(&mut app);
        let kept = kept_in(dir.path());
        let (folder, was) = spoil(&mut app, dir.path());
        for _ in 0..2 {
            app.state.flash = None;
            restart_by_keys(&mut app);
            let (now, said) = (as_it_is(&mut app), app.flash_text().unwrap_or_default());
            let said = said.to_owned();
            assert_eq!(now, before, "the tab changed: {said}");
            assert!(runs(first), "its program ended: {said}");
            assert!(said.contains("the program runs on"), "{said}");
            assert!(said.contains(&folder.display().to_string()), "{said}");
        }
        mend(&mut app, dir.path(), was);
        assert_eq!(kept_in(dir.path()), kept, "its token or its mark changed");
        starts_one_copy(&mut app, dir.path(), first);
        assert!(!runs(first), "two copies run");
    });
}

#[test]
fn a_restart_ends_nothing_where_no_token_can_be_kept() {
    for folder in ["tokens", "jar-token-owners"] {
        refused_until_mended(
            |_, dir| {
                mode(&dir.join(folder), 0o500);
                (dir.join(folder), ())
            },
            |_, dir, ()| mode(&dir.join(folder), 0o700),
        );
    }
}

/// The folder for the tokens has gone, and so has the right to make it.
#[test]
fn a_restart_ends_nothing_where_the_tokens_folder_cant_be_made() {
    refused_until_mended(
        |app, dir| {
            let state = dir.join("state");
            std::fs::create_dir(&state).unwrap();
            mode(&state, 0o500);
            let tokens = state.join("jars").join("tokens");
            let place = app.runtime.jar_place.as_mut().unwrap();
            (tokens.clone(), std::mem::replace(&mut place.tokens, tokens))
        },
        |app, dir, tokens| {
            mode(&dir.join("state"), 0o700);
            app.runtime.jar_place.as_mut().unwrap().tokens = tokens;
        },
    );
}

/// The runtime directory itself isn't there.
#[test]
fn a_restart_ends_nothing_where_the_sockets_folder_has_nowhere_to_be() {
    refused_until_mended(
        |app, dir| {
            let missing = dir.join("missing").join("spyc");
            let dirs = vec![missing.clone(), missing.join("jars")];
            let place = app.runtime.jar_place.as_mut().unwrap();
            (missing, std::mem::replace(&mut place.dirs, dirs))
        },
        |app, _, dirs| app.runtime.jar_place.as_mut().unwrap().dirs = dirs,
    );
}

/// The folder for the sockets is one no socket fits in, its path too long, as
/// for a tab a spyc with another `$TMPDIR` has taken back (#1851).
#[test]
fn a_restart_ends_nothing_where_a_sockets_path_would_be_too_long() {
    refused_until_mended(
        |app, dir| {
            let long = dir.join("x".repeat(100));
            std::fs::create_dir(&long).unwrap();
            let sockets = long.join("spyc").join("jars");
            let dirs = vec![long.join("spyc"), sockets.clone()];
            let place = app.runtime.jar_place.as_mut().unwrap();
            (sockets, std::mem::replace(&mut place.dirs, dirs))
        },
        |app, _, dirs| app.runtime.jar_place.as_mut().unwrap().dirs = dirs,
    );
}

/// The folder for the sockets was moved from under a running jar, and can't be
/// made again. Its jar can be reached once it is back.
#[test]
fn a_restart_ends_nothing_where_the_sockets_folder_went_and_cant_be_made() {
    refused_until_mended(
        |_, dir| {
            let jars = dir.join("spyc").join("jars");
            std::fs::rename(&jars, dir.join("away")).unwrap();
            mode(&dir.join("spyc"), 0o500);
            (jars, ())
        },
        |_, dir, ()| {
            mode(&dir.join("spyc"), 0o700);
            std::fs::rename(dir.join("away"), dir.join("spyc").join("jars")).unwrap();
        },
    );
}

/// The folder for the sockets has gone, as when something cleans `$TMPDIR`,
/// and can be made: that refuses no restart. Its jar soon puts its files back.
#[test]
fn a_restart_goes_on_where_the_sockets_folder_that_went_can_be_made() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let checking = checking_every(dir.path(), 50);
        let mut app = jar_app(dir.path(), checking, crate::pane::jar::place::HOLD);
        let (first, _, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        std::fs::rename(dir.path().join("spyc"), dir.path().join("away")).unwrap();
        starts_one_copy(&mut app, dir.path(), first);
        assert!(!runs(first), "two copies run");
    });
}

/// The folder for the sockets goes, and can't be made, once the start has the
/// tab: its worker looks last, ends nothing and says why in the tab.
#[test]
fn a_sockets_folder_that_goes_as_the_restart_begins_ends_nothing() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let gate = place_that_can_go(&mut app, dir.path());
        let goes = Box::new(move || std::fs::remove_dir_all(gate).unwrap());
        let at = socket.display().to_string();
        (crate::app::pane_starts::BEFORE_LAUNCH.lock().unwrap()).push((at, goes));
        restart_by_keys(&mut app);
        lands(&mut app);
        place_is_back(&mut app);
        eventually("the tab to say why", || has_its_text(&mut app));
        let shown = held_text(&mut app).replace('\n', "");
        assert!(runs(first), "its program ended: {shown}");
        let shown: String = shown.split_whitespace().collect();
        assert!(shown.contains("can'tbemade"), "{shown}");
        starts_one_copy(&mut app, dir.path(), first);
        assert!(!runs(first), "two copies run");
    });
}

/// A link where a folder of spyc's was: a start writes through none, though a
/// file can be made where it leads.
#[test]
fn a_restart_ends_nothing_where_a_folder_is_a_link() {
    for folder in ["tokens", "jar-token-owners"] {
        refused_until_mended(
            |_, dir| {
                let (at, moved) = (dir.join(folder), dir.join("moved"));
                std::fs::rename(&at, &moved).unwrap();
                std::os::unix::fs::symlink(&moved, &at).unwrap();
                (at, moved)
            },
            |_, dir, moved| {
                std::fs::remove_file(dir.join(folder)).unwrap();
                std::fs::rename(moved, dir.join(folder)).unwrap();
            },
        );
    }
}

/// A start closes a folder of this user's that others can read, which gives
/// the user the right to write there too: that folder refuses no restart.
#[test]
fn a_restart_goes_on_where_its_start_would_mend_the_folder() {
    for folder in ["tokens", "jar-token-owners"] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let (first, _, _) = hup_tab(&mut app, dir.path());
            let _ends = Ends(vec![first]);
            mode(&dir.path().join(folder), 0o555);
            restart_by_keys(&mut app);
            let said = app.flash_text().unwrap_or_default().to_owned();
            assert!(!said.contains("runs on"), "{folder} refused it: {said}");
            eventually("the tab to start again", || {
                app.apply_pane_starts();
                starts(dir.path()).len() > 1
            });
            let _started = Ends(starts(dir.path()));
            assert!(!runs(first), "two copies run");
        });
    }
}

/// #2532: a folder that shuts as the program ends, past the last look: the tab says
/// why nothing started, a save says that the program ended, and `^a R`, or a
/// restore after a crash, starts one copy.
#[test]
fn a_folder_that_shuts_as_the_program_ends_leaves_a_tab_that_starts_again() {
    if writes_anywhere() {
        return;
    }
    for restore in [false, true] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let jar = pausing_at(dir.path(), "socket-gone");
            let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
            let (first, _, _) = hup_tab(&mut app, dir.path());
            let _ends = Ends(vec![first]);
            restart_by_keys(&mut app);
            let holding = reached(&dir.path().join("socket-gone"));
            mode(&dir.path().join("tokens"), 0o500);
            drop(holding);
            lands(&mut app);
            eventually("the tab to say why", || {
                let shown: String = held_text(&mut app).split_whitespace().collect();
                shown.contains("Permissiondenied")
            });
            mode(&dir.path().join("tokens"), 0o700);
            assert!(!runs(first), "premise: the program ended");
            assert_eq!(starts(dir.path()), vec![first], "premise: nothing started");
            let state = saved_now(&mut app).program_state;
            assert_eq!(state, SavedProgramState::Ended, "what a save says");
            if restore {
                let saved = saved_and_crashed(&mut app);
                let shown = restored(&mut app, dir.path(), &saved, 1);
                let _started = Ends(starts(dir.path()));
                assert_eq!(starts(dir.path()).len(), 2, "{shown}");
            } else {
                starts_one_copy(&mut app, dir.path(), first);
            }
        });
    }
}

/// A tab whose program was told to end, its end unseen: refused, but nothing
/// says that the program runs on (#1792).
#[test]
fn a_refused_restart_never_says_a_program_told_to_end_runs_on() {
    if writes_anywhere() {
        return;
    }
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let checking = checking_every(dir.path(), 50);
        let mut app = jar_app(dir.path(), checking, crate::pane::jar::place::HOLD);
        let scene = relogin(&mut app, dir.path(), true);
        let mut saved = saved_session();
        for tab in saved.projects.iter_mut().flat_map(|p| &mut p.tabs) {
            tab.program_state = SavedProgramState::ToldToEnd;
            (tab.jar_process, tab.jar_program) = (None, None);
        }
        crate::state::sessions::save_session(&saved).unwrap();
        app.restore_session(&saved);
        eventually("the restored tab to be refused", || {
            app.apply_pane_starts();
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            !tabs(&mut app).active().starting() && has_its_text(&mut app)
        });
        let told = tabs(&mut app).active().host.jar_facts().told_to_end;
        assert!(told, "premise: it was told to end: {}", held_text(&mut app));
        rustix::process::kill_process(scene.jar_pid(), rustix::process::Signal::CONT).unwrap();
        eventually("the jar to put its files back", || {
            jar_says(&scene.socket, "pid") == Some(scene.jar.to_string())
        });
        mode(&dir.path().join("tokens"), 0o500);
        app.state.flash = None;
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: {:?}", app.flash_text());
        app.handle_key(key('y')).unwrap();
        let said = app.flash_text().unwrap_or_default().to_owned();
        mode(&dir.path().join("tokens"), 0o700);
        assert!(!tabs(&mut app).active().starting(), "handed over: {said}");
        assert!(said.contains("can't be written"), "{said}");
        assert!(!said.contains("runs on"), "{said}");
        assert_eq!(starts(dir.path()), vec![scene.first], "{said}");
        end_it(scene.first);
    });
}

/// `exited` has nothing to end: `^a R` says in the tab why it can't start,
/// and starts it once it can.
#[test]
fn an_exited_tab_says_why_it_cant_start_and_then_starts() {
    if writes_anywhere() {
        return;
    }
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&claude_in(dir.path()), dir.path()));
        land(&mut app);
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];
        tabs(&mut app).active_mut().send_bytes(b"\x04").unwrap();
        eventually("the tab to see its program exit", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            tabs(&mut app).active().exit_status().is_some()
        });
        mode(&dir.path().join("tokens"), 0o500);
        app.restart_active_tab();
        assert!(!restart_asked(&app), "asked about a program that ended");
        lands(&mut app);
        eventually("the tab to say why", || {
            let shown: String = held_text(&mut app).split_whitespace().collect();
            shown.contains("Permissiondenied")
        });
        mode(&dir.path().join("tokens"), 0o700);
        let shown = restart_shows(&mut app, dir.path(), 1);
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!((all.len(), all[0]), (2, first), "{shown}");
    });
}

/// A folder that stops taking files once the start has the tab: its worker
/// looks last, ends nothing and says why in the tab.
#[test]
fn a_folder_that_shuts_as_the_restart_begins_ends_nothing() {
    if writes_anywhere() {
        return;
    }
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let tokens = dir.path().join("tokens");
        let shut = tokens.clone();
        let shuts = Box::new(move || mode(&shut, 0o500));
        let at = socket.display().to_string();
        (crate::app::pane_starts::BEFORE_LAUNCH.lock().unwrap()).push((at, shuts));
        restart_by_keys(&mut app);
        lands(&mut app);
        eventually("the tab to say why", || has_its_text(&mut app));
        mode(&tokens, 0o700);
        let shown = held_text(&mut app).replace('\n', "");
        assert!(runs(first), "its program ended: {shown}");
        let shown: String = shown.split_whitespace().collect();
        assert!(shown.contains("can'tbewritten"), "{shown}");
        starts_one_copy(&mut app, dir.path(), first);
    });
}

/// `:hooks on!` restarts a claude tab nobody confirmed: refused the same.
#[test]
fn a_hooks_restart_ends_nothing_where_no_token_can_be_kept() {
    if writes_anywhere() {
        return;
    }
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let noted = dir.path().join("pid");
        let body = format!("echo $$ >> '{}'\nexec cat\n", noted.display());
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let claude = super::super::jar_start::script(&bin, "claude", &body);
        assert!(app.open_pane_tab_in(&claude.display().to_string(), dir.path()));
        land(&mut app);
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        let (id, before) = (tabs(&mut app).active_info().id.clone(), as_it_is(&mut app));
        mode(&dir.path().join("tokens"), 0o500);
        app.restart_claude_tab(&id);
        let (now, said) = (as_it_is(&mut app), app.flash_text().unwrap_or_default());
        assert_eq!(now, before, "the tab changed: {said}");
        assert!(said.contains("the program runs on"), "{said}");
        mode(&dir.path().join("tokens"), 0o700);
        assert!(runs(first), "its program ended");
        app.restart_claude_tab(&id);
        eventually("the tab to start again", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1
        });
        let _started = Ends(starts(dir.path()));
        assert!(!runs(first), "two copies run");
    });
}

/// `:hooks on!` in three tabs, the folder shut for the second: only that one
/// is left as it was, and it starts again once the folder is mended.
#[test]
fn a_hooks_restart_refused_in_one_tab_leaves_the_others_theirs() {
    if writes_anywhere() {
        return;
    }
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let tab = |n: usize| dir.path().join(format!("t{n}"));
        let mut opened = Vec::new();
        for n in 0..3 {
            std::fs::create_dir(tab(n)).unwrap();
            assert!(app.open_pane_tab_in(&claude_in(&tab(n)), &tab(n)));
            land(&mut app);
            eventually("its program started", || !starts(&tab(n)).is_empty());
            let id = tabs(&mut app).active_info().id.clone();
            opened.push((id, starts(&tab(n))[0]));
        }
        let _ends = Ends(opened.iter().map(|(_, first)| *first).collect());
        let restarted = |app: &mut App, n: usize| {
            app.restart_claude_tab(&opened[n].0);
            eventually("the tab to start again", || {
                app.apply_pane_starts();
                starts(&tab(n)).len() > 1
            });
            assert!(!runs(opened[n].1), "two copies of tab {n} run");
        };
        restarted(&mut app, 0);
        mode(&dir.path().join("tokens"), 0o500);
        app.restart_claude_tab(&opened[1].0);
        let said = app.flash_text().unwrap_or_default().to_owned();
        assert!(said.contains("the program runs on"), "{said}");
        mode(&dir.path().join("tokens"), 0o700);
        restarted(&mut app, 2);
        assert_eq!(starts(&tab(1)), vec![opened[1].1], "{said}");
        assert!(runs(opened[1].1), "its program ended: {said}");
        restarted(&mut app, 1);
        let all: Vec<i32> = (0..3).flat_map(|n| starts(&tab(n))).collect();
        let _started = Ends(all.clone());
        assert_eq!(all.len(), 6, "{all:?}");
    });
}
