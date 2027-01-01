//! #2212: what becomes of a terminal that attached and didn't read: read later
//! or never, closed, taken over from, detached, or only slow.

use super::frames_shown;
use super::stalled::Mcp;
use super::stopped_early::{
    WRITES, answers_an_agent, attach, attach_at, is_known, session_with_a_picture,
};
use super::typed_early::taken_until;
use super::*;

const PICTURE: &str = "picture.png";
/// What asks a terminal its cell size: in each look spyc takes at it, once.
const LOOK: &str = "\x1b[16t";

/// How many looks were taken at `terminal`.
fn looks(terminal: &Attached) -> usize {
    terminal.text().matches(LOOK).count()
}

/// Read again after a second or after ten, the terminal shows what one that
/// always read shows, cell by cell, and no answer was typed into spyc.
#[test]
fn a_terminal_that_reads_again_shows_the_whole_screen() {
    for stopped_for in [1, 10] {
        let dirs = Dirs::new();
        let (jar, _) = session_with_a_picture(&dirs);
        let mut mcp = Mcp::connect(&dirs, &jar);
        let gate = Arc::new(Mutex::new(()));
        let stopped = gate.lock().unwrap();
        let terminal = attach(&dirs, &jar, &["attach", NAME], &gate);
        answers_an_agent(&mut mcp);
        std::thread::sleep(Duration::from_secs(stopped_for));
        drop(stopped);
        terminal.wait_drawn(PICTURE);
        terminal.type_keys(b"G");
        assert_eq!(taken_until(&dirs, "Char('G')"), ["Char('G')"]);
        let always = attach(&dirs, &jar, &["attach", "-d", NAME], &Arc::default());
        always.wait_drawn(PICTURE);
        let mut shown = (String::new(), String::new());
        patience::until_seen(
            "the two terminals to show the same",
            Duration::from_millis(100),
            || {
                shown = (
                    frames_shown::of(&terminal.text()),
                    frames_shown::of(&always.text()),
                );
                shown.0.contains(PICTURE) && shown.0 == shown.1
            },
            || {
                format!(
                    "after {stopped_for} s:\n{}\nalways read:\n{}",
                    frames_shown::of(&terminal.text()),
                    frames_shown::of(&always.text())
                )
            },
        );
    }
}

/// One that never reads and closes, and one that never reads and is taken over
/// from, each leave the next terminal the session, known and drawn.
#[test]
fn the_terminal_after_one_that_never_read_is_set_up_as_any() {
    let dirs = Dirs::new();
    let (jar, _) = session_with_a_picture(&dirs);
    let mut mcp = Mcp::connect(&dirs, &jar);
    let gate = Arc::new(Mutex::new(()));
    let stopped = gate.lock().unwrap();
    let mut closed = attach(&dirs, &jar, &["attach", NAME], &gate);
    closed.child.kill().unwrap();
    let _ = closed.child.wait();
    answers_an_agent(&mut mcp);
    eventually("the closed terminal to have let go", || {
        super::unseen_question::let_go(&jar)
    });
    let _taken_from = attach(&dirs, &jar, &["attach", NAME], &gate);
    answers_an_agent(&mut mcp);
    let last = attach(&dirs, &jar, &["attach", "-d", NAME], &Arc::default());
    answers_an_agent(&mut mcp);
    last.type_keys(b"\r");
    is_known(&dirs, &last, &["Enter"]);
    drop(stopped);
    assert_eq!(looks(&last), 1, "the looks taken at one that answered");
}

/// A phone's link, 20 KB a second: spyc knows the terminal from its first look.
#[test]
fn a_slow_terminal_is_looked_at_once() {
    let dirs = Dirs::new();
    let (jar, _) = session_with_a_picture(&dirs);
    let mut mcp = Mcp::connect(&dirs, &jar);
    let slow = (Arc::default(), Some(20_000));
    let terminal = attach_at(&dirs, &jar, &["attach", NAME], slow);
    answers_an_agent(&mut mcp);
    terminal.type_keys(b"jk\r");
    is_known(&dirs, &terminal, &["Char('j')", "Char('k')", "Enter"]);
    assert_eq!(looks(&terminal), 1);
    assert_eq!(terminal.text().matches(KITTY_PUSH).count(), 1);
}

/// `^d` at a terminal that doesn't take what spyc writes: it is let go, and
/// no agent waits for it.
#[test]
fn a_detach_from_a_terminal_that_doesnt_read_holds_up_no_agent() {
    let dirs = Dirs::new();
    let (jar, pause) = session_with_a_picture(&dirs);
    let mut mcp = Mcp::connect(&dirs, &jar);
    let mut terminal = Attached::start(&dirs, &["attach", NAME]);
    terminal.wait_drawn(PICTURE);
    own_jar::fifo(&pause, WRITES);
    send_signal(spyc_of(&jar), rustix::process::Signal::WINCH);
    let writes = held_at(pause.join(WRITES));
    terminal.type_keys(b"\x04\x04");
    let _ = taken_until(&dirs, "Char('d')");
    answers_an_agent(&mut mcp);
    assert!(terminal.exit().success());
    assert!(
        terminal.text().ends_with("[detached]\r\n"),
        "{:?}",
        terminal.text()
    );
    drop(writes);
    let next = attach(&dirs, &jar, &["attach", NAME], &Arc::default());
    next.wait_drawn(PICTURE);
}

/// `^d` while the look is put off: the terminal was sent none of spyc's modes,
/// so none is taken back, which would take the shell's.
#[test]
fn a_detach_while_the_look_is_put_off_takes_nothing_of_the_shells() {
    let dirs = Dirs::new();
    let (jar, pause) = session_with_a_picture(&dirs);
    let mut mcp = Mcp::connect(&dirs, &jar);
    let first = Attached::start(&dirs, &["attach", NAME]);
    first.wait_drawn(PICTURE);
    own_jar::fifo(&pause, WRITES);
    send_signal(spyc_of(&jar), rustix::process::Signal::WINCH);
    let writes = held_at(pause.join(WRITES));
    let mut second = attach(&dirs, &jar, &["attach", "-d", NAME], &Arc::default());
    second.type_keys(b"\x04\x04");
    let _ = taken_until(&dirs, "Char('d')");
    answers_an_agent(&mut mcp);
    drop(writes);
    assert!(second.exit().success());
    let text = second.text();
    assert!(text.ends_with("[detached]\r\n"), "{text:?}");
    assert!(
        !text.contains("\x1b[<1u"),
        "the shell's keyboard entry: {text:?}"
    );
}

/// Answers there to read while spyc's questions still wait in its writer are
/// heeded, and none is a key.
#[test]
fn answers_that_are_there_before_the_questions_are_written_type_nothing() {
    let dirs = Dirs::new();
    let (jar, pause) = session_with_a_picture(&dirs);
    let mut mcp = Mcp::connect(&dirs, &jar);
    let (terminal, looks, parks) =
        super::answered_first::with_its_answers_there(&jar, &pause, (30, 100));
    own_jar::fifo(&pause, WRITES);
    drop(parks);
    let writes = held_at(pause.join(WRITES));
    // Its loop is past the look, and nothing is written yet.
    answers_an_agent(&mut mcp);
    assert!(!terminal.text().contains(LOOK), "{:?}", terminal.text());
    drop(writes);
    drop(looks);
    terminal.wait_for("the keyboard flag", KITTY_PUSH);
    terminal.type_keys(b"G");
    assert_eq!(taken_until(&dirs, "Char('G')"), ["Char('G')"]);
}

/// `:q` in a session's own jar, at a terminal that doesn't take what spyc
/// writes: the session ends without waiting for it (#2860).
#[test]
fn a_quit_at_an_attached_terminal_that_doesnt_read_ends_the_session() {
    let dirs = Dirs::new();
    let (jar, pause) = session_with_a_picture(&dirs);
    let mut terminal = Attached::start(&dirs, &["attach", NAME]);
    terminal.wait_drawn(PICTURE);
    let spyc = spyc_of(&jar);
    own_jar::fifo(&pause, WRITES);
    send_signal(spyc, rustix::process::Signal::WINCH);
    let writes = held_at(pause.join(WRITES));
    terminal.type_keys(b":q\r");
    eventually("the session's spyc to end", || !runs(spyc));
    let _ = terminal.exit();
    drop(writes);
    let text = terminal.text();
    let left = text.rsplit_once(ALT_SCREEN).map_or("", |(_, left)| left);
    assert!(left.contains("\x1b[?1049l"), "not put back: {text:?}");
}

/// `:upgrade` in a session's own jar, at a terminal that doesn't take what
/// spyc writes: spyc stays and says why, and no agent waits for the terminal.
/// Asked again once it reads, the upgrade goes (#2860).
#[test]
fn an_upgrade_at_a_terminal_that_doesnt_read_is_refused() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let built = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let bin = dirs.root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let spyc = bin.join("spyc");
    fork_lock::copy_program(built, &spyc).unwrap();
    fork_lock::copy_program(built.with_file_name("spyc-jar"), bin.join("spyc-jar")).unwrap();
    let pause = dirs.root.path().join("pause");
    std::fs::create_dir(&pause).unwrap();
    let env: &[(&str, &Path)] = &[
        ("SPYC_KEY_TRACE", Path::new("1")),
        ("SPYC_PAUSE", Path::new(WRITES)),
        ("SPYC_PAUSE_DIR", &pause),
    ];
    let mut plain = Attached::start_program(&dirs, &spyc, &[], env);
    plain.wait_drawn(&dirs.mark());
    plain.type_keys(b"\x04\x04");
    assert!(plain.exit().success(), "{:?}", plain.text());
    let mut terminal = Attached::start_program(&dirs, &spyc, &["attach"], env);
    terminal.wait_drawn(&dirs.mark());
    let sessions = sockets_in(&dirs.runtime.join("spyc/sessions"));
    let [socket] = sessions.as_slice() else {
        panic!("not one session's jar: {sessions:?}");
    };
    let own = described(socket, "program_pid").expect("its spyc's pid");
    let own: u32 = own.parse().unwrap();
    let mut mcp = Mcp::connect_to(&dirs, own);

    fork_lock::copy_program(built, bin.join("new")).unwrap();
    std::fs::rename(bin.join("new"), &spyc).unwrap();
    let set_up = || terminal.text().matches(ALT_SCREEN).count();
    let before = set_up();
    own_jar::fifo(&pause, WRITES);
    send_signal(own, rustix::process::Signal::WINCH);
    let writes = held_at(pause.join(WRITES));
    terminal.type_keys(b":upgrade\r");
    let _ = taken_until(&dirs, "Enter");
    answers_an_agent(&mut mcp);
    // Its next image would stop there too.
    std::fs::remove_file(pause.join(WRITES)).unwrap();
    drop(writes);
    terminal.wait_for("why it stays", "isn't reading");
    answers_an_agent(&mut mcp);
    assert_eq!(set_up(), before, "another image took the terminal");
    terminal.type_keys(b":upgrade\r");
    eventually("the new spyc to set the terminal up", || set_up() > before);
    let text = || {
        let text = terminal.text();
        text[text.rfind(ALT_SCREEN).unwrap()..].to_string()
    };
    eventually("the new spyc to draw", || text().contains(&dirs.mark()));
    terminal.quit_spyc();
}
