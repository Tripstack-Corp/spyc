//! A new tab's jar that takes spyc's `hello` but never welcomes it (#1444):
//! spyc waits for it while it runs, never on time alone (#1473), and once it
//! ends, the tab says its jar was lost, since it may have started the
//! program, never that nothing was started. Only a jar that says it couldn't
//! start the program started nothing. The jar in the first tests is a stand-in
//! that only waits, and the test listens at the tab's socket for it.

use super::jar_start::{built_jar, eventually, jar_app, land, script, short_dir, tabs};
use super::*;
use spyc_jar::proto::{Msg, reason, write_msg};
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// The active tab's label, once it is marked ended.
fn ended_label(app: &mut App) -> String {
    let label = |app: &mut App| {
        tabs(app)
            .active_info()
            .label
            .as_given(crate::pane::tabs::AsGiven::ForTest)
            .to_owned()
    };
    eventually("the tab is marked ended", || {
        app.drain_pane_output();
        label(app).ends_with(']')
    });
    label(app)
}

/// The label of a new tab whose jar, a process that only waits, has `answer`
/// done to the connection that brought spyc's `hello`.
fn label_once(answer: impl FnOnce(&mut UnixStream, rustix::process::Pid)) -> String {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let began = dir.path().join("began");
        let jar = script(
            dir.path(),
            "silent-jar",
            &format!(
                "echo $$ > '{began}'\nexec tail -f /dev/null\n",
                began = began.display()
            ),
        );
        let mut app = jar_app(dir.path(), jar, Duration::from_secs(3));
        assert!(app.open_pane_tab_in("sh -c 'exec cat'", dir.path()));
        let id = tabs(&mut app).active_info().id.clone();
        let socket = app.runtime.jar_place.as_ref().unwrap().socket(&id);
        let mut pid = None;
        eventually("the jar began", || {
            pid = std::fs::read_to_string(&began)
                .ok()
                .and_then(|p| p.trim().parse::<i32>().ok());
            pid.is_some()
        });
        let listening = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let (mut hello, _) = listening.accept().unwrap();
        let jar = rustix::process::Pid::from_raw(pid.unwrap()).unwrap();
        answer(&mut hello, jar);
        land(&mut app);
        ended_label(&mut app)
    })
}

/// A jar that ends between a `hello` it took and its welcome isn't reported
/// as nothing started: the tab says the jar was lost.
#[test]
fn a_jar_that_ends_without_welcoming_spyc_is_said_lost_not_unstarted() {
    let label = label_once(|_, jar| {
        rustix::process::kill_process(jar, rustix::process::Signal::KILL).unwrap();
    });
    assert!(
        label.ends_with("[jar lost]"),
        "a jar that ended unwelcomed reads {label:?}"
    );
}

/// A refusal says that nothing ran only where it is the jar's own word that it
/// couldn't start the program: a jar that refuses for any other reason, one
/// spyc doesn't know among them, may run it for another.
#[test]
fn only_a_jars_word_that_it_couldnt_start_the_program_is_said_unstarted() {
    let label = |reason| {
        label_once(|hello, _| {
            let why = "the program didn't start: no".to_string();
            write_msg(hello, &Msg::Refused { reason, why }).unwrap();
        })
    };
    for other in [
        reason::WRONG_TOKEN,
        reason::OWNER_PRESENT,
        reason::UPGRADE_FAILED,
        999,
    ] {
        let label = label(other);
        assert!(label.ends_with("[jar lost]"), "reason {other}: {label:?}");
    }
    let label = label(reason::UNSPECIFIED);
    assert!(label.ends_with("[not started]"), "{label:?}");
}

/// A tab whose directory has gone by the time its jar starts the program: the
/// jar refuses the start, so the tab says that nothing was started, and why,
/// leaves nothing for a later session to look for, and `^a R` starts it once
/// the directory is back.
#[test]
fn a_start_refused_for_a_missing_directory_is_said_unstarted() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let gone = dir.path().join("gone");
        let mut app = jar_app(dir.path(), built_jar(), Duration::from_secs(10));
        assert!(app.open_pane_tab_in("sh -c 'exec cat'", &gone));
        land(&mut app);
        let label = ended_label(&mut app);
        // Its lines wrap anywhere.
        let squashed = |s: &str| s.split_whitespace().collect::<String>();
        let screen = tabs(&mut app)
            .active()
            .with_screen(crate::pane::engine::TerminalScreen::contents);
        let says = |words: &str| squashed(&screen).contains(&squashed(words));
        assert!(label.ends_with("[not started]"), "{label:?}: {screen}");
        assert!(says("^a R starts it again"), "{screen}");
        assert!(!says("can't be restarted"), "{screen}");
        assert!(
            says(&format!("{}, isn't there", gone.display())),
            "{screen}"
        );
        let tokens = &app.runtime.jar_place.as_ref().unwrap().tokens;
        assert_eq!(crate::pane::jar::start_mark::left_in(tokens), []);

        std::fs::create_dir(&gone).unwrap();
        app.restart_active_tab_now();
        land(&mut app);
        assert!(
            tabs(&mut app).active().process_id().is_some(),
            "the tab didn't start: {:?}",
            app.flash_text()
        );
        super::jar_start::end(&mut app);
    });
}

/// A `!` capture refused the same way says it wasn't started either.
#[test]
fn a_capture_refused_for_a_missing_directory_is_said_unstarted() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let gone = dir.path().join("gone");
        std::fs::create_dir(&gone).unwrap();
        let mut app = jar_app(&gone, built_jar(), Duration::from_secs(10));
        super::jar_start::jars_in(&mut app, dir.path(), built_jar(), Duration::from_secs(10));
        std::fs::remove_dir(&gone).unwrap();
        app.start_capture("cat", "cat", "cat");
        super::jar_captures::land(&mut app);
        let host = &mut app.runtime.pending_capture.as_mut().expect("it stays").host;
        let exit = host.child.wait().expect("a stand-in's exit");
        assert_eq!(
            exit.signal(),
            Some(crate::pane::jar::Lost::Unstarted.label())
        );
    });
}
