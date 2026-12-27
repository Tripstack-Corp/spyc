//! What `spyc attach` says when it ends before it attaches, the session and
//! the terminal attached to it left be.

use super::*;

/// #2194: `spyc attach` with no terminal, as `ssh HOST spyc attach` runs it,
/// says that it needs one and how to give it one, and leaves the terminal
/// attached to the session be.
#[test]
fn spyc_attach_with_no_terminal_says_so_and_takes_nothing_over() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let mut desk = Attached::start(&dirs, &["attach", NAME]);
    desk.wait_drawn(NAME);
    let out = Command::new(env!("CARGO_BIN_EXE_spyc"))
        .args(["attach", NAME])
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(dirs.env())
        .stdin(Stdio::null())
        .fork_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{out:?}");
    assert!(
        said.contains("needs a terminal") && said.contains("`ssh -t HOST spyc attach`"),
        "{said}"
    );
    assert!(
        desk.child.try_wait().unwrap().is_none(),
        "the terminal attached was let go: {:?}",
        desk.text()
    );
    assert_eq!(
        jar.described("owner_pid"),
        desk.child.process_id().map(|p| p.to_string())
    );
    desk.quit_spyc();
}

/// A session whose token is gone while it runs, as one that quits deletes it
/// before it ends: `spyc attach` says it may be quitting and what to do.
#[test]
fn spyc_attach_says_a_session_without_a_token_may_be_quitting() {
    let dirs = Dirs::new();
    let _jar = session(&dirs, NAME);
    let socket = session_socket(&dirs, NAME);
    let token = (dirs.state.join("spyc/jar-tokens")).join(socket.file_stem().unwrap());
    std::fs::remove_file(&token).expect("premise: the session's token is kept there");
    let out = Command::new(env!("CARGO_BIN_EXE_spyc"))
        .arg("attach")
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(dirs.env())
        .stdin(Stdio::null())
        .fork_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{out:?}");
    assert!(
        said.contains("is quitting, or its token was deleted")
            && said.contains("again in a moment"),
        "{said}"
    );
}

/// #2617: of two `spyc attach`es at once, the one whose session another
/// terminal took as it connected says so, and what takes it over.
#[test]
fn the_loser_of_an_attach_race_says_who_won_and_how_to_take_it_over() {
    let dirs = Dirs::new();
    let _jar = session(&dirs, NAME);
    let pause = dirs.root.path().join("pause");
    std::fs::create_dir(&pause).unwrap();
    own_jar::fifo(&pause, "attach.connects");
    let mut loser = Attached::start_env(
        &dirs,
        &["attach", NAME],
        &[
            ("SPYC_PAUSE", Path::new("attach.connects")),
            ("SPYC_PAUSE_DIR", &pause),
        ],
    );
    let held = held_at(pause.join("attach.connects"));
    let mut winner = Attached::start(&dirs, &["attach", NAME]);
    winner.wait_drawn(NAME);
    drop(held);
    let ended = loser.exit();
    let said = loser.text();
    assert!(!ended.success(), "{said}");
    assert!(
        said.contains("another terminal attached")
            && said.contains(&format!("`spyc attach -d {NAME}` takes it from there")),
        "{said}"
    );
    winner.quit_spyc();
}
