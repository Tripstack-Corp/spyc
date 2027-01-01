//! `spyc attach` of a session that was never detached: a plain spyc, run straight
//! in its terminal. With that terminal gone the session is taken over; with it
//! alive, only `-d` takes it, and the terminal it leaves is told. A plain spyc's
//! tabs run in jars of their own, so their programs show whether one was
//! ended, lost or started twice.

use rustix::process::Signal;

use super::*;

/// A plain spyc in a terminal of its own, a tab running in its jar.
pub struct Plain {
    pub term: Attached,
    /// Its process.
    spyc: u32,
    pub name: String,
    pub tab: EndTabJar,
    /// The tab's program.
    program: u32,
}

/// What each start of a tab's program [`counted`] is written to.
const STARTS: &str = "starts";

/// A tab's command that counts its starts, then runs on.
fn counted(dirs: &Dirs, then: &str) -> String {
    let starts = dirs.root.path().join(STARTS);
    format!("sh -c 'echo start >> {}; {then}'", starts.display())
}

pub fn starts(dirs: &Dirs) -> usize {
    std::fs::read_to_string(dirs.root.path().join(STARTS))
        .unwrap_or_default()
        .lines()
        .count()
}

/// A config that opens `tabs` as spyc starts, after `more` of `[pane]`.
fn opens(dirs: &Dirs, more: &str, tabs: &[String]) {
    let tabs: Vec<String> = tabs.iter().map(|t| format!("{t:?}")).collect();
    let text = format!("[pane]\n{more}tabs = [{}]\n", tabs.join(", "));
    std::fs::write(dirs.home.join(".spycrc.toml"), text).unwrap();
}

/// A session of one tab that counts its starts, saved with the tab's jar.
pub fn plain(dirs: &Dirs, extra: &[(&str, &Path)]) -> Plain {
    plain_running(dirs, "exec cat", extra)
}

fn plain_running(dirs: &Dirs, then: &str, extra: &[(&str, &Path)]) -> Plain {
    opens(dirs, "", &[counted(dirs, then)]);
    let term = Attached::start_env(dirs, &[], extra);
    term.wait_drawn(&dirs.mark());
    let mut socket = None;
    eventually("the session to record its tab's jar", || {
        socket = saved_sessions::saved_jar_socket(&dirs.state);
        socket
            .as_ref()
            .is_some_and(|s| described(s, "program_pid").is_some())
    });
    let tab = EndTabJar(socket.expect("the wait saw it"));
    eventually("the tab's program to have started", || starts(dirs) == 1);
    let spyc = term.child.process_id().expect("spyc's pid");
    eventually("the session to be saved as this spyc's", || {
        saved_sessions::saved_pids(&dirs.state) == [Some(i64::from(spyc))]
    });
    Plain {
        spyc,
        name: saved_sessions::saved_names(&dirs.state).remove(0),
        program: described(&tab.0, "program_pid").unwrap().parse().unwrap(),
        tab,
        term,
    }
}

impl Plain {
    /// End its spyc as the kernel does when its terminal closes.
    pub fn lose_its_terminal(&mut self) {
        send_signal(self.spyc, Signal::HUP);
        let _ = self.term.exit();
        assert!(runs(self.program), "premise: its tab's program runs on");
    }

    /// Its tab's program is the one that ran, taken by a spyc, and nothing
    /// was started beside it.
    fn assert_kept(&self, dirs: &Dirs) {
        eventually("the tab's jar to have an owner", || {
            described(&self.tab.0, "owner").as_deref() == Some("connected")
        });
        assert!(runs(self.program), "the tab's program ended");
        assert_eq!(
            described(&self.tab.0, "program_pid"),
            Some(self.program.to_string())
        );
        assert_eq!(starts(dirs), 1, "a tab's program started again");
        assert_eq!(sockets_in(&dirs.runtime.join("spyc/jars")).len(), 1);
    }

    /// Its spyc runs on where it was, in no jar of its own.
    pub fn assert_stayed(&self, dirs: &Dirs) {
        assert!(runs(self.spyc), "its spyc ended: {:?}", self.term.text());
        assert_eq!(session_jars(dirs), Vec::<PathBuf>::new());
        self.assert_kept(dirs);
    }
}

/// The session jars in `dirs`.
fn session_jars(dirs: &Dirs) -> Vec<PathBuf> {
    let sessions = dirs.runtime.join("spyc/sessions");
    if sessions.is_dir() {
        sockets_in(&sessions)
    } else {
        Vec::new()
    }
}

/// What `term` showed since it was last put back as it was before spyc.
fn after_spyc(term: &Attached) -> String {
    let text = term.text();
    (text.rsplit_once("\x1b[?1049l")).map_or_else(String::new, |(_, left)| left.to_owned())
}

/// `spyc ARGS` on a terminal, refused: what it says.
pub fn refused_there(dirs: &Dirs, args: &[&str]) -> String {
    let mut asks = Attached::start(dirs, args);
    let status = asks.exit();
    let said = asks.text();
    assert!(!status.success(), "it wasn't refused: {said:?}");
    assert!(!said.contains(ALT_SCREEN), "it attached: {said:?}");
    said
}

/// Wait until one of two attaches has ended, and give the other, then it.
pub fn left_and_ended(mut one: Attached, mut other: Attached) -> (Attached, Attached) {
    let mut first_ended = None;
    eventually("one of the two attaches to end", || {
        for (first, attach) in [(true, &mut one), (false, &mut other)] {
            if attach.child.try_wait().unwrap().is_some() {
                first_ended = Some(first);
            }
        }
        first_ended.is_some()
    });
    if first_ended == Some(true) {
        (other, one)
    } else {
        (one, other)
    }
}

/// Its terminal closed, a session comes back at `spyc attach NAME` with no
/// flag, its program the one that ran, and is a session like any other after:
/// `^d` frees the terminal and the next attach finds it.
#[test]
fn a_session_whose_terminal_closed_is_taken_over() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut old = plain(&dirs, &[]);
    old.lose_its_terminal();
    let mut back = Attached::start(&dirs, &["attach", &old.name]);
    back.wait_drawn(&dirs.mark());
    old.assert_kept(&dirs);
    assert_eq!(session_jars(&dirs).len(), 1);
    back.type_keys(b"\x04\x04");
    assert!(back.exit().success(), "{:?}", back.text());
    let mut again = Attached::start(&dirs, &["attach"]);
    again.wait_drawn(&dirs.mark());
    old.assert_kept(&dirs);
    again.quit_spyc();
}

/// With no name, the one session whose terminal closed is taken.
#[test]
fn with_no_name_the_session_whose_terminal_closed_is_taken() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut old = plain(&dirs, &[]);
    old.lose_its_terminal();
    let mut back = Attached::start(&dirs, &["attach"]);
    back.wait_drawn(&dirs.mark());
    old.assert_kept(&dirs);
    back.quit_spyc();
}

/// A tab whose program ended while no spyc had the session comes back ended:
/// nothing starts it again, as a restore after a quit does.
#[test]
fn a_program_that_ended_meanwhile_isnt_started_again() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let runs_on = "sleep 1000000".to_string();
    opens(&dirs, "", &[counted(&dirs, "exec cat"), runs_on]);
    let mut old = Attached::start(&dirs, &[]);
    old.wait_drawn(&dirs.mark());
    let mut jars = Vec::new();
    eventually("the session to record both tabs' jars", || {
        jars = saved_sessions::saved_jar_sockets(&dirs.state);
        jars.len() == 2
            && starts(&dirs) == 1
            && jars
                .iter()
                .all(|j| described(Path::new(j), "program_pid").is_some())
    });
    let jars: Vec<EndTabJar> = jars.iter().map(|j| EndTabJar(j.into())).collect();
    let name = saved_sessions::saved_names(&dirs.state).remove(0);
    send_signal(old.child.process_id().unwrap(), Signal::HUP);
    old.exit();
    let counted = jars.iter().find(|j| {
        described(&j.0, "program").is_some_and(|p| p.contains(STARTS))
            || described(&j.0, "argv").is_some_and(|p| p.contains(STARTS))
    });
    counted.expect("the counting tab's jar").end();
    let mut back = Attached::start(&dirs, &["attach", &name]);
    back.wait_drawn(&dirs.mark());
    let drawn = || screen::shown(&back.text(), (30, 100));
    eventually("the ended tab is marked", || drawn().contains("─[1]?"));
    back.type_keys(b"\x011");
    eventually("it says how it ended", || {
        drawn().contains("── exit unknown ")
    });
    back.type_keys(b"\x01k");
    assert_eq!(starts(&dirs), 1, "an ended program started again");
    back.quit_spyc();
}

/// Two attaches at once to a session whose terminal closed leave one owner,
/// one session and one program.
#[test]
fn two_attaches_at_once_to_a_session_with_no_terminal_leave_one_owner() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut old = plain(&dirs, &[]);
    old.lose_its_terminal();
    let one = Attached::start(&dirs, &["attach", &old.name]);
    let other = Attached::start(&dirs, &["attach", &old.name]);
    let (mut left, _) = left_and_ended(one, other);
    left.wait_drawn(&dirs.mark());
    old.assert_kept(&dirs);
    assert_eq!(session_jars(&dirs).len(), 1);
    left.quit_spyc();
}

/// A session open in a terminal that is alive is refused with no flag, naming
/// it, and nothing changes there.
#[test]
fn a_session_with_a_live_terminal_is_refused_without_the_flag() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut old = plain(&dirs, &[]);
    for args in [&["attach", old.name.as_str()][..], &["attach"]] {
        let said = refused_there(&dirs, args);
        assert!(
            said.contains("is open in another terminal")
                && said.contains(&format!("spyc attach -d {}", old.name)),
            "{args:?}: {said:?}"
        );
    }
    old.assert_stayed(&dirs);
    old.term.quit_spyc();
}

/// `-d` takes a session from a live terminal, which is put back as it was and
/// told who took it and how to take it back, and doing so brings it back.
#[test]
fn the_flag_takes_a_session_from_a_live_terminal_which_is_told() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut old = plain(&dirs, &[]);
    let mut taker = Attached::start(&dirs, &["attach", "-d", &old.name]);
    taker.wait_drawn(&dirs.mark());
    let status = old.term.exit();
    assert!(status.success(), "{:?}", old.term.text());
    let left = after_spyc(&old.term);
    let pid = taker.child.process_id().unwrap();
    assert!(
        left.contains(&format!("{} was taken", old.name))
            && left.contains(&format!("pid {pid}"))
            && left.contains(&format!("`spyc attach -d {}` takes it back", old.name))
            && !left.contains("what you just typed was lost"),
        "the terminal it left isn't told: {left:?}"
    );
    old.assert_kept(&dirs);

    let mut back = Attached::start(&dirs, &["attach", "-d", &old.name]);
    back.wait_drawn(&dirs.mark());
    let _ = taker.exit();
    old.assert_kept(&dirs);
    back.quit_spyc();
}

/// With no name, `-d` takes the one session open in a terminal.
#[test]
fn with_no_name_the_flag_takes_the_one_open_session() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut old = plain(&dirs, &[]);
    let mut taker = Attached::start(&dirs, &["attach", "-d"]);
    taker.wait_drawn(&dirs.mark());
    let _ = old.term.exit();
    old.assert_kept(&dirs);
    taker.quit_spyc();
}

/// Whether the terminal of `term` takes no more, nor does a moment later.
fn is_full(term: &Attached) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::fs::{Mode, OFlags};
    let tty = term.tty.as_deref().expect("its terminal's path");
    let flags = OFlags::WRONLY | OFlags::NOCTTY | OFlags::NONBLOCK;
    let tty = rustix::fs::open(tty, flags, Mode::empty()).unwrap();
    (0..20).all(|_| {
        std::thread::sleep(Duration::from_millis(50));
        let mut look = [PollFd::new(&tty, PollFlags::OUT)];
        poll(&mut look, Some(&Timespec::default())).unwrap() == 0
    })
}

/// A terminal that stopped reading, as over an ssh link that hangs, is alive
/// as far as this machine can tell. The flag takes its session without
/// waiting for it, and it is told once it reads again.
#[test]
fn the_flag_takes_a_session_from_a_terminal_that_stopped_reading() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut old = plain_running(&dirs, &test_programs::counts_flat_out(), &[]);
    old.term.wait_for("the tab's count in view", "n=");
    let mut taker;
    {
        let _hung = old.term.stop_reading();
        eventually("spyc to wait in a write to it", || is_full(&old.term));
        taker = Attached::start(&dirs, &["attach", "-d", &old.name]);
        taker.wait_drawn(&dirs.mark());
        // macOS holds an ending process until its terminal has read what it
        // wrote, so there it goes only once this one reads again.
        if cfg!(not(target_os = "macos")) {
            eventually("the spyc of the hung terminal to end", || !runs(old.spyc));
        }
        old.assert_kept(&dirs);
    }
    eventually("the spyc of the terminal to end", || !runs(old.spyc));
    let _ = old.term.exit();
    let left = after_spyc(&old.term);
    assert!(
        left.contains(&format!("`spyc attach -d {}` takes it back", old.name)),
        "the terminal that hung isn't told: {left:?}"
    );
    taker.quit_spyc();
}

/// `old`, a plain spyc whose tab prints without end, its terminal no longer
/// reading and full, once `keys` were typed there.
fn typed_at_a_full_terminal<'a>(old: &'a Plain, keys: &[u8]) -> std::sync::MutexGuard<'a, ()> {
    old.term.wait_for("the tab's count in view", "n=");
    let hung = old.term.stop_reading();
    eventually("spyc to wait in a write to it", || is_full(&old.term));
    old.term.type_keys(keys);
    hung
}

/// The terminal of `term` was given back whole: the shell's screen, its
/// keyboard and its paste.
fn assert_put_back(term: &Attached) {
    let text = term.text();
    let at = text.rfind(ALT_SCREEN).expect("spyc took the terminal");
    for undoes in ["\x1b[<1u", "\x1b[?1049l", "\x1b[?2004l", "\x1b[?25h"] {
        assert!(
            text[at..].contains(undoes),
            "no {undoes:?}: {:?}",
            &text[at..]
        );
    }
}

/// `:q` at a terminal that stopped reading ends the session without waiting
/// for it, and the terminal is put back once it reads again (#2860).
#[test]
fn a_quit_at_a_terminal_that_stopped_reading_ends_the_session() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut old = plain_running(&dirs, &test_programs::counts_flat_out(), &[]);
    let program = old.program;
    let hung = typed_at_a_full_terminal(&old, b":q\ry");
    eventually("the tab's program to end", || !runs(program));
    drop(hung);
    assert!(old.term.exit().success(), "{:?}", old.term.text());
    assert_put_back(&old.term);
}

/// The same terminal reads again before spyc has given up on it.
#[test]
fn a_quit_at_a_terminal_that_reads_again_in_time_puts_it_back() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut old = plain_running(&dirs, &test_programs::counts_flat_out(), &[]);
    let hung = typed_at_a_full_terminal(&old, b":q\ry");
    std::thread::sleep(Duration::from_millis(500));
    drop(hung);
    assert!(old.term.exit().success(), "{:?}", old.term.text());
    assert_put_back(&old.term);
}

/// `^d` there hands the session over, its program the one that ran, without
/// waiting for the terminal, as an `:upgrade` out of a jar does (#2860).
#[test]
fn a_detach_at_a_terminal_that_stopped_reading_hands_the_session_over() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut old = plain_running(&dirs, &test_programs::counts_flat_out(), &[]);
    let hung = typed_at_a_full_terminal(&old, b"\x04\x04");
    let spyc = Some(old.spyc.to_string());
    eventually("the session's own spyc to have the tab", || {
        let owner = described(&old.tab.0, "owner_pid");
        described(&old.tab.0, "owner").as_deref() == Some("connected") && owner != spyc
    });
    old.assert_kept(&dirs);
    drop(hung);
    assert!(old.term.exit().success(), "{:?}", old.term.text());
    assert_put_back(&old.term);
    let mut back = Attached::start(&dirs, &["attach", &old.name]);
    back.wait_drawn(&dirs.mark());
    old.assert_kept(&dirs);
    back.quit_spyc();
}

/// Two `-d` at once leave one owner, one session and one program.
#[test]
fn two_takeovers_at_once_leave_one_owner() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut old = plain(&dirs, &[]);
    let one = Attached::start(&dirs, &["attach", "-d", &old.name]);
    let other = Attached::start(&dirs, &["attach", "-d", &old.name]);
    let (mut left, _) = left_and_ended(one, other);
    left.wait_drawn(&dirs.mark());
    let _ = old.term.exit();
    old.assert_kept(&dirs);
    assert_eq!(session_jars(&dirs).len(), 1);
    left.quit_spyc();
}

/// Keys typed at the old terminal as its session goes reach neither the
/// session nor the shell, and that terminal says so.
#[test]
fn keys_typed_as_the_session_goes_are_said_not_to_be_kept() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let pauses = dirs.root.path().join("pauses");
    std::fs::create_dir(&pauses).unwrap();
    let mut old = plain(
        &dirs,
        &[
            ("SPYC_PAUSE", Path::new("detach.jar-starting")),
            ("SPYC_PAUSE_DIR", &pauses),
        ],
    );
    own_jar::fifo(&pauses, "detach.jar-starting");
    let mut taker = Attached::start(&dirs, &["attach", "-d", &old.name]);
    let held = held_at(pauses.join("detach.jar-starting"));
    old.term.type_keys(b"jjj");
    old.term
        // Only what changes is drawn, so no longer part of it comes whole.
        .wait_for("the keys to be dropped", "ignored)");
    drop(held);
    let _ = old.term.exit();
    let left = after_spyc(&old.term);
    assert!(left.contains("what you just typed was lost"), "{left:?}");
    taker.wait_drawn(&dirs.mark());
    old.assert_kept(&dirs);
    taker.quit_spyc();
}

/// Only who can read this user's files takes a session: a plain spyc refuses
/// one that carries no token of its own, and stays.
#[test]
fn a_takeover_without_the_spycs_token_is_refused() {
    use std::os::unix::fs::PermissionsExt as _;
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut old = plain(&dirs, &[]);
    for token in [serde_json::Value::Null, serde_json::json!("nope")] {
        let params = serde_json::json!({ "token": token, "session": 1 });
        let reply = ask_spyc(&dirs, old.spyc, "spyc/detach", params, true).unwrap();
        let why = reply["error"]["message"].as_str().unwrap_or_default();
        assert!(why.contains("token"), "{reply}");
    }
    let kept = dirs.state.join(format!("spyc/mcp-{}.token", old.spyc));
    let mode = std::fs::metadata(&kept).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "its token is open to others");
    old.assert_stayed(&dirs);
    old.term.quit_spyc();
    assert!(!kept.exists(), "a spyc that quit left its token");
}

/// A suspended spyc can hand nothing over: the flag says so, and the spyc,
/// continued, keeps its session.
#[test]
fn a_suspended_spyc_is_said_not_to_answer_and_keeps_its_session() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut old = plain(&dirs, &[]);
    send_signal(old.spyc, Signal::STOP);
    let said = refused_there(&dirs, &["attach", "-d", &old.name]);
    send_signal(old.spyc, Signal::CONT);
    assert!(
        said.contains("isn't answering") && said.contains("suspended"),
        "{said:?}"
    );
    old.term.quit_spyc();
    assert_eq!(session_jars(&dirs), Vec::<PathBuf>::new(), "it detached");
}

/// With a program in front of it, a spyc can't let its terminal go: the ask
/// is refused and withdrawn, so spyc doesn't detach once the program ends.
#[test]
fn a_spyc_behind_a_foreground_program_keeps_its_session() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut old = plain(&dirs, &[]);
    old.term.type_keys(b"$");
    old.term.wait_for("the `$` shell", "spyc subshell");
    let said = refused_there(&dirs, &["attach", "-d", &old.name]);
    assert!(said.contains("may be open there"), "{said:?}");
    old.term.type_keys(b"exit\r");
    eventually("spyc to draw once the shell has ended", || {
        let text = old.term.text();
        let left = text.rsplit("spyc subshell").next().unwrap_or_default();
        assert!(runs(old.spyc), "{left:?}");
        // Drawn: what is typed before that is dropped.
        (left.split_once(ALT_SCREEN)).is_some_and(|(_, drew)| drew.contains("\x1b[?2026l"))
    });
    old.term.quit_spyc();
    assert_eq!(session_jars(&dirs), Vec::<PathBuf>::new(), "it detached");
}

/// A spyc from before it could be asked keeps no token: the flag says what to
/// do there instead, and changes nothing.
#[test]
fn an_older_spyc_is_said_to_be_one() {
    let dirs = Dirs::new();
    let mut old = plain(&dirs, &[]);
    let _ = std::fs::remove_file(dirs.state.join(format!("spyc/mcp-{}.token", old.spyc)));
    let said = refused_there(&dirs, &["attach", "-d", &old.name]);
    assert!(
        said.contains("older spyc") && said.contains("`^d`"),
        "{said:?}"
    );
    old.assert_stayed(&dirs);
    old.term.quit_spyc();
}

/// From a tab of the session itself, `-d` would leave it showing itself: it is
/// refused even when forced.
#[test]
fn a_session_isnt_taken_from_inside_itself() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let said = dirs.root.path().join("said");
    let spyc = env!("CARGO_BIN_EXE_spyc");
    let then = format!(
        "read go < {0}.go; {spyc} attach -d --force 2> {0}; echo $? >> {0}; exec cat",
        said.display()
    );
    own_jar::fifo(dirs.root.path(), "said.go");
    let mut old = plain_running(&dirs, &then, &[]);
    std::fs::write(dirs.root.path().join("said.go"), "go\n").unwrap();
    let mut read = String::new();
    eventually("the attach in the tab to have ended", || {
        read = std::fs::read_to_string(&said).unwrap_or_default();
        read.ends_with("1\n")
    });
    assert!(read.contains("this shell is inside"), "{read:?}");
    assert!(runs(old.spyc) && session_jars(&dirs).is_empty());
    old.term.quit_spyc();
}
