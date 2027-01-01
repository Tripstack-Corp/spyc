//! #2542: the way on `spyc attach` and `spyc shutdown` give when they end
//! with nothing done, in cases that need more than one session, or a spyc that
//! ended without a quit.

use super::*;

const TAB: &str = "[pane]\ntabs = [\"cat\"]\n";

/// What `spyc ARGS`, with no terminal, says as it fails.
fn refused(dirs: &Dirs, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_spyc"))
        .args(args)
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(dirs.env())
        .stdin(Stdio::null())
        .fork_output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn forget_token(dirs: &Dirs, name: &str) {
    std::fs::remove_file(dirs.state.join("spyc/jar-tokens").join(name))
        .expect("premise: the session's token is kept there");
}

/// The saved sessions' names but `but`, once there is one.
fn saved_name(dirs: &Dirs, but: Option<&str>) -> String {
    let mut found = None;
    eventually("the session to be saved", || {
        found = (saved_sessions::saved_names(&dirs.state).into_iter())
            .find(|n| Some(n.as_str()) != but);
        found.is_some()
    });
    found.expect("the wait saw it")
}

/// A terminal attached to the session [`NAME`], and a tab opened there that
/// the session's save lists.
fn with_a_tab(dirs: &Dirs) -> (Attached, EndTabJar) {
    let desk = Attached::start(dirs, &["attach", NAME]);
    desk.wait_drawn(NAME);
    let tab = tied::open_tab(dirs, &desk, "cat");
    eventually("the session to record its tab's jar", || {
        saved_sessions::saved_jar_socket(&dirs.state).as_ref() == Some(&tab.0)
    });
    (desk, tab)
}

/// A bare `spyc attach` would go to the other session, so a session that may
/// be quitting is named in what to do, by the name it goes by and not by its
/// address.
#[test]
fn a_session_with_no_token_beside_another_is_named_in_what_to_do() {
    let dirs = Dirs::new();
    let _quits = session(&dirs, NAME);
    let _other = session(&dirs, OTHER);
    let mut desk = Attached::start(&dirs, &["attach", NAME]);
    desk.wait_drawn(NAME);
    desk.type_keys(b":name TARRAGON\r");
    eventually("the session to go by its new name", || {
        refused(&dirs, &["attach", "NO_SUCH"]).contains("TARRAGON")
    });
    forget_token(&dirs, NAME);
    let said = refused(&dirs, &["attach", "TARRAGON"]);
    assert!(
        said.contains("`spyc attach TARRAGON` again in a moment") && !said.contains(NAME),
        "{said}"
    );
    desk.quit_spyc();
}

/// A running session whose token was deleted: `spyc attach` and `spyc
/// shutdown` each say what ends its spyc, and that leaves its tab's program
/// for `spyc -r`.
#[test]
fn a_running_session_whose_token_was_deleted_has_a_way_on() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let (mut desk, tab) = with_a_tab(&dirs);
    let program: u32 = described(&tab.0, "program_pid").unwrap().parse().unwrap();
    forget_token(&dirs, NAME);
    let spyc = spyc_of(&jar);
    for asked in [["attach", NAME], ["shutdown", NAME]] {
        let said = refused(&dirs, &asked);
        assert!(
            said.contains(&format!("`kill {spyc}`")) && said.contains("`spyc -r`"),
            "{asked:?}: {said}"
        );
    }
    send_signal(spyc, rustix::process::Signal::TERM);
    let _ = desk.exit();
    eventually("the session's spyc to end", || !runs(spyc));
    assert!(runs(program), "the tab's program ended with its spyc");
    eventually("`spyc attach` to say what brings it back", || {
        refused(&dirs, &["attach", NAME]).contains("still has programs running: `spyc -r`")
    });
}

/// A session shut down with a tab's jar that doesn't answer: nothing tells
/// whether that tab's program runs on, so `spyc shutdown` says that it may,
/// and fails.
#[test]
fn a_shutdown_that_cant_tell_whether_a_program_runs_on_fails() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let (mut desk, tab) = with_a_tab(&dirs);
    let tabs_jar: u32 = described(&tab.0, "pid").unwrap().parse().unwrap();
    let spyc = spyc_of(&jar);
    send_signal(tabs_jar, rustix::process::Signal::STOP);
    let said = refused(&dirs, &["shutdown", NAME, "-y"]);
    send_signal(tabs_jar, rustix::process::Signal::CONT);
    assert!(!runs(spyc), "premise: the session's spyc has ended");
    assert!(
        said.contains("may still run") && !said.contains("has shut down"),
        "{said}"
    );
    let _ = desk.exit();
}

/// The session asked for, open in another terminal, is said to be, and no
/// other is named for `spyc -r`.
#[test]
fn a_session_open_in_another_terminal_is_said_to_be() {
    let dirs = Dirs::new();
    std::fs::write(dirs.home.join(".spycrc.toml"), TAB).unwrap();
    let mut first = Attached::start(&dirs, &[]);
    let old = saved_name(&dirs, None);
    first.quit_spyc();
    let mut second = Attached::start(&dirs, &[]);
    let open = saved_name(&dirs, Some(&old));
    let said = refused(&dirs, &["attach", &open]);
    second.quit_spyc();
    assert!(
        said.contains(&format!("{open} is open in another terminal"))
            && said.contains(&format!("`spyc attach -d {open}`"))
            && !said.contains(&old),
        "{said}"
    );
}

/// A saved session asked for by name while another runs in the background is
/// `spyc -r`'s to restore.
#[test]
fn a_saved_session_asked_for_while_another_runs_has_a_way_on() {
    let dirs = Dirs::new();
    std::fs::write(dirs.home.join(".spycrc.toml"), TAB).unwrap();
    let mut first = Attached::start(&dirs, &[]);
    let old = saved_name(&dirs, None);
    first.quit_spyc();
    let _other = session(&dirs, OTHER);
    let said = refused(&dirs, &["attach", &old]);
    assert!(
        said.contains(OTHER)
            && said.contains(&format!("`spyc -r` restores the saved session {old}")),
        "{said}"
    );
}

/// `spyc -r` straight after a detached session's spyc crashed, its jar still
/// there with that spyc's exit, brings the session back under its own name.
#[test]
fn a_session_restored_straight_after_a_crash_keeps_its_name() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let jar = session(&dirs, NAME);
    let (mut desk, _tab) = with_a_tab(&dirs);
    // Detached: a terminal attached would take the exit, and the jar end.
    desk.type_keys(b"\x1c");
    // It looks, once detached, whether the session ended.
    desk.exit();
    send_signal(spyc_of(&jar), rustix::process::Signal::KILL);
    eventually("the jar to hold its spyc's exit", || {
        jar.described("exit").is_some()
    });
    let back = Attached::start(&dirs, &["-r"]);
    back.wait_for("the restore picker", "[n]");
    // A key typed as its startup probe still waits is dropped: again.
    let mut looks = 0;
    eventually("the session restored", || {
        if looks % 40 == 0 && !back.text().contains("restored") {
            back.type_keys(b"\r");
        }
        looks += 1;
        back.text().contains("restored")
    });
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !back.text().contains("is in use"),
        "the crashed session came back under another name: {:?}",
        back.text()
    );
}
