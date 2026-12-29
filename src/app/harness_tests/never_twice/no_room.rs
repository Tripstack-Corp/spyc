//! `^a R`, pressed and answered with `y`, where spyc can't keep the next
//! start's token: it ends nothing, names the folder, and the tab stays as it was.
//! Once the folder can be written, the same keys end the program and start one
//! copy.

use super::survivors::starts_one_copy;
use super::*;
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

/// What the active tab is to the user, and what it holds of its program.
fn as_it_is(app: &mut App) -> String {
    app.apply_pane_starts();
    let tabs = tabs(app);
    let (label, pane) = (tabs.active_info().shown_label(), tabs.active());
    format!(
        "{label} starting {} detached {} closed {} pid {:?} jar {:?} connected {}",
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
