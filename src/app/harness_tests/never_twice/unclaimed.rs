//! A session restored as a copy because no claim on it could be made, its
//! state folder one spyc can't write to (#2476): its programs may run on in
//! their jars with no spyc at all, so nothing the copy does starts one beside
//! them, whether the folder can be written to by then or not. Nor does it
//! offer a way to end them: they are the original's.

use super::super::sessions_elsewhere::unstarted;
use super::survivors::end_it;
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

/// The copy's tab runs nothing and says that it is a copy's and how the
/// session comes back, never how to end what the original runs. What it
/// shows and flashes.
fn says_it_is_a_copys(app: &mut App) -> String {
    eventually("the tab to say what it is", || {
        held_text(app).contains("this is a copy")
    });
    let shown = all_shown(app);
    let bare = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(bare.contains("spyc -r"), "{shown}");
    for wrong in ["kill", "^a x", "start fresh"] {
        assert!(!bare.contains(wrong), "it says {wrong:?}: {shown}");
    }
    assert!(tabs(app).active().process_id().is_none(), "{shown}");
    bare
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
        for part in [
            "a copy",
            "no claim on it could be made",
            "nothing the original may still run was started",
            "`spyc -r`",
        ] {
            assert!(said.contains(part), "it doesn't say {part:?}: {said}");
        }
        assert!(unstarted(&mut app, 0), "premise: a copy holds the tab");
        says_it_is_a_copys(&mut app);

        for folder in ["blocked", "writable again"] {
            let said = restarts(&mut app);
            says_it_is_a_copys(&mut app);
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

/// The copy's own record keeps what its held tab goes by: restored after a
/// crash of the copy, or handed over by `^d` or `:upgrade`, it still starts
/// nothing beside the original's program, and says why. Nothing the copies do,
/// their tabs closed and their spycs gone, ends that program: the original
/// takes it back.
fn a_copy_comes_back(program: impl Fn(&Path) -> String) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (runs, saved) = crashed_with(dir.path(), &program(dir.path()));
        let first = runs.program;
        let blocked = Blocked::claims();
        let mut app = copied(dir.path(), &saved);
        drop(blocked);
        let mut copy = app.build_manifest();
        for handed_over in [false, true] {
            if handed_over {
                (copy.pid, copy.process_started) = (None, None);
                assert!(copy.handed_over(), "premise");
            } else {
                left_by_a_gone_spyc(&mut copy);
            }
            crate::state::sessions::save_session(&copy).unwrap();
            let mut next = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            next.restore_session(&copy);
            assert_eq!(next.state.session_id, Some(copy.id), "premise: not a copy");
            settles(&mut next);
            let shown = says_it_is_a_copys(&mut next);
            assert!(shown.contains("couldn't write its claim"), "{shown}");
            let said = restarts(&mut next);
            says_it_is_a_copys(&mut next);
            assert!(said.contains("still runs"), "{said}");
            next.close_active_tab_now();
            next.end_starts_and_tasks_at_quit();
        }
        app.close_active_tab_now();
        app.end_starts_and_tasks_at_quit();
        drop(app);
        assert_eq!(starts(dir.path()), [first]);
        assert!(alive(first), "a copy ended the original's program");

        let mut back = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        back.restore_session(&saved);
        settles(&mut back);
        assert_eq!(back.state.session_id, Some(saved.id), "a copy again");
        let shown = all_shown(&mut back);
        assert!(tabs(&mut back).active().adopted(), "{shown}");
        assert_eq!(starts(dir.path()), [first], "{shown}");
    });
}

#[test]
fn a_copy_of_a_program_made_without_a_claim_starts_nothing_when_it_comes_back() {
    a_copy_comes_back(marking);
}

#[test]
fn a_copy_of_an_agent_made_without_a_claim_starts_nothing_when_it_comes_back() {
    a_copy_comes_back(claude_in);
}

/// What a copy starts by itself, an agent or the user's own shell, isn't
/// started beside the one the original runs either; once that has ended,
/// `^a R` starts it.
#[test]
fn a_copy_made_without_a_claim_holds_what_any_copy_starts() {
    for shell in [false, true] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let program: fn(&Path) -> String = if shell { marking } else { claude_in };
            let command = program(dir.path());
            let (runs, saved) = crashed_with(dir.path(), &command);
            let first = runs.program;
            let _blocked = Blocked::claims();
            let own = shell.then_some(command.as_str());
            crate::app::session_restore::shell_tab::with_login_shell(own, || {
                let mut app = copied(dir.path(), &saved);
                assert_eq!(starts(dir.path()), [first], "{}", all_shown(&mut app));
                let shown = says_it_is_a_copys(&mut app);
                assert!(shown.contains("still runs on"), "{shown}");
                let said = restarts(&mut app);
                assert!(said.contains(&format!("pid {first}")), "{said}");
                says_it_is_a_copys(&mut app);
                assert_eq!(starts(dir.path()), [first], "{said}");
                ends(runs, first);
                restarts(&mut app);
                eventually("^a R started it", || starts(dir.path()).len() > 1);
                end(&mut app);
            });
        });
    }
}

/// An agent of the original's that has ended runs beside nothing, so the copy
/// starts it fresh, as any copy does.
#[test]
fn a_copy_made_without_a_claim_starts_an_agent_that_has_ended() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (runs, saved) = crashed_with(dir.path(), &claude_in(dir.path()));
        let first = runs.program;
        ends(runs, first);
        let _blocked = Blocked::claims();
        let mut app = copied(dir.path(), &saved);
        eventually("the agent to start", || starts(dir.path()).len() > 1);
        assert_eq!(starts(dir.path()).len(), 2, "{}", all_shown(&mut app));
        end(&mut app);
    });
}

/// A record that names no program can't show it ended: the copy's tab says
/// that `^a R` can't start it, and `^a R` how the session comes back.
#[test]
fn a_copy_of_a_tab_whose_record_names_no_program_says_what_brings_it_back() {
    for program in [marking, claude_in] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let (runs, mut saved) = crashed_with(dir.path(), &program(dir.path()));
            let first = runs.program;
            for tab in &mut saved.projects[0].tabs {
                tab.jar_program = None;
            }
            let _blocked = Blocked::claims();
            let mut app = copied(dir.path(), &saved);
            let shown = says_it_is_a_copys(&mut app);
            assert!(shown.contains("^a R can't start this tab"), "{shown}");
            let mut runs = Some(runs);
            for ended in [false, true] {
                if ended {
                    ends(runs.take().unwrap(), first);
                }
                let said = restarts(&mut app);
                assert!(said.contains("nothing shows whether"), "{said}");
                assert!(said.contains("`spyc -r`"), "{said}");
                says_it_is_a_copys(&mut app);
                assert_eq!(starts(dir.path()), [first], "{said}");
            }
        });
    }
}

/// The original's program has ended and left a child that runs: the copy
/// starts nothing beside that. Once it has gone, `^a R` starts the tab.
#[test]
fn a_copy_starts_nothing_beside_what_the_originals_program_left() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let child_at = dir.path().join("child");
        let program = format!(
            "sh -c '(trap \"\" HUP TERM; exec tail -f /dev/null) & echo $! > {}; echo $$ >> {}; exec cat'",
            child_at.display(),
            dir.path().join("pid").display()
        );
        let (runs_on, saved) = crashed_with(dir.path(), &program);
        let first = runs_on.program;
        let child = std::fs::read_to_string(&child_at).unwrap();
        let child: i32 = child.trim().parse().unwrap();
        let _ends = Ends(vec![child]);
        let _blocked = Blocked::claims();
        let mut app = copied(dir.path(), &saved);
        end_it(first);
        assert!(runs(child), "premise: it outlived the program");
        let said = restarts(&mut app);
        assert!(said.contains("left may still run"), "{said}");
        says_it_is_a_copys(&mut app);
        assert_eq!(starts(dir.path()), [first], "{said}");
        end_it(child);
        let said = restarts(&mut app);
        eventually("^a R started it", || starts(dir.path()).len() > 1);
        assert_eq!(starts(dir.path()).len(), 2, "{said}");
        end(&mut app);
        drop(runs_on);
    });
}

/// A sessions folder the user made read-only takes no claim either.
#[test]
fn a_restore_from_a_read_only_sessions_folder_starts_no_second_agent() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (runs, saved) = crashed_with(dir.path(), &claude_in(dir.path()));
        let sessions = crate::state::sessions::sessions_dir().unwrap();
        let mode = |m| std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(m));
        mode(0o500).unwrap();
        let mut app = copied(dir.path(), &saved);
        says_it_is_a_copys(&mut app);
        mode(0o700).unwrap();
        assert_eq!(starts(dir.path()), [runs.program]);
    });
}
