//! #2513 and #1982: a spyc that starts in its own session jar while that jar
//! can't be reached waits for it, and never takes itself for a plain spyc,
//! which would start the session's tabs beside the ones the jar's session
//! already has. The session's jar runs spyc with a startup tab configured: a
//! session's own spyc opens none, so one start of the tab's program is a
//! spyc that took itself for a plain one.

use super::*;

/// The jar of the session [`NAME`], its program held just before it becomes
/// spyc, a startup tab whose program writes a line to `starts` configured.
pub(super) struct Unlinked {
    pub(super) dirs: Dirs,
    pub(super) jar: Jar,
    pub(super) program: spyc_jar::pause::Gate,
    pub(super) pause: PathBuf,
    pub(super) starts: PathBuf,
}

impl Unlinked {
    /// The jar stops at each of `points` too, once its FIFO is made there.
    pub(super) fn new(points: &[&str]) -> Self {
        let dirs = Dirs::new();
        let starts = with_a_startup_tab(&dirs);
        let pause = dirs.root.path().join("pause");
        std::fs::create_dir(&pause).unwrap();
        for point in [&["program-start"], points].concat() {
            fifo(&pause, point);
        }
        let jar = Jar::start_env(
            &dirs,
            session_socket(&dirs, NAME),
            &[
                ("SPYC_JAR_PAUSE", Path::new("program-start,socket-check")),
                ("SPYC_JAR_PAUSE_DIR", &pause),
                ("SPYC_JAR_SOCKET_CHECK_MS", Path::new("100")),
            ],
        );
        keep_token(&dirs, NAME);
        let program = held_at(pause.join("program-start"));
        Self {
            dirs,
            jar,
            program,
            pause,
            starts,
        }
    }

    /// Let spyc start, its jar out of reach, and hold that past the 20 s spyc
    /// once waited. Then `mend`, which puts the jar in reach: spyc links to
    /// it, draws the session under its own name, and has started no tab.
    fn waits_for_its_jar(self, mend: impl FnOnce()) {
        let Self {
            dirs,
            jar,
            program,
            starts,
            ..
        } = self;
        drop(program);
        let spyc = program_of(jar.process.id());
        std::thread::sleep(PAST_ONE_LINK_WAIT);
        let (early, waiting) = (started_times(&starts), runs(spyc));
        mend();
        assert_eq!(
            early, 0,
            "spyc took itself for a plain one, its jar out of reach, and started the session's \
             tab (spyc still runs: {waiting})"
        );
        assert!(waiting, "spyc ended, its jar out of reach");
        eventually("the session's jar in reach again", || {
            spyc_jar::client::answers_now(&jar.socket)
        });
        let term = Attached::start(&dirs, &["attach", NAME]);
        eventually("the session drawn, or its startup tab started", || {
            let text = term.text();
            started_times(&starts) > 0
                || text
                    .rfind(ALT_SCREEN)
                    .is_some_and(|at| text[at..].contains(NAME))
        });
        assert_eq!(
            started_times(&starts),
            0,
            "a spyc whose jar came back started the session's tab: {:?}",
            term.text()
        );
        assert_eq!(program_of(jar.process.id()), spyc, "another spyc runs");
    }
}

/// Configure a startup tab in `dirs`: the file its program writes a line to
/// as it starts.
pub(super) fn with_a_startup_tab(dirs: &Dirs) -> PathBuf {
    let starts = dirs.root.path().join("starts");
    std::fs::write(
        dirs.home.join(".spycrc.toml"),
        format!(
            "[pane]\njars = true\ntabs = [\"sh -c 'echo started >> {}; exec cat'\"]\n",
            starts.display()
        ),
    )
    .unwrap();
    starts
}

/// Make the FIFO of the pause point `point` in `pause`.
pub(super) fn fifo(pause: &Path, point: &str) {
    let made = Command::new("mkfifo")
        .arg(pause.join(point))
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo {point}");
}

/// What a cleaner takes of a session jar's address.
enum Taken {
    /// The socket and its lock file.
    Files,
    /// The sessions directory, with all in it.
    Folder,
}

/// The jar is held at its next look at its address, `taken` gone from it,
/// as spyc starts: that look puts the address back only once spyc has
/// waited past the 20 s.
fn a_cleaned_address_is_waited_for(taken: &Taken) {
    let unlinked = Unlinked::new(&["socket-check"]);
    let check = held_at(unlinked.pause.join("socket-check"));
    let socket = unlinked.jar.socket.clone();
    match taken {
        Taken::Files => {
            std::fs::remove_file(&socket).unwrap();
            std::fs::remove_file(spyc_jar::lock::path(&socket)).unwrap();
        }
        Taken::Folder => std::fs::remove_dir_all(socket.parent().unwrap()).unwrap(),
    }
    unlinked.waits_for_its_jar(|| drop(check));
}

#[test]
fn a_spyc_whose_jars_socket_and_lock_file_are_gone_waits_for_its_jar() {
    a_cleaned_address_is_waited_for(&Taken::Files);
}

#[test]
fn a_spyc_whose_jars_whole_folder_is_gone_waits_for_its_jar() {
    a_cleaned_address_is_waited_for(&Taken::Folder);
}

/// Make the stopped jar at `socket` refuse connections (`ECONNREFUSED`), as
/// macOS does once its backlog is full: the connections that fill it, held
/// while it is to refuse.
#[cfg(target_os = "macos")]
fn refusing(socket: &Path) -> Vec<std::os::unix::net::UnixStream> {
    let mut held = Vec::new();
    loop {
        match std::os::unix::net::UnixStream::connect(socket) {
            Ok(one) => held.push(one),
            Err(e) => {
                assert_eq!(e.kind(), std::io::ErrorKind::ConnectionRefused, "{e}");
                return held;
            }
        }
        assert!(held.len() < 4096, "premise: the backlog never filled");
    }
}

/// Elsewhere a full backlog holds a connect instead, so a socket nothing
/// listens on stands in the jar's place: the same error.
#[cfg(not(target_os = "macos"))]
fn refusing(socket: &Path) -> Vec<std::os::unix::net::UnixStream> {
    std::fs::remove_file(socket).unwrap();
    drop(std::os::unix::net::UnixListener::bind(socket).unwrap());
    Vec::new()
}

/// #1982: the session's jar is stopped, its lock held, and refuses every
/// connection as spyc starts in it. Its backlog drained and the jar let go
/// on, spyc links to it.
#[test]
fn a_spyc_whose_stopped_jar_refuses_connections_waits_for_its_jar() {
    use rustix::process::{Pid, Signal, WaitOptions, waitpid};
    let unlinked = Unlinked::new(&[]);
    let socket = unlinked.jar.socket.clone();
    let jar = unlinked.jar.process.id();
    send_signal(jar, Signal::STOP);
    let pid = Pid::from_raw(i32::try_from(jar).unwrap());
    let (_, status) = waitpid(pid, WaitOptions::UNTRACED).unwrap().unwrap();
    assert!(status.stopped(), "premise: the jar stopped: {status:?}");
    let held = refusing(&socket);
    let refused = std::os::unix::net::UnixStream::connect(&socket).map(drop);
    assert_eq!(
        refused.map_err(|e| e.kind()),
        Err(std::io::ErrorKind::ConnectionRefused),
        "premise: the stopped jar refuses"
    );
    unlinked.waits_for_its_jar(|| {
        // The dead socket: the jar binds its own again at its next look.
        if cfg!(not(target_os = "macos")) {
            std::fs::remove_file(&socket).unwrap();
        }
        drop(held);
        send_signal(jar, Signal::CONT);
    });
}
