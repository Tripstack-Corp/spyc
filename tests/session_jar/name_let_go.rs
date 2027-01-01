//! #2195: a session shut down lets its name go, or `spyc shutdown` says that
//! its jar still holds it.

use super::*;

/// A running session whose jar keeps its spyc's exit until an owner collects
/// it, however long that takes: such a jar ends only once someone does.
/// `extra` is added to the jar's environment.
fn session_kept_until_collected(dirs: &Dirs, extra: &[(&str, &Path)]) -> Jar {
    let socket = session_socket(dirs, NAME);
    let linger = Some(spyc_jar::cli::UNTIL_READ);
    let jar = Jar::start_lingering(dirs, socket, &[], extra, linger);
    keep_token(dirs, NAME);
    jar.wait_for_spyc();
    let spyc = spyc_of(&jar);
    let mcp = dirs.state.join(format!("spyc/mcp-{spyc}.sock"));
    eventually("spyc's MCP socket accepts", || {
        std::os::unix::net::UnixStream::connect(&mcp).is_ok()
    });
    jar
}

/// `spyc shutdown NAME -y`, which must succeed: what it said.
fn shut_down(dirs: &Dirs) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_spyc"))
        .args(["shutdown", NAME, "-y"])
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(dirs.env())
        .stdin(Stdio::null())
        .fork_output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Whether no jar holds the session's name: a jar that ends removes its lock
/// file, and one killed leaves it free.
fn name_is_free(jar: &Jar) -> bool {
    spyc_jar::lock::state(&jar.socket) != spyc_jar::lock::LockState::Held
}

/// #2195: a session shut down leaves its name free. Its jar ends with it,
/// rather than hold the name for as long as it keeps an exit no one comes
/// for, which would send the next session of that name to another. When
/// `spyc shutdown` returns the name is free, or it says the jar holds it
/// yet.
#[test]
fn a_session_shut_down_lets_its_name_go() {
    let dirs = Dirs::new();
    let jar = session_kept_until_collected(&dirs, &[]);
    assert!(!name_is_free(&jar), "premise: its jar holds the name");
    let said = shut_down(&dirs);
    assert!(
        name_is_free(&jar) || said.contains("the name is still in use"),
        "the session's jar holds its name past the shutdown, and nothing says so: {said}"
    );
    eventually("the ended session's jar lets its name go", || {
        name_is_free(&jar)
    });
}

/// #2195: `spyc shutdown` never says the name is free while the jar holds it.
/// The jar here has heard that its exit was collected, and stands before it
/// acts on that (a debug build's `exit-ack-heard` pause point).
#[test]
fn a_shutdown_whose_jar_hasnt_ended_says_it_holds_the_name() {
    let dirs = Dirs::new();
    let pause = dirs.root.path().join("pause");
    std::fs::create_dir(&pause).unwrap();
    let fifo = pause.join("exit-ack-heard");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo");
    let jar = session_kept_until_collected(
        &dirs,
        &[
            ("SPYC_JAR_PAUSE", Path::new("exit-ack-heard")),
            ("SPYC_JAR_PAUSE_DIR", &pause),
        ],
    );
    let said = shut_down(&dirs);
    assert!(!name_is_free(&jar), "premise: its jar stands at the point");
    assert!(
        said.contains("the name is still in use"),
        "its jar holds the name, and nothing says so: {said}"
    );
    let gate = spyc_jar::pause::Gate::open_now(&fifo).expect("the jar at the point");
    drop(gate);
    eventually("the ended session's jar lets its name go", || {
        name_is_free(&jar)
    });
}

/// #2195: a jar slow to keep its spyc's exit, its spyc gone, is waited for: the
/// exit is collected once it is there, and the name goes. A shutdown that asked
/// for it too soon would give up first, and leave the name to a jar that keeps
/// its exit for ever. The jar stands between its record's line and the exit it
/// keeps (`program-noted`).
#[test]
fn a_shutdown_waits_for_a_jar_slow_to_keep_the_exit() {
    let dirs = Dirs::new();
    let pause = dirs.root.path().join("pause");
    std::fs::create_dir(&pause).unwrap();
    own_jar::fifo(&pause, "program-noted");
    let jar = session_kept_until_collected(
        &dirs,
        &[
            ("SPYC_JAR_PAUSE", Path::new("program-noted")),
            ("SPYC_JAR_PAUSE_DIR", &pause),
        ],
    );
    let gate = {
        let fifo = pause.join("program-noted");
        std::thread::spawn(move || {
            let held = held_at(fifo);
            // A hold, not a verdict: longer than a shutdown that asks at once
            // waits for the exit.
            std::thread::sleep(Duration::from_secs(7));
            drop(held);
        })
    };
    let said = shut_down(&dirs);
    gate.join().unwrap();
    assert!(said.contains("has shut down"), "{said}");
    eventually("the ended session's jar lets its name go", || {
        name_is_free(&jar)
    });
}

/// #2195: a session shut down with a terminal attached lets its name go too:
/// that terminal owns the jar, and collects the exit itself.
#[test]
fn a_session_shut_down_under_a_terminal_lets_its_name_go() {
    let dirs = Dirs::new();
    let jar = session_kept_until_collected(&dirs, &[]);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    let said = shut_down(&dirs);
    assert!(said.contains("has shut down"), "{said}");
    let status = term.exit();
    assert!(
        status.success(),
        "the terminal didn't end with its session: {status:?}, {:?}",
        term.text()
    );
    patience::until_seen(
        "the ended session's jar lets its name go",
        Duration::from_millis(50),
        || name_is_free(&jar),
        || {
            let jar = spyc_jar::client::describe(&jar.socket);
            format!(
                "the jar says {jar:?}; the terminal showed {:?}",
                term.text()
            )
        },
    );
}
