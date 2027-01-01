//! `:detach project` (`app::project_move`): what it refuses, that a project
//! it can't save stays where it is, and the session it saves for the project
//! it moves. The move itself, through real jars, is `tests/jar_adopt.rs`'s.

use std::path::PathBuf;
use std::time::Instant;

use super::jar_start::short_dir;
use super::project_tabs::{agent_tab_in, report_at};
use super::*;
use crate::pane::AgentActivity;
use crate::state::scope_registry::{ScopeClaim, ScopeIntent};

/// `xproj` in view and `yproj` beside it, the state directory the test's.
fn with_two(test: impl FnOnce(&mut App, [state::ProjectId; 2], &[PathBuf; 2], &std::path::Path)) {
    let tmp = short_dir();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let state_dir = base.join("state");
    let homes = [base.join("xproj"), base.join("yproj")];
    for d in std::iter::once(&state_dir).chain(&homes) {
        std::fs::create_dir_all(d).unwrap();
    }
    crate::state::with_state_root(&state_dir, || {
        let mut app = App::test_app_in_jars(homes[0].clone(), &tmp);
        let x = app.state.active;
        app.ready_test_project(x, &homes[0]);
        let y = app.add_test_project(&homes[1]);
        app.make_active(x);
        test(&mut app, [x, y], &homes, &state_dir);
    });
}

fn claim(app: &mut App, id: u64, owner: String, path: &str) {
    app.state.scope_registry.push(ScopeClaim {
        id,
        owner,
        owner_label: "claude".into(),
        paths: vec![path.into()],
        intent: ScopeIntent::Editing,
        pr: None,
        note: None,
        claimed_at_secs: 0,
    });
}

fn claim_owner(app: &mut App, project: state::ProjectId) -> String {
    app.as_project(project, |app| {
        app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0]
            .info
            .claim_owner
            .clone()
    })
}

fn saved_files(state: &std::path::Path) -> usize {
    std::fs::read_dir(state.join("sessions")).map_or(0, Iterator::count)
}

#[test]
fn the_only_project_open_isnt_detached() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app(std::fs::canonicalize(tmp.path()).unwrap());
        app.detach_project("");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("it's the only one open"), "{flash}");
        assert_eq!(app.state.open_projects().count(), 1);
        assert_eq!(saved_files(&tmp.path().join("state")), 0);
    });
}

#[test]
fn a_project_named_by_no_open_one_isnt_detached() {
    with_two(|app, _, _, state| {
        app.detach_project("nope");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("no open project is named nope"), "{flash}");
        assert_eq!(app.state.open_projects().count(), 2);
        assert_eq!(saved_files(state), 0);
    });
}

#[test]
fn a_detach_is_refused_while_a_tab_of_the_project_runs_outside_a_jar() {
    with_two(|app, [x, _], homes, state| {
        app.open_tab_outside_a_jar("cat", &homes[0]);
        app.detach_project("xproj");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("outside a jar"), "{flash}");
        assert!(app.state.has_project(x));
        assert_eq!(saved_files(state), 0);
    });
}

/// Nothing is let go before the moved project is saved, so one that can't be
/// saved stays, in view, with its claims.
#[test]
fn a_project_that_cant_be_saved_stays_where_it_is() {
    with_two(|app, [x, _], _, state| {
        claim(app, 1, "x-owner".into(), "src/x.rs");
        std::fs::write(state.join("sessions"), "in the way").unwrap();
        app.detach_project("");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("wasn't saved, so it stays"), "{flash}");
        assert_eq!(app.state.active, x, "the user was moved off it");
        assert_eq!(app.state.open_projects().count(), 2);
        assert_eq!(app.state.scope_registry.len(), 1);
    });
}

/// The spyc that takes a moved project reads the list of visited folders as it
/// starts, so the folder entered last is in it before anything is saved for
/// that spyc.
#[test]
fn a_folder_entered_last_is_written_before_a_project_moves() {
    with_two(|app, _, homes, state| {
        let deep = homes[0].join("0deep");
        std::fs::create_dir(&deep).unwrap();
        app.state.chdir(&deep).unwrap();
        std::fs::write(state.join("sessions"), "in the way").unwrap();
        app.detach_project("");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("wasn't saved, so it stays"), "{flash}");
        assert_eq!(crate::state::Frecency::load().search("0deep"), [deep]);
    });
}

/// As before a project moves, so before a tab does.
#[test]
fn a_folder_entered_last_is_written_before_a_tab_moves() {
    with_two(|app, _, homes, state| {
        let deep = homes[0].join("0deep");
        std::fs::create_dir(&deep).unwrap();
        app.state.chdir(&deep).unwrap();
        assert!(app.open_landed_tab_in("cat", &homes[0]));
        std::fs::write(state.join("sessions"), "in the way").unwrap();
        app.detach_tab("");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("wasn't saved, so it stays"), "{flash}");
        assert_eq!(crate::state::Frecency::load().search("0deep"), [deep]);
    });
}

/// Issue #1567: a detach checks its new session's socket in the sessions
/// directory spyc runs with (`Runtime::sessions_dir`, which `:name` uses),
/// never one the environment names: here one too long for a socket, so the
/// detach is refused before anything is saved. It used to read
/// `XDG_RUNTIME_DIR`, and so failed this file's tests wherever that is long.
#[test]
fn a_detach_names_its_session_for_the_sessions_directory_spyc_runs_with() {
    with_two(|app, [x, _], _, state| {
        app.runtime.sessions_dir = Some(PathBuf::from("/tmp").join("d".repeat(120)));
        app.detach_project("");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("too long a session name"), "{flash}");
        assert_eq!(app.state.active, x, "the user was moved off it");
        assert_eq!(saved_files(state), 0, "nothing is saved");
    });
}

/// The moved project's session: that project alone, no running spyc's, with
/// its tabs' last reports and their claims, and none of another project's.
#[test]
fn the_moved_session_holds_the_project_its_claims_and_its_agents_reports() {
    with_two(|app, [x, y], homes, _| {
        let moving = agent_tab_in(app, x, &homes[0], "claude");
        agent_tab_in(app, y, &homes[1], "claude");
        report_at(app, x, 0, AgentActivity::Blocked, Instant::now());
        let (mine, theirs) = (claim_owner(app, x), claim_owner(app, y));
        claim(app, 1, mine, "src/x.rs");
        claim(app, 2, theirs, "src/y.rs");
        app.state.session_id = Some(77);
        let manifest = app.moved_manifest(x, "MOVED_NAME");
        assert_ne!(manifest.id, 77, "saved over this spyc's own file");
        assert_eq!(manifest.name, "MOVED_NAME");
        assert_eq!(manifest.pid, None, "a running spyc's session isn't taken");
        let [project] = manifest.projects.as_slice() else {
            panic!("{:?}", manifest.projects);
        };
        assert_eq!(project.anchor(), homes[0].as_path());
        assert_eq!(project.tabs[0].pane_id, moving);
        assert_eq!(
            project.tabs[0].live.as_ref().map(|l| l.status.as_str()),
            Some("blocked")
        );
        let claims: Vec<_> = manifest.scope_claims.iter().map(|c| c.id).collect();
        assert_eq!(claims, [1]);
    });
}

/// #1732: a spyc never starts going by a running session's name or address.
/// One that did took `:attach project NAME` of that session for its own and
/// refused it ("NAME is this session"), and `tests/handover_faults.rs`'s
/// `take_removed`, which attached a session whose name its taker drew too,
/// waited past its hang guard for a fault that never came.
#[test]
fn a_spyc_never_starts_with_a_running_sessions_name() {
    let root = tempfile::tempdir().unwrap();
    let name = crate::state::with_state_root(root.path(), || {
        use std::os::unix::fs::DirBuilderExt;
        let dir = root.path().join("spyc").join("sessions");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .unwrap();
        let live = |address: &str| {
            std::os::unix::net::UnixListener::bind(dir.join(format!("{address}.sock"))).unwrap()
        };
        let (_clove, _anise) = (live("CLOVE_TARRAGON"), live("ANISE"));
        crate::pane::jar::session::write_name(&dir.join("ANISE.sock"), "GENERAL_WORK").unwrap();
        crate::state::session_names::FORCED.with(|f| {
            f.borrow_mut().extend(
                ["CLOVE_TARRAGON", "GENERAL_WORK", "ANISE", "GINGER_MACE"].map(String::from),
            );
        });
        let name = crate::app::bootstrap::launch_name(&dir).name().to_string();
        crate::state::session_names::FORCED.with(|f| f.borrow_mut().clear());
        name
    });
    assert_eq!(
        name, "GINGER_MACE",
        "a spyc started going by a running session's name"
    );
}

/// #1732: a running session's jar holds its lock, and the lock is what a
/// launch reads; a dead session's name, its lock free, can be drawn again. A
/// launch lists the sessions by their sockets: the running one starts with
/// the plain jar, and is listed once its start returns (#2021). It passes
/// without the start's wait for its jar's socket too, so it is no red for
/// that wait;
/// `session::tests::a_start_whose_jar_holds_its_lock_before_binding_is_not_refused_as_taken`
/// is.
#[test]
fn a_launch_reads_a_sessions_lock_and_draws_a_dead_ones_name_again() {
    let dir = crate::pane::jar::test_dir::TestDir::new("jln");
    let socket = crate::pane::jar::session::start(
        Some(test_place(dir.path())),
        "CLOVE_TARRAGON",
        vec!["sleep".into(), "300".into()],
        dir.path(),
        (24, 80),
    )
    .expect("a session jar starts");
    let sessions = socket.parent().unwrap().to_path_buf();
    assert!(
        crate::pane::jar::place::sockets_in(&sessions).is_ok_and(|s| s.contains(&socket)),
        "a session's start returned before its jar's socket was listed"
    );
    assert_eq!(
        spyc_jar::lock::state(&socket),
        spyc_jar::lock::LockState::Held,
        "premise: the running session's jar holds its lock"
    );
    // A session that ended: its socket and lock file left, the lock free.
    // Something still listens there, so a connect would call it running:
    // only its lock says it has gone.
    let dead = sessions.join("SAGE_MACE.sock");
    let _listening = std::os::unix::net::UnixListener::bind(&dead).unwrap();
    std::fs::write(spyc_jar::lock::path(&dead), "").unwrap();
    assert_eq!(
        spyc_jar::lock::state(&dead),
        spyc_jar::lock::LockState::Free,
        "premise: the dead session's lock is free"
    );
    let draw = |names: &[&str]| {
        crate::state::session_names::FORCED.with(|f| {
            f.borrow_mut()
                .extend(names.iter().map(|n| (*n).to_string()));
        });
        let name = crate::app::bootstrap::launch_name(&sessions)
            .name()
            .to_string();
        crate::state::session_names::FORCED.with(|f| f.borrow_mut().clear());
        name
    };
    let past_the_live = draw(&["CLOVE_TARRAGON", "GINGER_MACE"]);
    let the_dead = draw(&["SAGE_MACE", "GINGER_MACE"]);
    assert_eq!(
        past_the_live, "GINGER_MACE",
        "a running session's name, by its lock"
    );
    assert_eq!(
        the_dead, "SAGE_MACE",
        "a dead session's name isn't drawn again"
    );
}

/// #1742: a plain spyc that goes by the name of a session another spyc
/// bound first runs in no session jar, so `:attach project NAME` takes that
/// session, never this spyc, for the one it means.
#[test]
fn a_plain_spyc_named_as_a_running_session_takes_it_for_another() {
    with_two(|app, _, _, _| {
        let dir = crate::pane::jar::test_dir::TestDir::new("jpn");
        let binary = std::env::current_exe()
            .unwrap()
            .ancestors()
            .skip(1)
            .map(|d| d.join("spyc-jar"))
            .find(|j| j.is_file())
            .expect("a built spyc-jar: make test builds it");
        let place = crate::pane::jar::Place {
            binary: crate::pane::jar::warmed(binary),
            dirs: vec![dir.path().join("spyc"), dir.path().join("spyc").join("s")],
            tokens: dir.path().join("tokens"),
            hold: crate::pane::jar::place::HOLD,
            repaint_hold: std::time::Duration::from_secs(2),
        };
        let socket = crate::pane::jar::session::start(
            Some(place),
            "SAME_NAME",
            vec!["sleep".into(), "300".into()],
            dir.path(),
            (24, 80),
        )
        .expect("a session jar starts");
        let again = crate::pane::jar::session::start(
            Some(crate::pane::jar::Place {
                binary: crate::pane::jar::warmed(
                    std::env::current_exe()
                        .unwrap()
                        .ancestors()
                        .skip(1)
                        .map(|d| d.join("spyc-jar"))
                        .find(|j| j.is_file())
                        .unwrap(),
                ),
                dirs: vec![dir.path().join("spyc"), dir.path().join("spyc").join("s")],
                tokens: dir.path().join("tokens"),
                hold: crate::pane::jar::place::HOLD,
                repaint_hold: std::time::Duration::from_secs(2),
            }),
            "SAME_NAME",
            vec!["sleep".into(), "300".into()],
            dir.path(),
            (24, 80),
        );
        assert!(
            again
                .as_ref()
                .is_err_and(anyhow::Error::is::<crate::pane::jar::session::NameTaken>),
            "a second jar at a bound name: {again:?}"
        );
        app.runtime.sessions_dir = Some(socket.parent().unwrap().to_path_buf());
        app.state.session_name = Some("SAME_NAME".into());
        assert!(app.runtime.own_jar.is_none(), "premise: a plain spyc");
        super::super::project_move::cmd_attach(app, "project SAME_NAME");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(
            !flash.contains("is this session"),
            "another spyc's session taken for this one: {flash}"
        );
    });
}

/// A jar place in `dir`, its jar the `spyc-jar` built beside the tests.
fn test_place(dir: &std::path::Path) -> crate::pane::jar::Place {
    let binary = std::env::current_exe()
        .unwrap()
        .ancestors()
        .skip(1)
        .map(|d| d.join("spyc-jar"))
        .find(|j| j.is_file())
        .expect("a built spyc-jar: make test builds it");
    crate::pane::jar::Place {
        binary: crate::pane::jar::warmed(binary),
        dirs: vec![dir.join("spyc"), dir.join("spyc").join("s")],
        tokens: dir.join("tokens"),
        hold: crate::pane::jar::place::HOLD,
        repaint_hold: std::time::Duration::from_secs(2),
    }
}

/// #1742: a start is its own only when the jar bound at the name is the one
/// it started, by its pid; here a wrapper's child binds, as a starter that
/// skipped the start lock would. Refused as taken, the token file holds again
/// what it held before the start.
#[test]
fn a_start_whose_bound_jar_is_another_process_is_taken() {
    use crate::fork_lock::Fork as _;
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::pane::jar::test_dir::TestDir::new("jwr");
    let real = test_place(dir.path()).binary;
    let wrapper = dir.path().join("wrapped-jar");
    crate::fork_lock::write_program(
        &wrapper,
        // The start on a descriptor of its own: dash points a background
        // command's standard input at /dev/null before its redirections.
        format!(
            "#!/bin/sh\nexec 3<&0\n'{}' \"$@\" 0<&3 3<&- &\nwait\n",
            real.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let place = crate::pane::jar::Place {
        binary: wrapper,
        ..test_place(dir.path())
    };
    let tokens = dir.path().join("tokens");
    std::fs::create_dir_all(&tokens).unwrap();
    std::fs::set_permissions(&tokens, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(tokens.join("WRAPPED"), "the token before").unwrap();
    let cwd = dir.path().to_path_buf();
    let started = crate::pane::jar::session::start(
        Some(place),
        "WRAPPED",
        vec!["sleep".into(), "300".into()],
        &cwd,
        (24, 80),
    );
    let socket = dir.path().join("spyc/s/sessions/WRAPPED.sock");
    if let Ok(said) = crate::pane::jar::place::describe(&socket)
        && let Some((_, pid)) = said.iter().find(|(k, _)| k == "pid")
    {
        let _ = std::process::Command::new("kill").arg(pid).fork_status();
    }
    assert!(
        started
            .as_ref()
            .is_err_and(anyhow::Error::is::<crate::pane::jar::session::NameTaken>),
        "another process's jar taken for the start's own: {started:?}"
    );
    assert_eq!(
        std::fs::read_to_string(tokens.join("WRAPPED"))
            .ok()
            .as_deref(),
        Some("the token before"),
        "the token file doesn't hold what it held before the start"
    );
}

/// #1742: two session jars started at the same moment under one name. One
/// binds it; the other start is refused as taken, never told its own jar
/// started (its spyc would hand over and leave its tabs' jars to no one). The
/// token kept for the name admits a client to the jar that bound it.
#[test]
fn two_starts_at_once_under_one_name_bind_it_once() {
    use std::sync::{Arc, Barrier};
    let dir = crate::pane::jar::test_dir::TestDir::new("jtw");
    let barrier = Arc::new(Barrier::new(2));
    let starts: [_; 2] = std::array::from_fn(|_| {
        let (barrier, place, cwd) = (
            Arc::clone(&barrier),
            test_place(dir.path()),
            dir.path().to_path_buf(),
        );
        std::thread::spawn(move || {
            barrier.wait();
            crate::pane::jar::session::start(
                Some(place),
                "RACE_NAME",
                vec!["sleep".into(), "300".into()],
                &cwd,
                (24, 80),
            )
        })
    });
    let results: Vec<_> = starts.into_iter().map(|s| s.join().unwrap()).collect();
    let started: Vec<&std::path::PathBuf> =
        results.iter().filter_map(|r| r.as_ref().ok()).collect();
    let taken = results
        .iter()
        .filter(|r| {
            r.as_ref()
                .is_err_and(anyhow::Error::is::<crate::pane::jar::session::NameTaken>)
        })
        .count();
    assert_eq!(
        (started.len(), taken),
        (1, 1),
        "two starts at once: {results:?}"
    );
    let token = std::fs::read(dir.path().join("tokens").join("RACE_NAME")).expect("a token kept");
    let admitted = crate::pane::jar::place::connect(
        started[0],
        spyc_jar::proto::Role::Owner,
        std::time::Duration::from_secs(5),
        &token,
    );
    assert!(
        admitted.is_ok(),
        "the token kept is another jar's: {:?}",
        admitted.err()
    );
}

#[test]
fn attaching_this_sessions_own_projects_is_refused() {
    with_two(|app, _, _, _| {
        app.state.session_name = Some("OWN_NAME".into());
        super::super::project_move::cmd_attach(app, "project OWN_NAME");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("OWN_NAME is this session"), "{flash}");
        super::super::project_move::cmd_attach(app, "nonsense");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains(":attach project NAME"), "{flash}");
    });
}

/// `spyc/release` with a tab outside a jar: refused, nothing saved, spyc on.
#[test]
fn a_session_with_a_tab_outside_a_jar_isnt_released() {
    with_two(|app, _, homes, state| {
        app.open_tab_outside_a_jar("cat", &homes[0]);
        let answer = app.release_session(crate::mcp_cmd::ReleaseAnswer::written());
        assert!(
            matches!(&answer, crate::mcp_cmd::McpResponse::Error { message } if message.contains("outside a jar")),
            "{answer:?}"
        );
        assert!(!app.state.should_quit);
        assert_eq!(saved_files(state), 0);
    });
}

/// A released session is saved once, as no running spyc's, with its claims;
/// spyc quits, and saves nothing over it on the way.
#[test]
fn a_released_session_is_saved_once_for_the_spyc_that_takes_it() {
    with_two(|app, _, _, state| {
        app.state.session_name = Some("GIVEN_AWAY".into());
        claim(app, 1, String::new(), "src/x.rs");
        let answer = app.release_session(crate::mcp_cmd::ReleaseAnswer::written());
        let crate::mcp_cmd::McpResponse::Ok { message } = answer else {
            panic!("refused");
        };
        let id = serde_json::from_str::<serde_json::Value>(&message).unwrap()["session"]
            .as_u64()
            .unwrap();
        assert!(app.state.should_quit);
        let saved = crate::state::sessions::load_manifests();
        let [manifest] = saved.as_slice() else {
            panic!("{saved:?}");
        };
        assert_eq!((manifest.id, manifest.pid), (id, None));
        assert_eq!(manifest.projects.len(), 2);
        assert_eq!(manifest.scope_claims.len(), 1);
        let written = std::fs::read_dir(state.join("sessions"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let before = std::fs::read_to_string(&written).unwrap();
        app.save_session();
        assert_eq!(
            std::fs::read_to_string(&written).unwrap(),
            before,
            "saved over"
        );
        assert_eq!(saved_files(state), 1);
    });
}

/// #1943: a release with no word that its answer was written keeps the
/// session: spyc runs on, owning it, saved as its own again, and a later
/// quit hands nothing over.
#[test]
fn a_release_whose_answer_wasnt_written_keeps_the_session() {
    with_two(|app, _, _, _| {
        app.state.session_id = Some(1943);
        let (say, answer) = crate::mcp_cmd::ReleaseAnswer::new(None);
        let crate::mcp_cmd::McpResponse::Ok { .. } = app.release_session(answer) else {
            panic!("refused");
        };
        say.say(Err("its write failed: Broken pipe".into()));
        assert!(!app.let_released_jars_go(), "spyc went on to quit");
        assert!(!app.state.should_quit, "spyc quits");
        assert!(!app.runtime.released, "the session is still given away");
        assert!(
            app.runtime.release_on_quit.is_none(),
            "a quit hands it over"
        );
        let saved = crate::state::sessions::load_manifests();
        let [manifest] = saved.as_slice() else {
            panic!("{saved:?}");
        };
        assert_eq!(
            manifest.pid,
            Some(std::process::id()),
            "the session isn't saved as this spyc's again"
        );
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("wasn't confirmed"), "{flash}");
        assert!(app.let_released_jars_go(), "a later quit is held");
    });
}

/// A release the asking spyc has already given up on when the loop takes it
/// (the socket thread stopped waiting for the loop, told the asker so, and
/// ended): no answer can reach the asker, so spyc refuses it before it saves
/// anything, keeps the session, runs on, and says why.
#[test]
fn a_release_the_asker_gave_up_on_is_refused_and_saves_nothing() {
    with_two(|app, _, _, state| {
        let (say, answer) = crate::mcp_cmd::ReleaseAnswer::new(None);
        say.say(Err(
            "the spyc that asked was told: spyc didn't answer".into()
        ));
        let told = app.release_session(answer);
        assert!(
            matches!(&told, crate::mcp_cmd::McpResponse::Error { .. }),
            "a release no one waits for was taken: {told:?}"
        );
        let (say, answer) = crate::mcp_cmd::ReleaseAnswer::new(None);
        drop(say);
        let told = app.release_session(answer);
        assert!(
            matches!(&told, crate::mcp_cmd::McpResponse::Error { .. }),
            "a release whose socket thread ended was taken: {told:?}"
        );
        assert!(!app.state.should_quit, "spyc quits");
        assert!(!app.runtime.released, "the session is given away");
        assert_eq!(saved_files(state), 0, "the session was saved as released");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("wasn't confirmed"), "{flash}");
    });
}

/// A spyc that let its session go ends no program on its way out: they're
/// the other spyc's now.
#[test]
fn a_released_spycs_teardown_leaves_its_programs_running() {
    with_two(|app, [x, _], homes, _| {
        agent_tab_in(app, x, &homes[0], "claude");
        let pid = app.as_project(x, |app| {
            app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0]
                .pane
                .process_id()
                .unwrap()
        });
        app.runtime.released = true;
        app.run_teardown();
        let alive = |pid: u32| crate::running::runs(pid);
        assert!(alive(pid), "teardown ended the tab's program");
        app.runtime.released = false;
        app.run_teardown();
    });
}

/// Taking a released session: its projects open beside this spyc's, its
/// claims come too, one renumbered whose id a claim here has, and its file
/// goes once this session is saved.
#[test]
fn a_taken_session_opens_beside_this_one_and_its_file_goes() {
    with_two(|app, [x, y], homes, _| {
        let elsewhere = homes[0].parent().unwrap().join("zproj");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let z = app.add_test_project(&elsewhere);
        app.make_active(x);
        let given = app.moved_manifest(z, "GIVEN_AWAY");
        app.forget_project(z, "moved");
        let mut given = given;
        given.scope_claims.push(ScopeClaim {
            id: 7,
            owner: String::new(),
            owner_label: "claude".into(),
            paths: vec!["src/z.rs".into()],
            intent: ScopeIntent::Editing,
            pr: None,
            note: None,
            claimed_at_secs: 0,
        });
        crate::state::sessions::save_session_durably(&given).unwrap();
        claim(app, 7, String::new(), "src/here.rs");
        app.take_session("GIVEN_AWAY", &given);
        assert_eq!(app.state.open_projects().count(), 3);
        assert!(
            app.state.active != x && app.state.active != y,
            "the user isn't in it"
        );
        let ids: Vec<u64> = app.state.scope_registry.iter().map(|c| c.id).collect();
        assert_eq!(ids, [7, 8]);
        let names: Vec<String> = crate::state::sessions::load_manifests()
            .into_iter()
            .map(|m| m.name)
            .collect();
        assert!(!names.contains(&"GIVEN_AWAY".to_string()), "{names:?}");
    });
}

/// `:detach tab` refuses a tab outside a jar, and a number past the last
/// tab; nothing is saved and the tab stays.
#[test]
fn a_tab_outside_a_jar_or_past_the_last_isnt_detached() {
    with_two(|app, _, homes, state| {
        app.open_tab_outside_a_jar("cat", &homes[0]);
        app.detach_tab("");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("outside a jar"), "{flash}");
        app.detach_tab("2");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("no tab 2"), "{flash}");
        let tabs = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .map_or(0, crate::pane::PaneTabs::len);
        assert_eq!(tabs, 1);
        assert_eq!(saved_files(state), 0);
    });
}

/// The moved tab's session: a copy of its project holding that tab alone,
/// no running spyc's, with its last report and its claims, and none of
/// another tab's.
#[test]
fn the_moved_tab_session_holds_that_tab_alone_with_its_claims_and_report() {
    with_two(|app, [x, _], homes, _| {
        agent_tab_in(app, x, &homes[0], "claude");
        let moving = agent_tab_in(app, x, &homes[0], "claude");
        report_at(app, x, 1, AgentActivity::Blocked, Instant::now());
        let owners: Vec<String> = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .unwrap()
            .tabs()
            .iter()
            .map(|e| e.info.claim_owner.clone())
            .collect();
        claim(app, 1, owners[0].clone(), "src/stays.rs");
        claim(app, 2, owners[1].clone(), "src/moves.rs");
        let manifest = app
            .moved_tab_manifest(&moving, &owners[1], "TAB_NAME")
            .expect("the tab is saved");
        assert_eq!((manifest.name.as_str(), manifest.pid), ("TAB_NAME", None));
        let [project] = manifest.projects.as_slice() else {
            panic!("{:?}", manifest.projects);
        };
        assert_eq!(project.anchor(), homes[0].as_path());
        let ids: Vec<&str> = project.tabs.iter().map(|t| t.pane_id.as_str()).collect();
        assert_eq!(ids, [moving.as_str()]);
        assert_eq!(project.active_tab, 0);
        assert_eq!(
            project.tabs[0].live.as_ref().map(|l| l.status.as_str()),
            Some("blocked")
        );
        let claims: Vec<_> = manifest.scope_claims.iter().map(|c| c.id).collect();
        assert_eq!(claims, [2]);
    });
}

#[test]
fn attaching_this_sessions_own_tabs_is_refused() {
    with_two(|app, _, _, _| {
        app.state.session_name = Some("OWN_NAME".into());
        super::super::project_move::cmd_attach(app, "tab OWN_NAME");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(
            flash.contains("attach tab: OWN_NAME is this session"),
            "{flash}"
        );
        super::super::project_move::cmd_attach(app, "nonsense");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains(":attach tab NAME"), "{flash}");
    });
}

/// Taking a released session's tabs: they join the project in view after its
/// own, the pane gets the keys on the last, its claims come too, no project
/// opens, and its file goes once this session is saved.
#[test]
fn taken_tabs_join_the_project_in_view_and_their_file_goes() {
    with_two(|app, [x, _], homes, _| {
        agent_tab_in(app, x, &homes[0], "claude");
        let tab: crate::state::sessions::SavedTab = serde_json::from_value(serde_json::json!({
            "command": "cat", "label": "moved-cat", "cwd": homes[1]
        }))
        .unwrap();
        let mut project = app.closed_snapshot(x).project;
        project.tabs = vec![tab];
        let mut given = app.session_of(project, &std::collections::HashSet::new(), "GIVEN_TABS");
        given.scope_claims.push(ScopeClaim {
            id: 3,
            owner: String::new(),
            owner_label: "claude".into(),
            paths: vec!["src/t.rs".into()],
            intent: ScopeIntent::Editing,
            pr: None,
            note: None,
            claimed_at_secs: 0,
        });
        crate::state::sessions::save_session_durably(&given).unwrap();
        app.take_tabs("GIVEN_TABS", &given);
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(
            flash.contains("attached GIVEN_TABS's tabs: moved-cat"),
            "{flash}"
        );
        assert_eq!(app.state.open_projects().count(), 2, "a project opened");
        assert_eq!(app.state.active, x);
        let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
        let labels: Vec<&str> = tabs
            .tabs()
            .iter()
            .map(|e| e.info.label.as_given(crate::pane::tabs::AsGiven::ForTest))
            .collect();
        assert_eq!(labels, ["claude", "moved-cat"]);
        assert_eq!(tabs.active_index(), 1);
        assert!(app.state.pane_focused());
        assert!(app.state.scope_registry.iter().any(|c| c.id == 3));
        let names: Vec<String> = crate::state::sessions::load_manifests()
            .into_iter()
            .map(|m| m.name)
            .collect();
        assert!(!names.contains(&"GIVEN_TABS".to_string()), "{names:?}");
    });
}

/// `:attach project` and `:attach tab` start an agent whose conversation isn't
/// known fresh, its program having ended before its save could see it, and
/// their one message says so (#2680).
#[test]
fn a_taken_tab_whose_conversation_isnt_known_starts_fresh_and_says_so() {
    use super::restore_prompts::agent_tab;
    for tabs_only in [true, false] {
        with_two(|app, [x, _], homes, _| {
            let elsewhere = homes[0].parent().unwrap().join("zproj");
            std::fs::create_dir_all(&elsewhere).unwrap();
            let z = app.add_test_project(&elsewhere);
            let mut project = app.closed_snapshot(z).project;
            app.make_active(x);
            app.forget_project(z, "moved");
            project.tabs = ["codex", "zot"]
                .map(|agent| {
                    let program = fake_agent(&elsewhere, agent).display().to_string();
                    agent_tab(&elsewhere, agent, &program)
                })
                .to_vec();
            let given = app.session_of(project, &std::collections::HashSet::new(), "GIVEN");
            crate::state::sessions::save_session_durably(&given).unwrap();
            if tabs_only {
                app.take_tabs("GIVEN", &given);
            } else {
                app.take_session("GIVEN", &given);
            }
            let flash = app.flash_text().unwrap_or_default().to_owned();
            assert!(
                flash.contains("attached GIVEN's") && flash.contains("2 tab(s) start fresh"),
                "{flash}"
            );
            assert_eq!(agent_argv(&elsewhere, "codex"), ["--no-daemon"]);
            assert_eq!(agent_argv(&elsewhere, "zot"), Vec::<String>::new());
        });
    }
}
