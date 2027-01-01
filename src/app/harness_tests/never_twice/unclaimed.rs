//! A session restored as a copy because no claim on it could be made, its
//! state folder one spyc can't write to (#2476): its programs may run on in
//! their jars with no spyc at all, so nothing the copy does starts one beside
//! them, whether the folder can be written to by then or not. Nor does it
//! offer a way to end them: they are the original's.

use super::super::jar_orphans::{drawn, look, offering, takes_the_offer, typed};
use super::super::sessions_elsewhere::unstarted;
use super::survivors::end_it;
use super::*;
use crate::state::sessions::{Manifest, elsewhere};

/// The folder the claims are in, blocked as in a state folder spyc can't
/// write to until this is dropped.
pub(super) struct Blocked(PathBuf);

impl Blocked {
    pub(super) fn claims() -> Self {
        let sessions = crate::state::sessions::sessions_dir().expect("a sessions directory");
        let claims = sessions.join("claims");
        // Claims made before are set aside, back when this is dropped.
        let _ = std::fs::rename(&claims, claims.with_extension("aside"));
        std::fs::write(&claims, "not a directory").expect("block the claims directory");
        Self(claims)
    }
}

impl Drop for Blocked {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::rename(self.0.with_extension("aside"), &self.0);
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
            "some tabs weren't started, as the originals may still run",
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
            assert!(shown.contains("couldn't claim the session"), "{shown}");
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

/// The copy's codex, which names no conversation, as another spyc has the
/// original again, its codex in the same directory: the tab keeps the
/// original's program, so `^a R` starts nothing beside it, and it isn't
/// counted among the tabs that start fresh. Once that has ended, `^a R`
/// starts it.
#[test]
fn a_copys_codex_starts_nothing_beside_an_original_that_runs_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let noting = dir.path().join("pid");
        let body = format!("echo $$ >> '{}'\nexec cat\n", noting.display());
        let codex = super::super::jar_start::script(&bin, "codex", &body);
        let (runs, mut saved) = crashed_with(dir.path(), &codex.display().to_string());
        let first = runs.program;
        let tab = &mut saved.projects[0].tabs[0];
        tab.codex_home = Some(dir.path().to_path_buf());
        tab.codex_home_unresolved = false;
        assert_eq!(tab.agent_session_id, None, "premise: it names none");
        crate::state::sessions::save_session(&saved).unwrap();
        let blocked = Blocked::claims();
        let mut app = copied(dir.path(), &saved);
        says_it_is_a_copys(&mut app);
        drop(blocked);
        let mut copy = app.build_manifest();
        left_by_a_gone_spyc(&mut copy);
        crate::state::sessions::save_session(&copy).unwrap();
        let other = std::os::unix::process::parent_id();
        saved.pid = Some(other);
        saved.process_started = Some(super::super::manifest_v2::started_at(other));
        crate::state::sessions::save_session(&saved).unwrap();
        assert!(saved.running(), "premise: another spyc has the original");

        let mut next = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        next.restore_session(&copy);
        let restored = next.flash_text().unwrap_or_default().to_owned();
        settles(&mut next);
        let said = restarts(&mut next);
        assert_eq!(starts(dir.path()), [first], "{said}");
        assert!(said.contains(&format!("pid {first}")), "{said}");
        says_it_is_a_copys(&mut next);
        assert!(!restored.contains("start fresh"), "{restored}");

        ends(runs, first);
        let said = restarts(&mut next);
        eventually("^a R started it", || starts(dir.path()).len() > 1);
        assert_eq!(starts(dir.path()).len(), 2, "{said}");
        end(&mut next);
    });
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
        // The child ignores the hangup from its first moment.
        let program = format!(
            "sh -c 'trap \"\" HUP TERM; tail -f /dev/null & echo $! > {}; trap - HUP TERM; echo $$ >> {}; exec cat'",
            child_at.display(),
            dir.path().join("pid").display()
        );
        let (runs_on, saved) = crashed_with(dir.path(), &program);
        let first = runs_on.program;
        let child = std::fs::read_to_string(&child_at).unwrap();
        let child: i32 = child.trim().parse().unwrap();
        let _ends = EndsNamedIn(child_at);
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

/// [`crashed_with`], and a task's jar the crash left too: what runs, the
/// session as saved, and its tab's jar and its task's.
fn crashed_with_a_task(dir: &Path) -> ([Ended; 2], Manifest, [PathBuf; 2]) {
    let (tab, mut saved) = crashed_with(dir, &marking(dir));
    let beside = dir.join("task");
    std::fs::create_dir(&beside).unwrap();
    let mut app = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    let (program, socket) = tab_noting_its_pid(&mut app, &beside, &marking(&beside));
    let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
    crash_away(&mut app, &socket);
    let task = Ended {
        jar: rustix::process::Pid::from_raw(jar).unwrap(),
        program,
    };
    saved.name = "SAGE_OAK".into();
    saved.tasks = vec![crate::state::sessions::SavedTask {
        title: "watch".into(),
        cmd_display: "watch".into(),
        jar_socket: socket.clone(),
    }];
    crate::state::sessions::save_session(&saved).unwrap();
    let of_tab = saved.projects[0].tabs[0].jar_socket.clone().unwrap();
    ([tab, task], saved, [of_tab, socket])
}

/// The look for jars no spyc owns, made and landed, offers neither to
/// restore nor to discard one, though the original's have no owner, and
/// `app` never says it holds them.
fn leaves_the_originals(app: &mut App, jars: &[PathBuf; 2], when: &str) {
    look(app);
    let asked = asked(app);
    assert!(!offering(app), "{when}, it offers the original's: {asked}");
    for jar in jars {
        assert!(owner_none(jar), "{when}: {}", described(jar));
    }
    assert_eq!(app.holds_jars(jars), [false, false], "{when}");
}

/// What the pop-up up now asks.
fn asked(app: &App) -> String {
    match &app.state.mode {
        Mode::Prompting(p) => p.prefix.clone(),
        Mode::Normal => String::new(),
    }
}

/// The original's jars have no owner, so a copy's own look for such jars
/// finds them: it offers none, a tab's or a task's, not after a crash of the
/// copy, a `^d` or an `:upgrade` either, whose new spyc knows the original
/// by the program its held tab names. The original takes them back.
#[test]
fn a_copys_look_leaves_the_jars_its_original_names() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (_runs, saved, jars) = crashed_with_a_task(dir.path());
        let blocked = Blocked::claims();
        let mut app = copied(dir.path(), &saved);
        leaves_the_originals(&mut app, &jars, "just made");
        drop(blocked);
        let mut copy = app.build_manifest();
        for handed_over in [false, true] {
            if handed_over {
                (copy.pid, copy.process_started) = (None, None);
            } else {
                left_by_a_gone_spyc(&mut copy);
            }
            crate::state::sessions::save_session(&copy).unwrap();
            let mut next = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            next.restore_session(&copy);
            settles(&mut next);
            let when = if handed_over {
                "handed over"
            } else {
                "crashed"
            };
            leaves_the_originals(&mut next, &jars, when);
        }

        let mut back = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        back.restore_session(&saved);
        settles(&mut back);
        assert_eq!(back.state.session_id, Some(saved.id), "a copy again");
        assert_eq!(back.holds_jars(&jars), [true, true]);
        assert_eq!(starts(dir.path()).len(), 1);
    });
}

/// A restore another spyc's claim beat is a copy of what that spyc is taking:
/// until its save, the record names no running spyc, and the copy's look
/// leaves its jars alone.
#[test]
fn a_copy_of_a_session_claimed_first_leaves_its_jars() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (_runs, saved, jars) = crashed_with_a_task(dir.path());
        let taker = elsewhere::taker_on("other-host", 1);
        elsewhere::claim_left(saved.id, &taker);
        let mut app = copied(dir.path(), &saved);
        leaves_the_originals(&mut app, &jars, "claimed first");
        end(&mut app);
    });
}

/// A spyc that nothing tells of the original offers its jars as any no spyc
/// owns. It says which session's each is, where it offers them, where it asks
/// whether to end them, and as it takes them back.
#[test]
fn a_jar_offered_by_hand_is_named_by_the_session_that_lists_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (_runs, _saved, jars) = crashed_with_a_task(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        assert!(offering(&app), "premise: it offers them");
        let offer = asked(&app);
        assert_eq!(offer.matches(" of session SAGE_OAK").count(), 2, "{offer}");

        drawn(&mut app);
        typed(&mut app, 'd');
        eventually("`d` asks", || {
            app.apply_orphan_jars();
            !offering(&app)
        });
        let question = asked(&app);
        assert_eq!(
            question.matches(" of session SAGE_OAK").count(),
            2,
            "{question}"
        );
        drawn(&mut app);
        typed(&mut app, 'n');

        assert!(offering(&app), "premise: back at the offer");
        drawn(&mut app);
        takes_the_offer(&mut app);
        assert_eq!(
            app.flash_text(),
            Some("jars: taking back 2 no spyc owned, of session SAGE_OAK")
        );
        eventually("it has them", || {
            app.apply_pane_starts();
            jars.iter()
                .all(|j| jar_says(j, "owner").is_some_and(|o| !o.starts_with("none")))
        });
        end(&mut app);
    });
}
