//! A session restored as a copy because no claim on it could be made, its
//! state folder one spyc can't write to (#2476): its programs may run on in
//! their jars with no spyc at all, so nothing the copy does starts one beside
//! them, whether the folder can be written to by then or not.

use super::super::sessions_elsewhere::unstarted;
use super::*;
use crate::state::sessions::Manifest;

/// The folder the claims are in, blocked as in a state folder spyc can't
/// write to until this is dropped.
struct Blocked(PathBuf);

impl Blocked {
    fn claims() -> Self {
        let sessions = crate::state::sessions::sessions_dir().expect("a sessions directory");
        let claims = sessions.join("claims");
        std::fs::write(&claims, "not a directory").expect("block the claims directory");
        Self(claims)
    }
}

impl Drop for Blocked {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A session whose spyc crashed with `program` in a jar, which runs on: the
/// program's pid, its jar, and the session as saved.
fn crashed_with(dir: &Path, program: &str) -> (Ended, Manifest) {
    let mut app = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    let (first, socket) = tab_noting_its_pid(&mut app, dir, program);
    let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
    let mut saved = app.build_manifest();
    left_by_a_gone_spyc(&mut saved);
    crate::state::sessions::save_session(&saved).unwrap();
    crash_away(&mut app, &socket);
    let runs = Ended {
        jar: rustix::process::Pid::from_raw(jar).unwrap(),
        program: first,
    };
    (runs, saved)
}

/// A spyc that restored `saved` as a copy, its tabs settled.
fn copied(dir: &Path, saved: &Manifest) -> App {
    let mut app = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    app.restore_session(saved);
    assert_ne!(app.state.session_id, Some(saved.id), "premise: it's a copy");
    settles(&mut app);
    app
}

/// Until nothing starts in the active tab.
fn settles(app: &mut App) {
    eventually("the tab to have started or not", || {
        app.apply_pane_starts();
        app.drain_pane_output();
        tabs(app).mark_exited();
        !tabs(app).active().starting()
    });
}

/// `^a R`, asked nothing: what it flashes once it has started a program or
/// not.
fn restarts(app: &mut App) -> String {
    app.state.flash = None;
    app.restart_active_tab();
    assert!(!restart_asked(app), "nothing runs here to ask about");
    settles(app);
    app.flash_text().unwrap_or_default().to_owned()
}

/// End the original's program, and its jar with it.
fn ends(runs: Ended, first: i32) {
    drop(runs);
    eventually("the original's program ended", || !alive(first));
}

/// The copy says why it is one, and how the session itself comes back; its
/// held tab says so too, and `^a R` starts nothing beside the original's
/// program, the folder blocked or not, and starts it once that has ended.
#[test]
fn a_copy_made_without_a_claim_starts_nothing_beside_the_original() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (runs, saved) = crashed_with(dir.path(), &marking(dir.path()));
        let first = runs.program;
        let blocked = Blocked::claims();
        let mut app = copied(dir.path(), &saved);
        let said = app.flash_text().unwrap_or_default().to_owned();
        for part in ["a copy", "no claim on it could be made", "`spyc -r`"] {
            assert!(said.contains(part), "it doesn't say {part:?}: {said}");
        }
        assert!(unstarted(&mut app, 0), "premise: a copy holds the tab");
        eventually("the tab to say what it is", || {
            let shown = held_text(&mut app);
            shown.contains("this is a copy") && shown.contains("spyc -r")
        });

        for folder in ["blocked", "writable again"] {
            let said = restarts(&mut app);
            assert_eq!(starts(dir.path()), [first], "folder {folder}: {said}");
            assert!(said.contains(&format!("pid {first}")), "{folder}: {said}");
            assert!(unstarted(&mut app, 0), "{folder}: the tab changed: {said}");
            let _ = std::fs::remove_file(&blocked.0);
        }

        ends(runs, first);
        let said = restarts(&mut app);
        eventually("^a R started it", || starts(dir.path()).len() > 1);
        assert_eq!(starts(dir.path()).len(), 2, "{said}");
        end(&mut app);
    });
}

/// The copy's own record keeps what its held tab goes by: restored later, it
/// still starts nothing beside the original's program.
#[test]
fn a_copy_made_without_a_claim_starts_nothing_when_it_comes_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (runs, saved) = crashed_with(dir.path(), &marking(dir.path()));
        let blocked = Blocked::claims();
        let mut app = copied(dir.path(), &saved);
        drop(blocked);
        let mut copy = app.build_manifest();
        left_by_a_gone_spyc(&mut copy);
        crate::state::sessions::save_session(&copy).unwrap();
        drop(app);

        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.restore_session(&copy);
        assert_eq!(app.state.session_id, Some(copy.id), "premise: not a copy");
        settles(&mut app);
        let said = restarts(&mut app);
        assert_eq!(starts(dir.path()), [runs.program], "{said}");
        assert!(said.contains("still runs"), "{said}");
    });
}

/// An agent a copy starts by itself isn't started beside the one the original
/// runs either; once that has ended, `^a R` starts it.
#[test]
fn a_copy_made_without_a_claim_starts_no_second_agent() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (runs, saved) = crashed_with(dir.path(), &claude_in(dir.path()));
        let first = runs.program;
        let _blocked = Blocked::claims();
        let mut app = copied(dir.path(), &saved);
        assert_eq!(starts(dir.path()), [first], "{}", all_shown(&mut app));
        assert!(
            tabs(&mut app).active().process_id().is_none(),
            "an agent started beside the original's: {}",
            all_shown(&mut app)
        );
        assert!(
            all_shown(&mut app).contains(&first.to_string()),
            "it doesn't name what runs: {}",
            all_shown(&mut app)
        );
        let said = restarts(&mut app);
        assert_eq!(starts(dir.path()), [first], "{said}");
        ends(runs, first);
        restarts(&mut app);
        eventually("^a R started it", || starts(dir.path()).len() > 1);
        end(&mut app);
    });
}
