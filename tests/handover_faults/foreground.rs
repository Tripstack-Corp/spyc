//! #1991: a session whose spyc's loop waits on a foreground child, its `$`
//! subshell here, can still be attached to and taken over: only a terminal
//! attached to the session can end the child, so an attach that waits for the
//! loop to answer locks the user out for as long as the child runs.
//! `spyc/behind` is the socket thread's to answer, not the loop's.

use super::*;

/// A copy of this build's spyc and spyc-jar in `dir` under the test's root.
fn install(world: &World, dir: &str) -> PathBuf {
    let bin = world.root.join(dir);
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let _ = std::process::Command::new(&installed)
        .arg("--version")
        .fork_output();
    installed
}

/// A session `^d` made, its spyc run from a copy in the test's `bin/`, which
/// no newer install has replaced.
struct Session {
    world: World,
    installed: PathBuf,
    socket: PathBuf,
    name: String,
    own: i32,
}

impl Session {
    fn new() -> Self {
        let world = World::new();
        CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
        let installed = install(&world, "bin");
        let (mut a, jars) = plain(&world, &installed, ("ha", "alpha"), Runs::Tabs, None);
        let before = running(&world, &[(a.pid(), jars)]);
        a.type_keys(b"\x04\x04");
        assert!(a.exit().success(), "the ^d failed: {}", a.tail());
        eventually(
            "the session's jar runs",
            || world.sessions().len() == 1,
            String::new,
        );
        let socket = world.sessions().remove(0);
        let own = answered_pid(&socket, "program_pid");
        let taken: Vec<PathBuf> = before.jars.keys().cloned().collect();
        wait_owned(&world, &taken, own);
        let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
        Self {
            world,
            installed,
            socket,
            name,
            own,
        }
    }

    /// `spyc attach FLAGS` of the session from where it runs, with a home of its own.
    fn attach(&self, n: &str, flags: &[&str]) -> Spyc {
        let home = self.world.home(&format!("fg-home-{n}"), 0);
        Spyc::start(
            &self.world,
            &self.installed,
            (&home, &self.world.root),
            &[&["attach", self.name.as_str()][..], flags].concat(),
            None,
        )
    }

    /// Whether the session's spyc's loop answers a call it alone answers
    /// (`list_scopes`): the socket thread says when it didn't in time.
    fn loop_answers(&self) -> bool {
        let reply = ask_spyc(
            &self.world,
            self.own,
            "tools/call",
            serde_json::json!({ "name": "list_scopes", "arguments": {} }),
        );
        reply["result"]["isError"] != serde_json::Value::Bool(true)
    }

    /// A terminal attached to the session that has opened the `$` subshell
    /// in its spyc, whose loop then waits on it.
    fn in_subshell(&self) -> Spyc {
        let first = self.attach("first", &[]);
        first.wait_drawn("alpha-files.txt");
        eventually(
            "the first terminal is the session's client",
            || pid_of(&self.socket, "owner_pid") == Some(first.pid()),
            || first.tail(),
        );
        assert!(
            self.loop_answers(),
            "premise: the session's spyc's loop answers before its subshell"
        );
        first.type_keys(b"$");
        eventually(
            "the session's spyc runs its subshell and its loop answers nothing",
            || !self.loop_answers(),
            || first.tail(),
        );
        first
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Attached,
    Ended,
}

/// What `at` does first: attach to the session at `socket`, or end. Under
/// the hang guard only. Ended, what it showed is read to its end first
/// (#1493).
fn watch(socket: &Path, at: &mut Spyc) -> Seen {
    let client = at.pid();
    let shown = Arc::clone(&at.seen);
    let mut seen = None;
    eventually(
        "spyc attach attaches or ends",
        || {
            seen = if pid_of(socket, "owner_pid") == Some(client) {
                Some(Seen::Attached)
            } else if at.child.try_wait().unwrap().is_some() {
                Some(Seen::Ended)
            } else {
                None
            };
            seen.is_some()
        },
        || squeezed(&String::from_utf8_lossy(&shown.lock().unwrap())),
    );
    let seen = seen.expect("the wait ends once something is seen");
    if seen == Seen::Ended {
        at.read_to_end();
    }
    seen
}

/// The end of what `at` showed, words run together.
fn said(at: &Spyc) -> String {
    let s = squeezed(&at.text());
    let n = s.len().saturating_sub(700);
    let n = (n..s.len()).find(|&i| s.is_char_boundary(i)).unwrap_or(0);
    s[n..].to_string()
}

/// Once attached, the subshell is the user's to end: `exit` gives the
/// session's spyc its loop back.
fn recovers(s: &Session, at: &Spyc) {
    // `spyc attach` drops what is typed before its connection is in use: the
    // subshell is asked until it answers (each second at most), and then told
    // to end once. The question, which the terminal echoes, doesn't spell the
    // answer.
    let mut polls = 0;
    eventually(
        "the subshell answers what is typed at this terminal",
        || {
            let answered = at.text().contains("subshell-answers");
            if !answered && polls % 20 == 0 {
                at.type_keys(b"echo subshell-''answers\r");
            }
            polls += 1;
            answered
        },
        || at.tail(),
    );
    at.type_keys(b"exit\r");
    eventually(
        "the session's spyc's loop answers again once its subshell has ended",
        || s.loop_answers(),
        || at.tail(),
    );
}

/// The user's terminal, in the session's `$` subshell, went (an SSH drop,
/// a closed window): the session runs on in its jar, its spyc waiting on the
/// subshell. `spyc attach` reaches it.
#[test]
fn an_attach_after_a_terminal_left_in_the_subshell_went_attaches() {
    let _turn = Turn::take();
    let s = Session::new();
    let mut first = s.in_subshell();
    let gone = first.pid();
    rustix::process::kill_process(
        rustix::process::Pid::from_raw(gone).unwrap(),
        rustix::process::Signal::KILL,
    )
    .unwrap();
    first.exit();
    eventually(
        "the session's jar has let the first terminal go",
        || pid_of(&s.socket, "owner_pid").is_none(),
        String::new,
    );
    assert!(
        !s.loop_answers(),
        "premise: the session's spyc still waits on its subshell"
    );
    let mut second = s.attach("second", &[]);
    let seen = watch(&s.socket, &mut second);
    assert_eq!(
        seen,
        Seen::Attached,
        "locked out: spyc attach of a session whose spyc runs its subshell didn't attach: {}",
        said(&second)
    );
    recovers(&s, &second);
    no_check_fired(&s.world, "after the attach");
}

/// The same, the first terminal still attached (left at work): `spyc attach -d`
/// from another takes the session over, as it does any other.
#[test]
fn an_attach_takes_over_a_session_in_its_subshell() {
    let _turn = Turn::take();
    let s = Session::new();
    let first = s.in_subshell();
    let mut second = s.attach("second", &["-d"]);
    let seen = watch(&s.socket, &mut second);
    assert_eq!(
        seen,
        Seen::Attached,
        "locked out: spyc attach couldn't take over a session whose spyc runs its subshell: {}",
        said(&second)
    );
    assert_ne!(
        pid_of(&s.socket, "owner_pid"),
        Some(first.pid()),
        "the first terminal is still the client"
    );
    recovers(&s, &second);
    no_check_fired(&s.world, "after the takeover");
}
