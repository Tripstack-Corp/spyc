//! #2522: a restore that meets a jar another spyc has just ended, its program
//! over and the jar still letting its files go, starts the tab again once that
//! jar has gone, one copy, as when the jar's lock is already free. Nothing the
//! tab shows meanwhile says that the program still runs.

use super::saved::saved_now;
use super::*;
use crate::pane::jar::{orphans, runs as jar_runs};
use crate::state::sessions::SavedTab;

/// A tab's program ended by another spyc's discard, its jar held at the pause
/// points the test makes.
struct Discarded {
    app: App,
    saved: SavedTab,
    first: i32,
    socket: PathBuf,
    discard: std::thread::JoinHandle<anyhow::Result<()>>,
    /// The jar held with its socket gone, its lock not yet.
    holding: spyc_jar::pause::Gate,
}

/// A crashed spyc's tab in `dir`, ended by a discard that another spyc makes,
/// its jar run by `jar` and held at `socket-gone`.
fn discarded(dir: &Path, jar: PathBuf) -> Discarded {
    let mut app = jar_app(dir, jar, crate::pane::jar::place::HOLD);
    let (first, socket) = marked_tab(&mut app, dir);
    let saved = saved_now(&mut app);
    assert!(
        saved.jar_process.is_some_and(jar_runs) && saved.jar_program.is_some(),
        "premise: the save names the jar and its program: {saved:?}"
    );
    crash_away(&mut app, &socket);
    let place = app.runtime.jar_place.clone();
    let (root, at) = (dir.to_path_buf(), socket.clone());
    let discard = std::thread::spawn(move || {
        crate::state::with_state_root(&root, || orphans::discard(place, &at))
    });
    let holding = reached(&dir.join("socket-gone"));
    eventually("the discarded program to end", || !alive(first));
    assert!(
        spyc_jar::lock::state(&socket) == spyc_jar::lock::LockState::Held && !socket.exists(),
        "premise: the jar has let its socket go and holds its lock"
    );
    Discarded {
        app,
        saved,
        first,
        socket,
        discard,
        holding,
    }
}

/// Restore `saved` as `spyc -r` does.
fn restores(app: &mut App, dir: &Path, saved: &SavedTab) {
    assert!(app.spawn_pane_tab(
        &saved.command,
        dir,
        crate::app::pane_tabs::TabSlot::Append,
        None,
        Some(saved),
        None,
    ));
}

/// Wait until the restored tab has said that its program ended, or its start
/// has landed; what it shows then.
fn says_it_ended(app: &mut App) -> String {
    eventually("the restored tab to say what it waits for", || {
        app.apply_pane_starts();
        !tabs(app).active().starting() || held_text(app).contains("has ended")
    });
    all_shown(app)
}

/// The tab restored beside the ending jar starts again, once, after `holding`
/// is let go.
fn starts_once(app: &mut App, dir: &Path, first: i32) {
    eventually("the tab to start again, or its start to end", || {
        app.apply_pane_starts();
        starts(dir).len() > 1 || !tabs(app).active().starting()
    });
    lands(app);
    if tabs(app).active().process_id().is_some() {
        eventually("the program started again to note its pid", || {
            starts(dir).len() > 1
        });
    }
    let shown = all_shown(app);
    let all = starts(dir);
    assert!(
        all.len() == 2 && all[0] == first && alive(all[1]),
        "the tab wasn't started again, once: {all:?}: {shown}"
    );
    assert!(!says_it_may_still_run(&shown), "{shown}");
}

/// The restore comes once the discard is over, which gives up on a jar that
/// doesn't go: its token stays until the jar is known gone, so the tab waits
/// for the jar, then starts.
#[test]
fn a_tab_restored_as_another_spyc_ends_its_jar_starts_again() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "socket-gone");
    crate::state::with_state_root(dir.path(), || {
        let Discarded {
            mut app,
            saved,
            first,
            socket,
            discard,
            holding,
        } = discarded(dir.path(), jar);
        discard.join().unwrap().expect("the program ended");
        let token = token_of(&app, &socket);
        let known = token.exists();
        restores(&mut app, dir.path(), &saved);
        let shown = says_it_ended(&mut app);
        assert!(
            tabs(&mut app).active().starting() && !says_it_may_still_run(&shown),
            "the restored tab doesn't wait for a jar that is ending: {shown}"
        );
        assert!(known, "the token went before the jar was known gone");
        assert_eq!(starts(dir.path()), vec![first], "started beside its jar");
        drop(holding);
        starts_once(&mut app, dir.path(), first);
        end(&mut app);
    });
}

/// The restore meets the jar while the discard still waits for it, and both
/// then see it go. The jar's process outlasts its files: seen to go, it isn't
/// taken for one that runs on out of reach.
#[test]
fn a_tab_restored_during_the_discard_waits_for_the_jars_process_too() {
    let dir = short_dir();
    fifo(&dir.path().join("files-gone"));
    fifo(&dir.path().join("socket-gone"));
    let jar = pausing_jar(dir.path(), "socket-gone,files-gone", "");
    crate::state::with_state_root(dir.path(), || {
        let Discarded {
            mut app,
            saved,
            first,
            discard,
            holding,
            ..
        } = discarded(dir.path(), jar);
        restores(&mut app, dir.path(), &saved);
        let shown = says_it_ended(&mut app);
        assert!(tabs(&mut app).active().starting(), "{shown}");
        drop(holding);
        let process = reached(&dir.path().join("files-gone"));
        discard.join().unwrap().expect("the program ended");
        eventually("the restore to look at the jar's process", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting() || held_text(&mut app).contains("last jar to end")
        });
        let shown = all_shown(&mut app);
        assert!(
            tabs(&mut app).active().starting() && !says_it_may_still_run(&shown),
            "the tab took a jar it saw end for one out of reach: {shown}"
        );
        assert_eq!(starts(dir.path()), vec![first], "started beside its jar");
        drop(process);
        starts_once(&mut app, dir.path(), first);
        end(&mut app);
    });
}

/// With no start in its place, the token goes once the jar has.
#[test]
fn a_discard_forgets_the_token_of_the_jar_it_saw_go() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "socket-gone");
    crate::state::with_state_root(dir.path(), || {
        let gone = discarded(dir.path(), jar);
        let token = token_of(&gone.app, &gone.socket);
        assert!(token.exists(), "the token went before the jar");
        drop(gone.holding);
        gone.discard.join().unwrap().expect("the program ended");
        assert!(!token.exists(), "the token of a jar known gone stays");
    });
}

/// A tab restored under its own id has a jar at the same socket, so the token
/// there may be a new start's by the time the discard sees the old jar gone:
/// that one, by which alone the new jar is reached, stays.
#[test]
fn a_discard_forgets_no_token_a_start_has_written_since() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "socket-gone");
    crate::state::with_state_root(dir.path(), || {
        let Discarded {
            app,
            socket,
            discard,
            holding,
            ..
        } = discarded(dir.path(), jar);
        let token = token_of(&app, &socket);
        std::fs::write(&token, "a new start's").unwrap();
        drop(holding);
        discard.join().unwrap().expect("the program ended");
        let now = std::fs::read_to_string(&token).ok();
        assert_eq!(now.as_deref(), Some("a new start's"), "the token there now");
    });
}
