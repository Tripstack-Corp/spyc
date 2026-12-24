//! #2491: `spyc shutdown NAME` ends the session it asked, and that one only: a
//! session that takes the name meanwhile is neither waited for nor stripped
//! of its token. `spyc attach`, its session ended, leaves that one's token too.

use super::*;

/// The token of the session that takes the name.
const NEXT_TOKEN: &[u8] = b"the-next-sessions-own-token-4567";

/// `spyc shutdown` of [`NAME`], held once the session's spyc has said it will
/// end, and that session gone since, its jar too.
struct AskedAndGone {
    dirs: Dirs,
    shutdown: std::process::Child,
    held: spyc_jar::pause::Gate,
}

impl AskedAndGone {
    fn new() -> Self {
        let dirs = Dirs::new();
        let old = session(&dirs, NAME);
        let spyc = spyc_of(&old);
        // The socket file is there before spyc listens on it, and
        // `spyc shutdown` connects once.
        let mcp = dirs.state.join(format!("spyc/mcp-{spyc}.sock"));
        eventually("spyc's MCP socket accepts", || {
            std::os::unix::net::UnixStream::connect(&mcp).is_ok()
        });
        let pause = dirs.root.path().join("pause");
        std::fs::create_dir(&pause).unwrap();
        let fifo = pause.join("shutdown.asked");
        let made = Command::new(crate::fork_lock::tool("mkfifo"))
            .arg(&fifo)
            .fork_status()
            .unwrap();
        assert!(made.success(), "mkfifo");
        let shutdown = Command::new(env!("CARGO_BIN_EXE_spyc"))
            .args(["shutdown", NAME, "-y"])
            .env_clear()
            .env(test_jars::LIFELINE, test_jars::lifeline())
            .envs(dirs.env())
            .env("SPYC_PAUSE", "shutdown.asked")
            .env("SPYC_PAUSE_DIR", &pause)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .fork_spawn()
            .unwrap();
        let held = held_at(fifo);
        eventually("the session's spyc to end", || !runs(spyc));
        drop(old);
        Self {
            dirs,
            shutdown,
            held,
        }
    }

    /// Keep the next session's token, as its start does before its jar runs.
    fn keep_the_next_token(&self) {
        std::fs::write(token_file(&self.dirs, NAME), NEXT_TOKEN).unwrap();
    }

    /// Let `spyc shutdown` look: it says the session it asked has shut down,
    /// and the next one's token is there still.
    fn says_it_ended_and_leaves_the_next_token(self) {
        let Self {
            dirs,
            shutdown,
            held,
        } = self;
        drop(held);
        let out = shutdown.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && said.contains(&format!("{NAME} has shut down")),
            "a session that ended was said not to have: {said}"
        );
        assert_eq!(
            std::fs::read(token_file(&dirs, NAME)).ok().as_deref(),
            Some(NEXT_TOKEN),
            "the token of the session that took the name was dropped"
        );
    }
}

/// The next session runs at the name by the time `spyc shutdown` looks.
#[test]
fn a_shutdown_whose_name_a_new_session_took_ends_and_leaves_that_one_be() {
    let asked = AskedAndGone::new();
    let next = Jar::start(&asked.dirs, session_socket(&asked.dirs, NAME));
    asked.keep_the_next_token();
    next.wait_for_spyc();
    let spyc = spyc_of(&next);
    asked.says_it_ended_and_leaves_the_next_token();
    assert!(runs(spyc), "the next session's spyc ended");
}

/// The next session's start has kept its token and hasn't bound its jar.
#[test]
fn a_shutdown_leaves_the_token_of_a_session_still_starting_at_its_name() {
    let asked = AskedAndGone::new();
    asked.keep_the_next_token();
    asked.says_it_ended_and_leaves_the_next_token();
}

/// A session's spyc that said it will end and was killed before it forgot the
/// session's token leaves it kept: `spyc shutdown` forgets it.
#[test]
fn a_shutdown_forgets_the_token_its_spyc_left() {
    let AskedAndGone {
        dirs,
        shutdown,
        held,
    } = AskedAndGone::new();
    keep_token(&dirs, NAME);
    drop(held);
    let out = shutdown.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(
        !token_file(&dirs, NAME).exists(),
        "the ended session's token is still kept"
    );
}

/// `spyc attach` whose session's spyc died looks whether it ended only once
/// another session runs at the name: that one's token is there still.
#[test]
fn an_attach_that_ends_leaves_the_token_of_a_session_that_took_the_name() {
    let dirs = Dirs::new();
    let old = session(&dirs, NAME);
    let pause = dirs.root.path().join("pause");
    std::fs::create_dir(&pause).unwrap();
    own_jar::fifo(&pause, "attach.ended");
    let mut term = Attached::start_env(
        &dirs,
        &["attach", NAME],
        &[
            ("SPYC_PAUSE", Path::new("attach.ended")),
            ("SPYC_PAUSE_DIR", &pause),
        ],
    );
    term.wait_drawn(NAME);
    send_signal(spyc_of(&old), rustix::process::Signal::KILL);
    let held = held_at(pause.join("attach.ended"));
    drop(old);
    let next = Jar::start(&dirs, session_socket(&dirs, NAME));
    std::fs::write(token_file(&dirs, NAME), NEXT_TOKEN).unwrap();
    next.wait_for_spyc();
    drop(held);
    term.exit();
    assert_eq!(
        std::fs::read(token_file(&dirs, NAME)).ok().as_deref(),
        Some(NEXT_TOKEN),
        "the token of the session that took the name was dropped"
    );
}
