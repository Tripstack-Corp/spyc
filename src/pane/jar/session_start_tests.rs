//! Whose jar holds a session's name, told from facts with no deadline
//! (#1742, the refuter's findings and the owner's rulings): a start whose
//! own jar exited didn't start, a start whose name another live jar holds is
//! taken, one that can't read the holder says so, and no clock decides any
//! of them. The jars here are this build's, held at a debug build's pause
//! points.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use super::super::place::Place;
    use super::super::session::{NameTaken, StartNotes, socket_in, start_noting};
    use super::super::test_dir::{TestDir, built_jar};
    use crate::fork_lock::Fork as _;

    const NAME: &str = "CORIANDER_CLOVE";

    /// How often a test looks again.
    const LOOK: Duration = Duration::from_millis(20);

    /// A place in `dir`, tokens under `state`, whose jar is `binary`.
    fn place(dir: &Path, state: &Path, binary: PathBuf, hold: Duration) -> Place {
        Place {
            binary,
            dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
            tokens: state.join("jar-tokens"),
            hold,
            repaint_hold: Duration::from_secs(1),
        }
    }

    /// A jar in `dir` that stops at the pause point `point` (its FIFO
    /// made there), its pid written to `dir/jar-pid`.
    fn held_at(dir: &Path, point: &str) -> PathBuf {
        assert!(
            std::process::Command::new("mkfifo")
                .arg(dir.join(point))
                .fork_status()
                .unwrap()
                .success()
        );
        let held = dir.join(format!("held-at-{point}"));
        crate::fork_lock::write_program(
            &held,
            format!(
                "#!/bin/sh\necho $$ > '{dir}/jar-pid'\nSPYC_JAR_PAUSE={point} SPYC_JAR_PAUSE_DIR='{dir}' exec '{jar}' \"$@\"\n",
                dir = dir.display(),
                jar = built_jar().display()
            ),
        )
        .unwrap();
        held
    }

    /// The pid the held jar wrote.
    fn jar_pid(dir: &Path) -> Option<u32> {
        std::fs::read_to_string(dir.join("jar-pid"))
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// Whether the jar has the FIFO `fifo` open, as it has while it stops
    /// at an `at_once_ready` point: a writer's open that doesn't wait
    /// succeeds only while a reader has it open, and writes nothing.
    fn at_point(fifo: &Path) -> bool {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(fifo)
            .is_ok()
    }

    fn alive(pid: u32) -> bool {
        crate::proc_group::alive(pid)
    }

    fn kill(pid: u32) {
        rustix::process::kill_process(
            rustix::process::Pid::from_raw(i32::try_from(pid).unwrap()).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
    }

    /// How a start ended: whether as taken, and what it said.
    type Ended = Result<PathBuf, (bool, String)>;

    /// A start of `NAME` in `place`, on a thread of its own.
    fn start_on(
        place: Place,
        state: &Path,
        cwd: &Path,
        notes: impl StartNotes + Send + 'static,
    ) -> std::thread::JoinHandle<Ended> {
        let (state, cwd) = (state.to_path_buf(), cwd.to_path_buf());
        std::thread::spawn(move || {
            crate::state::with_state_root(&state, || {
                start_noting(
                    Some(place),
                    NAME,
                    vec!["/bin/sh".into()],
                    &cwd,
                    (24, 80),
                    notes,
                )
                .map_err(|e| (e.downcast_ref::<NameTaken>().is_some(), format!("{e:#}")))
            })
        })
    }

    /// Notes that tell the test the jar is slow, and stop once it says so.
    #[derive(Clone, Default)]
    struct Waiter {
        slow: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
    }

    impl StartNotes for Waiter {
        fn slow(&mut self, _secs: u64) {
            self.slow.store(true, Ordering::SeqCst);
        }
        fn stopped(&mut self) -> bool {
            self.stop.load(Ordering::SeqCst)
        }
    }

    /// Owner's ruling 1: a start whose own jar exited didn't start, and says
    /// how it exited; it takes no other name.
    #[test]
    fn a_start_whose_jar_exits_says_how_and_takes_no_other_name() {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("se");
        let binary = dir.path().join("exits");
        crate::fork_lock::write_program(&binary, "#!/bin/sh\nexit 3\n").unwrap();
        let place = place(dir.path(), state.path(), binary, Duration::from_secs(3600));
        let ended = start_on(place, state.path(), dir.path(), || {})
            .join()
            .unwrap();
        let (taken, why) = ended.expect_err("its jar exited at once");
        assert!(
            !taken,
            "a start whose own jar exited was read as taken: {why}"
        );
        assert!(
            why.contains("didn't start") && why.contains("exit status: 3"),
            "a start whose own jar exited didn't say how: {why}"
        );
    }

    /// The refuter's finding 1: the start's own jar binds, takes the start's
    /// connection into its queue (held at `accepting`) and dies before its
    /// welcome. The start didn't start; the name is no one's.
    #[test]
    fn a_start_whose_jar_binds_and_dies_before_its_welcome_didnt_start() {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("sb");
        let held = held_at(dir.path(), "accepting");
        let place = place(dir.path(), state.path(), held, Duration::from_secs(3600));
        let fifo = dir.path().join("accepting");
        let started = start_on(place, state.path(), dir.path(), || {});
        crate::patience::until(
            "the jar to hold the start's connection, or the start to end",
            LOOK,
            || started.is_finished() || at_point(&fifo),
        );
        assert!(
            !started.is_finished(),
            "the start ended before its jar held its connection"
        );
        kill(jar_pid(dir.path()).expect("the held jar wrote its pid"));
        crate::patience::until("the start to end", LOOK, || started.is_finished());
        let (taken, why) = started
            .join()
            .unwrap()
            .expect_err("its jar died before its welcome");
        assert!(
            !taken && why.contains("didn't start"),
            "the start's own jar bound and died before its welcome, and the start called it another session's: {why}"
        );
    }

    /// The refuter's finding 2, and the owner's rule: a clock may bound a
    /// wait, never conclude a fact. The start's own jar, bound and holding
    /// its lock, is slow to welcome (held at `accepting`) past the start's
    /// hold; the start waits on, and has the name once the jar answers.
    #[test]
    fn a_start_whose_jar_is_slow_to_welcome_is_not_called_taken_by_a_clock() {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("ss");
        let held = held_at(dir.path(), "accepting");
        let hold = Duration::from_secs(2);
        let place = place(dir.path(), state.path(), held, hold);
        let fifo = dir.path().join("accepting");
        let started = start_on(place, state.path(), dir.path(), || {});
        crate::patience::until(
            "the jar to hold the start's connection, or the start to end",
            LOOK,
            || started.is_finished() || at_point(&fifo),
        );
        // Held past the start's hold, and past the least a connection waits
        // for its welcome (`spyc_jar::client`'s 5 s, which a check there keeps
        // under 10 s): a hold, not a verdict, since a sleep lasts at least
        // this long however loaded the machine.
        std::thread::sleep((hold * 2).max(Duration::from_secs(10)));
        assert!(
            !started.is_finished(),
            "the start's own jar, bound with its lock held, was given up on when the hold ran out: {:?}",
            started.join().unwrap()
        );
        {
            use std::io::Write;
            let mut go = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
            go.write_all(b"!").unwrap();
        }
        crate::patience::until("the start to end", LOOK, || started.is_finished());
        let ended = started.join().unwrap();
        assert!(
            ended.is_ok(),
            "a slow welcome cost the start its name: {ended:?}"
        );
    }

    /// Owner's ruling 1: a start that can't read who holds its name (a
    /// socket there with no lock file beside it, which no jar answers at)
    /// says so and refuses; it isn't taken, so it takes no other name.
    #[test]
    fn a_start_that_cant_tell_who_holds_its_name_refuses_without_taking_another() {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("sc");
        let place = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(60),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        let ended = start_on(place, state.path(), dir.path(), || {})
            .join()
            .unwrap();
        let (taken, why) = ended.expect_err("no start where the holder can't be read");
        assert!(
            !taken && why.contains("can't tell"),
            "a start that couldn't read its name's holder read it as taken: {why}"
        );
    }

    /// Owner's ruling 1: a live jar of another session holds the name's lock
    /// (unbound, held at `lock-taken`): the start is taken, and that jar
    /// and its token are left alone.
    #[test]
    fn a_start_where_another_live_jar_holds_the_lock_is_taken() {
        use spyc_jar::lock::{LockState, state as lock_state};
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("st");
        let held = held_at(dir.path(), "lock-taken");
        let theirs = place(dir.path(), state.path(), held, Duration::from_secs(3600));
        let socket = socket_in(&theirs.prepare_sessions().unwrap(), NAME).unwrap();
        let token = super::super::tokens::new().unwrap();
        crate::state::with_state_root(state.path(), || {
            super::super::tokens::save(&theirs, &socket, &token).unwrap();
        });
        let start = spyc_jar::cli::Start {
            token: token.clone(),
            socket: socket.clone(),
            cwd: Some(dir.path().to_path_buf()),
            rows: 24,
            cols: 80,
            hold: None,
            exit_linger: None,
            argv: vec!["/bin/sh".into()],
        };
        let mut other = std::process::Command::new(&theirs.binary)
            .args(["--wire", &spyc_jar::proto::VERSION.to_string()])
            .stdin(crate::child_io::input(&start.encode()).unwrap())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .fork_spawn()
            .unwrap();
        crate::patience::until("the other session's jar to take its lock", LOOK, || {
            lock_state(&socket) == LockState::Held
        });
        let ours = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(60),
        );
        let ended = start_on(ours.clone(), state.path(), dir.path(), || {})
            .join()
            .unwrap();
        let alive_after = other.try_wait().unwrap().is_none();
        let kept = crate::state::with_state_root(state.path(), || {
            super::super::tokens::load(&ours, &socket)
        });
        let _ = other.kill();
        let _ = other.wait();
        assert!(
            matches!(ended, Err((true, _))),
            "a live holder's name wasn't taken: {ended:?}"
        );
        assert!(alive_after, "the other session's jar was ended");
        assert_eq!(
            kept.as_deref(),
            Some(&token[..]),
            "the other session's token was touched"
        );
    }

    /// Owner's ruling 2: a jar that never welcomes is waited for with no
    /// time limit; the start says it hasn't answered, and once the one who
    /// asked stops waiting it ends its own jar, by that jar's pid and no
    /// other way, and says it stopped. A process going by the jar's name
    /// is left alone.
    #[test]
    fn a_start_stopped_while_its_jar_never_answers_ends_its_own_jar() {
        use std::os::unix::process::CommandExt;
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("sw");
        let held = held_at(dir.path(), "accepting");
        let place = place(dir.path(), state.path(), held, Duration::from_secs(1));
        // A process going by the jar's name: a shell whose arguments name it,
        // since a multi-call `sleep` dispatches on its own `argv[0]`; in a
        // group of its own, ended with the test.
        let mut decoy = std::process::Command::new("sh")
            .args(["-c", "sleep 3600; :", &format!("spyc-jar {NAME}")])
            .process_group(0)
            .fork_spawn()
            .unwrap();
        let notes = Waiter::default();
        let started = start_on(place, state.path(), dir.path(), notes.clone());
        crate::patience::until(
            "the start to say its jar hasn't answered, or end",
            LOOK,
            || started.is_finished() || notes.slow.load(Ordering::SeqCst),
        );
        let said = notes.slow.load(Ordering::SeqCst);
        let jar = jar_pid(dir.path());
        notes.stop.store(true, Ordering::SeqCst);
        crate::patience::until("the start to end once stopped", LOOK, || {
            started.is_finished()
        });
        let ended = started.join().unwrap();
        let decoy_alive = decoy.try_wait().unwrap().is_none();
        let _ = rustix::process::kill_process_group(
            rustix::process::Pid::from_raw(i32::try_from(decoy.id()).unwrap()).unwrap(),
            rustix::process::Signal::KILL,
        );
        let _ = decoy.wait();
        assert!(
            said,
            "the start never said its jar hadn't answered: {ended:?}"
        );
        let (taken, why) = ended.expect_err("a start stopped while its jar never answered");
        assert!(
            !taken && why.contains("stopped waiting"),
            "a stopped start didn't say it stopped waiting: {why}"
        );
        let jar = jar.expect("the held jar wrote its pid");
        assert!(
            !alive(jar),
            "the start's own jar {jar} runs on after the stop"
        );
        assert!(
            decoy_alive,
            "a process going by the jar's name was ended too"
        );
    }
}
