//! Whose jar holds a session's name, told from facts with no deadline
//! (#1742): a start whose own jar exited didn't start, a start whose name
//! another live jar holds is taken, one that can't read the holder says so,
//! and no clock decides any of them. The jars here are this build's, held at
//! a debug build's pause points.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use super::super::place::Place;
    use super::super::session::{NameTaken, StartNotes, clear_for, socket_in, start_noting};
    use super::super::test_dir::{HeldElsewhere, TestDir, built_jar, dead_socket};
    use crate::fork_lock::Fork as _;
    use spyc_jar::lock::Holder;
    use spyc_jar::pause::Gate;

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
        held_at_each(dir, &[point])
    }

    /// A jar in `dir` that stops at each pause point of `points` it
    /// reaches (their FIFOs made there), its pid written to `dir/jar-pid`.
    fn held_at_each(dir: &Path, points: &[&str]) -> PathBuf {
        for point in points {
            assert!(
                std::process::Command::new("mkfifo")
                    .arg(dir.join(point))
                    .fork_status()
                    .unwrap()
                    .success()
            );
        }
        let held = dir.join(format!("held-at-{}", points.join("-")));
        crate::fork_lock::write_program(
            &held,
            format!(
                "#!/bin/sh\necho $$ > '{dir}/jar-pid'\nSPYC_JAR_PAUSE={points} SPYC_JAR_PAUSE_DIR='{dir}' exec '{jar}' \"$@\"\n",
                dir = dir.display(),
                points = points.join(","),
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
        start_running(vec!["/bin/sh".into()], place, state, cwd, notes)
    }

    /// [`start_on`], its jar running `argv`.
    fn start_running(
        argv: Vec<String>,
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
                    crate::pane::jar::session::Program(argv, Vec::new()),
                    &cwd,
                    (24, 80),
                    notes,
                )
                .map_err(|e| (e.downcast_ref::<NameTaken>().is_some(), format!("{e:#}")))
            })
        })
    }

    /// How a start on a thread of its own ended, waited for through
    /// `patience`: a start waits for its jar with no time limit, and a test
    /// fails at the hang guard rather than wait as long.
    fn wait_for(started: std::thread::JoinHandle<Ended>) -> Ended {
        crate::patience::until("the start to end", LOOK, || started.is_finished());
        started.join().unwrap()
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

    /// A start whose own jar exited didn't start, and says how it exited; it
    /// takes no other name.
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

    /// The token file of the jar at `socket`, and its owner record, as they
    /// are: each `None` when it isn't there.
    fn token_kept(state: &Path, socket: &Path) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
        let stem = socket.file_stem().unwrap();
        let read = |dir: &str| std::fs::read(state.join(dir).join(stem)).ok();
        (read("jar-tokens"), read("jar-token-owners"))
    }

    /// A start whose jar's binary is as `make` leaves it in spyc's state,
    /// which it names, fails before that jar runs, for `why`: the token file
    /// it found, with a token kept and with none, is left as it was (#2151).
    fn a_start_that_never_ran_its_jar_leaves_the_token(make: impl Fn(&Path) -> PathBuf, why: &str) {
        let left: Vec<_> = [Some(b"the session's before".as_slice()), None]
            .into_iter()
            .map(|kept| {
                let (state, dir) = (tempfile::tempdir().unwrap(), TestDir::new("tn"));
                let binary = make(state.path());
                let hold = Duration::from_secs(3600);
                let place = place(dir.path(), state.path(), binary, hold);
                let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
                if let Some(kept) = kept {
                    crate::state::with_state_root(state.path(), || {
                        super::super::tokens::save(&place, &socket, kept).unwrap();
                    });
                }
                let before = token_kept(state.path(), &socket);
                assert_eq!(before.0.as_deref(), kept, "premise: the token kept there");
                assert_eq!(before.1.is_some(), kept.is_some(), "premise: its owner");
                let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
                assert!(
                    matches!(&ended, Err((false, said)) if said.contains(why)),
                    "premise: the start fails as {why:?}: {ended:?}"
                );
                token_kept(state.path(), &socket) == before
            })
            .collect();
        assert_eq!(
            left,
            [true, true],
            "a start that never ran its jar didn't leave the token file as it found it \
             (a token kept there, none kept)"
        );
    }

    /// #2151: `spyc-jar` gone, as in the middle of a reinstall: the spawn
    /// fails, and the token file is as the start found it.
    #[test]
    fn a_start_whose_jar_binary_is_missing_gives_back_the_token_it_found() {
        a_start_that_never_ran_its_jar_leaves_the_token(
            |state| state.join("no-spyc-jar"),
            "No such file or directory",
        );
    }

    /// #2151: a `spyc-jar` kept in spyc's state that others may write is
    /// refused before it is run, and the token file is as the start found it.
    #[test]
    fn a_start_refused_a_binary_others_can_write_gives_back_the_token_it_found() {
        use std::os::unix::fs::PermissionsExt;
        a_start_that_never_ran_its_jar_leaves_the_token(
            |state| {
                let open = state.join("open-jar");
                crate::fork_lock::write_program(&open, "#!/bin/sh\nexit 3\n").unwrap();
                std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
                open
            },
            "it was moved aside",
        );
    }

    /// #2119: a `spyc-jar` kept in spyc's state is run from the state root
    /// spyc's start checked and holds: with a link to another folder swapped in
    /// for the root since, whose file at that path only exits, the session's
    /// jar still runs.
    #[test]
    fn a_session_jars_binary_is_run_from_the_held_state_root() {
        use std::os::unix::fs::PermissionsExt;
        let (tmp, dir) = (tempfile::tempdir().unwrap(), TestDir::new("hr"));
        let (root, mine) = (tmp.path().join("spyc"), tmp.path().join("mine"));
        let kept = Path::new("jar-bin/e/spyc-jar");
        for top in [&root, &mine] {
            std::fs::create_dir_all(top.join(kept).parent().unwrap()).unwrap();
        }
        for own in [root.clone(), root.join("jar-bin"), root.join("jar-bin/e")] {
            std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        crate::fork_lock::copy_program(built_jar(), root.join(kept)).unwrap();
        std::fs::set_permissions(root.join(kept), std::fs::Permissions::from_mode(0o700)).unwrap();
        super::super::warmed(root.join(kept));
        crate::fork_lock::write_program(mine.join(kept), "#!/bin/sh\nexit 3\n").unwrap();
        crate::state::private::settle_root_at(&root).expect("this user's own state directory");
        std::fs::rename(&root, tmp.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(&mine, &root).unwrap();
        let hold = Duration::from_secs(3600);
        let place = place(dir.path(), &root, root.join(kept), hold);
        let ended = wait_for(start_on(place, &root, dir.path(), || {}));
        assert!(
            ended.is_ok(),
            "the start ran the binary the link swapped in for the state root leads to: {ended:?}"
        );
    }

    /// A start whose jar fails leaves the token another starter, which
    /// skipped the start lock, kept over its own meanwhile: that one's jar
    /// may run, and only that token reaches it.
    #[test]
    fn a_failed_start_leaves_a_token_another_starter_kept_over_its_own() {
        let (state, dir) = (tempfile::tempdir().unwrap(), TestDir::new("to"));
        let binary = dir.path().join("another-starters");
        let token = state.path().join("jar-tokens").join(NAME);
        crate::fork_lock::write_program(
            &binary,
            format!(
                "#!/bin/sh\nprintf 'the other starter' > '{}'\nexit 1\n",
                token.display()
            ),
        )
        .unwrap();
        let hold = Duration::from_secs(3600);
        let place = place(dir.path(), state.path(), binary, hold);
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        crate::state::with_state_root(state.path(), || {
            super::super::tokens::save(&place, &socket, b"the session's before").unwrap();
        });
        let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
        assert!(
            matches!(&ended, Err((false, _))),
            "premise: the start fails: {ended:?}"
        );
        assert_eq!(
            token_kept(state.path(), &socket).0.as_deref(),
            Some(b"the other starter".as_slice()),
            "a failed start replaced the token another starter kept"
        );
    }

    /// Notes that panic once the jar runs: the start asks `stopped` only
    /// then.
    struct PanicsOnceItRuns;

    impl StartNotes for PanicsOnceItRuns {
        fn stopped(&mut self) -> bool {
            panic!("the asker panicked");
        }
    }

    /// A start that panics once its jar runs leaves that jar its token: the
    /// jar runs on, and nothing else reaches it.
    #[test]
    fn a_start_that_panics_once_its_jar_runs_leaves_the_jar_its_token() {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("tp");
        let place = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(3600),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        let started = start_on(place, state.path(), dir.path(), PanicsOnceItRuns);
        crate::patience::until("the start to panic", LOOK, || started.is_finished());
        assert!(started.join().is_err(), "premise: the start panicked");
        crate::patience::until("its jar to answer", LOOK, || {
            spyc_jar::client::answers_now(&socket)
        });
        let token = token_kept(state.path(), &socket)
            .0
            .expect("a jar that runs lost its token");
        let owned = super::super::place::connect(
            &socket,
            spyc_jar::proto::Role::Owner,
            crate::patience::HANG_GUARD,
            &token,
        );
        assert!(
            owned.is_ok(),
            "the token kept isn't the running jar's: {:?}",
            owned.err()
        );
    }

    /// A start whose jar doesn't speak this wire version (it says so and
    /// exits 75 before it reads anything) names that in the words a tab's
    /// start uses, not as a bare exit, with the tab's hint to check spyc's
    /// installation.
    #[test]
    fn a_start_whose_jar_doesnt_speak_this_wire_says_so() {
        use spyc_jar::cli::WIRE_NOT_SERVED;
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("sw");
        let binary = dir.path().join("other-wire");
        let program = format!("#!/bin/sh\necho 'another wire' >&2\nexit {WIRE_NOT_SERVED}\n");
        crate::fork_lock::write_program(&binary, program).unwrap();
        let place = place(dir.path(), state.path(), binary, Duration::from_secs(3600));
        let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
        let words = format!("doesn't speak wire version {}", spyc_jar::proto::VERSION);
        assert!(
            matches!(&ended, Err((false, why))
                if why.contains("didn't start") && why.contains(&words)
                    && why.contains("Check spyc's installation: spyc-jar belongs beside spyc")),
            "a start whose jar doesn't speak this wire version didn't say so: {ended:?}"
        );
    }

    /// The start's own jar binds, takes the start's connection into its queue
    /// (held at `accepting`) and dies before its welcome. The start didn't
    /// start; the name is no one's.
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

    /// A clock may bound a wait, never conclude a fact. The start's own jar,
    /// bound and holding its lock, is slow to welcome (held at `accepting`)
    /// past the start's hold; the start waits on, and has the name once the
    /// jar answers.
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

    /// A start that can't tell who holds its name refuses, naming the socket,
    /// and isn't taken, so it takes no other name. Here a socket with no lock
    /// file beside it, something listening there, turns a connection away
    /// with `EACCES` (its mode lets no one connect): only a refusal
    /// (`ECONNREFUSED`) says nothing listens.
    #[test]
    fn a_start_that_cant_tell_who_holds_its_name_refuses_without_taking_another() {
        use std::os::unix::fs::PermissionsExt;
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("sc");
        let place = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(60),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        let _listening = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o000)).unwrap();
        let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
        let (taken, why) = ended.expect_err("no start where the holder can't be read");
        assert!(
            !taken && why.contains("can't tell"),
            "a start that couldn't read its name's holder read it as taken: {why}"
        );
        assert!(
            why.contains(&socket.display().to_string()),
            "a start that can't tell who holds its name didn't name the socket: {why}"
        );
        assert!(
            socket.symlink_metadata().is_ok(),
            "a socket the start couldn't tell about was removed"
        );
    }

    /// A live jar of another session holds the name's lock (unbound, held at
    /// `lock-taken`): the start is taken, and that jar and its token are left
    /// alone.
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

    /// A jar that never welcomes is waited for with no time limit; the start
    /// says it hasn't answered, and once the one who asked stops waiting it
    /// ends its own jar, by that jar's pid and no other way, and says it
    /// stopped. A process going by the jar's name is left alone.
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
        let jar = said.then(|| super::super::test_dir::written_pid(dir.path()));
        notes.stop.store(true, Ordering::SeqCst);
        crate::patience::until("the start to end once stopped", LOOK, || {
            started.is_finished()
        });
        let ended = started.join().unwrap();
        let decoy_alive = decoy.try_wait().unwrap().is_none();
        // Its group is its own from its spawn (`process_group(0)`), so this
        // reaches it; gone already only if the start ended it too.
        let decoy_pid = rustix::process::Pid::from_raw(i32::try_from(decoy.id()).unwrap()).unwrap();
        crate::test_jars::ended_or_gone(
            rustix::process::kill_process_group(decoy_pid, rustix::process::Signal::KILL),
            "the decoy's group",
            decoy_pid,
        );
        decoy.wait().expect("the decoy, our child, is reaped");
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

    /// The pid a program noted in `at`, once it has.
    fn noted_pid(at: &Path) -> Option<u32> {
        let noted = std::fs::read_to_string(at).ok()?;
        noted.strip_suffix('\n')?.parse().ok()
    }

    /// Notes that don't want the jar once its program has written its pid.
    struct Unwanted(PathBuf);

    impl StartNotes for Unwanted {
        fn keeps(&mut self) -> bool {
            crate::patience::until("the jar's program to run", LOOK, || {
                noted_pid(&self.0).is_some()
            });
            false
        }
    }

    /// A start no longer wanted once its jar runs ends that jar and, before it
    /// returns, the program in it, one that ignores its terminal's end too;
    /// the name is free then.
    #[test]
    fn a_start_unwanted_once_it_runs_leaves_no_jar_and_no_program() {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("su");
        let place = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(3600),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        let noted = dir.path().join("program");
        let runs_on = crate::test_programs::outlives_its_terminal_noting_pid(&noted, dir.path());
        let argv = vec!["/bin/sh".into(), "-c".into(), format!("exec {runs_on}")];
        let notes = Unwanted(noted.clone());
        let ended = wait_for(start_running(argv, place, state.path(), dir.path(), notes));
        let program = noted_pid(&noted).unwrap();
        let runs = alive(program);
        if runs {
            kill(program);
        }
        let (taken, why) = ended.expect_err("a start unwanted once its jar ran");
        assert!(!taken && why.contains("stopped waiting"), "{why}");
        assert!(!runs, "its program {program} runs on: {why}");
        let holder = spyc_jar::lock::holder(&socket);
        assert!(
            matches!(holder, Holder::Free | Holder::Missing),
            "{holder:?}"
        );
    }

    /// End the jar holding the name's lock at `socket`, by the pid holding
    /// it, and wait for its lock to go; `reader`, a process reading the lock,
    /// is no jar. The start doesn't reap its jar, so its pid stays until the
    /// test process ends.
    fn end_jar_at(socket: &Path, reader: Option<u32>) {
        let mut jar = None;
        crate::patience::until("the name's lock to read as a jar's, or free", LOOK, || {
            match spyc_jar::lock::holder(socket) {
                Holder::Held(pid) if Some(pid) == reader => false,
                Holder::Held(pid) => {
                    jar = Some(pid);
                    true
                }
                _ => true,
            }
        });
        if let Some(pid) = jar {
            kill(pid);
            crate::patience::until("the ended jar's lock to go", LOOK, || {
                spyc_jar::lock::holder(socket) != Holder::Held(pid)
            });
        }
    }

    /// The writer's end of the pause point FIFO `fifo`, opened once the jar
    /// is there (the open succeeds only while the jar has it open to read)
    /// and held: the jar goes on once it is dropped. `None` when the start
    /// ended first.
    fn at_pause(fifo: &Path, started: &std::thread::JoinHandle<Ended>) -> Option<Gate> {
        let mut opened = None;
        let point = fifo.file_name().unwrap().display();
        crate::patience::until(
            &format!("the jar at its pause point {point}, or the start to end"),
            LOOK,
            || {
                opened = Gate::open_now(fifo).ok();
                opened.is_some() || started.is_finished()
            },
        );
        opened
    }

    /// A crash's leftovers at the name, a socket nothing listens at, with its
    /// lock file and nothing holding it, or with no lock file (a cleaner of
    /// the runtime directory took it, or a jar from before the lock left the
    /// socket), are no one's. The start starts there, its jar taking the
    /// name's lock and then the socket's place.
    fn starts_at_a_dead_socket(tag: &str, lock_file: bool) {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new(tag);
        let place = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(60),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        dead_socket(&socket);
        if lock_file {
            std::fs::write(spyc_jar::lock::path(&socket), b"").unwrap();
        }
        let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
        let answers = spyc_jar::client::answers_now(&socket);
        end_jar_at(&socket, None);
        assert!(
            ended.is_ok(),
            "a start at a dead socket (its lock file there: {lock_file}) didn't start: {ended:?}"
        );
        assert!(answers, "the start's jar doesn't answer at the name");
    }

    #[test]
    fn a_start_at_a_dead_socket_with_no_lock_file_starts() {
        starts_at_a_dead_socket("d0", false);
    }

    #[test]
    fn a_start_at_a_dead_socket_whose_lock_is_free_starts() {
        starts_at_a_dead_socket("d1", true);
    }

    /// Two starts at one dead socket with no lock file; exactly one starts,
    /// and the other finds the winner's jar holding the name: taken.
    #[test]
    fn two_starts_at_a_dead_socket_with_no_lock_file_one_starts_and_one_is_taken() {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("d2");
        let place = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(60),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        dead_socket(&socket);
        let starts = [
            start_on(place.clone(), state.path(), dir.path(), || {}),
            start_on(place, state.path(), dir.path(), || {}),
        ];
        let ended: Vec<Ended> = starts.into_iter().map(wait_for).collect();
        end_jar_at(&socket, None);
        let started = ended.iter().filter(|e| e.is_ok()).count();
        let taken = ended.iter().filter(|e| matches!(e, Err((true, _)))).count();
        assert!(
            started == 1 && taken == 1,
            "two starts at a dead socket with no lock file: {ended:?}"
        );
    }

    /// Only the jar holding the name's lock removes a dead socket there, and
    /// removing it lets go of nothing. While the jar holds its lock
    /// (`lock-taken`) the dead socket is still there, so the start removed
    /// nothing; once the jar has removed it (`stale-removed`), its lock still
    /// reads held by it from another process. An `fcntl` lock is the
    /// process's: had the jar opened the lock file again and closed it, it
    /// would hold the lock no more. Another process holding the test's end of
    /// the pause point doesn't keep the jar there.
    #[test]
    fn a_jar_holds_the_names_lock_after_it_removes_a_dead_socket() {
        use std::os::unix::fs::MetadataExt;
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("dr");
        let held = held_at_each(dir.path(), &["lock-taken", "stale-removed"]);
        let place = place(dir.path(), state.path(), held, Duration::from_secs(3600));
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        dead_socket(&socket);
        let dead = socket.symlink_metadata().unwrap().ino();
        let started = start_on(place, state.path(), dir.path(), || {});
        let Some(locked) = at_pause(&dir.path().join("lock-taken"), &started) else {
            panic!(
                "the start ended before its jar held the name's lock: {:?}",
                started.join().unwrap()
            );
        };
        let jar = jar_pid(dir.path()).expect("the held jar wrote its pid");
        assert_eq!(
            spyc_jar::lock::holder(&socket),
            Holder::Held(jar),
            "premise: the jar holds the name's lock at lock-taken"
        );
        assert_eq!(
            socket.symlink_metadata().map(|m| m.ino()).ok(),
            Some(dead),
            "the dead socket went before the jar held the name's lock"
        );
        let _copy = HeldElsewhere::hold(&dir.path().join("lock-taken"));
        drop(locked);
        let Some(removed) = at_pause(&dir.path().join("stale-removed"), &started) else {
            panic!(
                "the start ended before its jar removed the dead socket: {:?}",
                started.join().unwrap()
            );
        };
        let gone = socket.symlink_metadata().is_err();
        let holder = spyc_jar::lock::holder(&socket);
        drop(removed);
        if holder != Holder::Held(jar) {
            // Its start waits on for a jar holding the lock, with no time
            // limit: ended, the jar ends it.
            kill(jar);
        }
        crate::patience::until("the start to end", LOOK, || started.is_finished());
        let ended = started.join().unwrap();
        let after = spyc_jar::lock::holder(&socket);
        if after == Holder::Held(jar) {
            kill(jar);
        }
        assert!(gone, "the jar at stale-removed left the dead socket there");
        assert_eq!(
            holder,
            Holder::Held(jar),
            "the jar let go of the name's lock as it removed the dead socket"
        );
        assert!(ended.is_ok(), "the start didn't start: {ended:?}");
        assert_eq!(
            after,
            Holder::Held(jar),
            "the started jar doesn't hold its lock"
        );
    }

    /// What [`a_lock_reader`] reads: how, the socket whose lock it reads,
    /// and the directory it says it is ready in.
    const READ_HOW: &str = "SPYC_TEST_LOCK_READ_HOW";
    const READ_SOCKET: &str = "SPYC_TEST_LOCK_READ_SOCKET";
    const READ_DIR: &str = "SPYC_TEST_LOCK_READ_DIR";

    /// Another process of this test binary reading the lock at a socket
    /// ([`a_lock_reader`]), stopped and reaped when dropped, a panic's
    /// unwinding included.
    struct Reader {
        child: std::process::Child,
        stop: PathBuf,
    }

    impl Reader {
        /// A reader of the lock at `socket`, as `how` says, its files in
        /// `dir`; started once it says so there.
        fn start(how: &str, socket: &Path, dir: &Path) -> Self {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "pane::jar::session_start_tests::checks::a_lock_reader",
                    "--ignored",
                    "--nocapture",
                    "--test-threads=1",
                    "-q",
                ])
                .env(READ_HOW, how)
                .env(READ_SOCKET, socket)
                .env(READ_DIR, dir)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null());
            let reader = Self {
                child: crate::test_jars::in_this_slot(&mut command)
                    .fork_spawn()
                    .unwrap(),
                stop: dir.join("stop"),
            };
            crate::patience::until("the reader to start reading", LOOK, || {
                dir.join("reading").exists()
            });
            reader
        }
    }

    impl Drop for Reader {
        fn drop(&mut self) {
            let _ = std::fs::write(&self.stop, b"");
            drop(self.child.stdin.take());
            let _ = self.child.wait();
        }
    }

    /// Run by the reader tests in a process of their own: a reader of a
    /// jar's lock, as every spyc is. `hold` takes a read lock, as
    /// `lock::state` does for its moment, and keeps it until its input ends;
    /// `loop` calls `lock::state` again and again until `stop` is there or
    /// the test that started it has gone.
    #[test]
    #[ignore = "a process the lock reader tests start"]
    fn a_lock_reader() {
        use std::io::Read as _;
        let (Some(how), Some(socket), Some(dir)) = (
            std::env::var_os(READ_HOW),
            std::env::var_os(READ_SOCKET).map(PathBuf::from),
            std::env::var_os(READ_DIR).map(PathBuf::from),
        ) else {
            return;
        };
        if how == "hold" {
            let file = std::fs::File::open(spyc_jar::lock::path(&socket)).unwrap();
            rustix::fs::fcntl_lock(&file, rustix::fs::FlockOperation::LockShared).unwrap();
            std::fs::write(dir.join("reading"), b"").unwrap();
            let _ = std::io::stdin().read_to_end(&mut Vec::new());
        } else {
            let parent = rustix::process::getppid();
            std::fs::write(dir.join("reading"), b"").unwrap();
            while !dir.join("stop").exists() && rustix::process::getppid() == parent {
                for _ in 0..256 {
                    let _ = spyc_jar::lock::state(&socket);
                }
            }
        }
    }

    /// A process that only reads the name's lock (`lock::state` takes a read
    /// lock for its moment, and every spyc's launch reads every session's)
    /// holds no jar there. Beside a killed jar's leftovers, its socket and
    /// its lock file with nothing holding it, a reader holding a read lock is
    /// no holder: a start isn't taken, and its jar waits for the reader to
    /// let go, then runs (#1913).
    #[test]
    fn a_reader_of_the_names_lock_is_not_another_sessions_jar() {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("rh");
        let place = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(60),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        dead_socket(&socket);
        std::fs::write(spyc_jar::lock::path(&socket), b"").unwrap();
        let reader = Reader::start("hold", &socket, dir.path());
        let read = spyc_jar::lock::holder(&socket);
        let started = start_on(place, state.path(), dir.path(), || {});
        // A hold, not a verdict: a sleep lasts at least this long, so the
        // reader has kept its lock well past a second.
        std::thread::sleep(Duration::from_secs(3));
        let waited = !started.is_finished();
        drop(reader);
        let ended = wait_for(started);
        end_jar_at(&socket, None);
        assert_eq!(
            read,
            Holder::Free,
            "a process reading the name's lock was read as its holder"
        );
        assert!(
            waited && ended.is_ok(),
            "a process reading the name's lock, no jar, wasn't waited out (waited: {waited}): {ended:?}"
        );
    }

    /// The same with spyc's own reader: another process calls `lock::state`
    /// again and again, as another spyc's launch does, while the name is
    /// started again and again, each start's jar killed to leave its socket
    /// and lock file. No start is taken: no other jar is ever there.
    #[test]
    fn starts_beside_a_reader_of_the_names_lock_are_never_taken() {
        const STARTS: usize = 40;
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("rl");
        let place = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(60),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        let reader = Reader::start("loop", &socket, dir.path());
        let mut taken = Vec::new();
        for _ in 0..STARTS {
            match wait_for(start_on(place.clone(), state.path(), dir.path(), || {})) {
                Ok(_) => end_jar_at(&socket, Some(reader.child.id())),
                Err((true, why)) => taken.push(why),
                Err((false, _)) => {}
            }
        }
        drop(reader);
        assert!(
            taken.is_empty(),
            "{} of {STARTS} starts were refused as taken with only a reader of the lock there: {:?}",
            taken.len(),
            taken.first()
        );
    }

    /// A link planted at the name, to a socket that answers elsewhere, is no
    /// trusted jar's. The start can't tell, isn't taken, and removes nothing.
    #[test]
    fn a_link_at_the_name_to_a_live_socket_is_not_taken() {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("dl");
        let place = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(60),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        let elsewhere = dir.path().join("elsewhere.sock");
        let _live = std::os::unix::net::UnixListener::bind(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &socket).unwrap();
        let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
        assert!(
            matches!(&ended, Err((false, why)) if why.contains("can't tell")),
            "a link planted at the name: {ended:?}"
        );
        assert!(
            socket
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_symlink())
                && elsewhere.symlink_metadata().is_ok(),
            "the link, or the socket it leads to, was removed"
        );
    }

    /// spyc's own check before a start ([`clear_for`]) removes nothing at the
    /// name, whatever its lock says; only the jar holding the name's lock
    /// removes a socket there. Here the name's lock file is there and nothing
    /// holds it: `NAME`'s socket path in a sessions directory made in `dir`.
    fn at_a_free_lock(dir: &Path) -> PathBuf {
        let place = place(dir, dir, PathBuf::new(), Duration::from_secs(60));
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        std::fs::write(spyc_jar::lock::path(&socket), b"").unwrap();
        socket
    }

    /// A link at the name, its lock free: spyc's check leaves the link, and
    /// the socket it leads to.
    #[test]
    fn spycs_check_leaves_a_link_at_the_name_and_what_it_leads_to() {
        use std::os::unix::fs::FileTypeExt;
        let dir = TestDir::new("cl");
        let socket = at_a_free_lock(dir.path());
        let elsewhere = dir.path().join("elsewhere.sock");
        dead_socket(&elsewhere);
        std::os::unix::fs::symlink(&elsewhere, &socket).unwrap();
        assert_eq!(
            spyc_jar::lock::holder(&socket),
            Holder::Free,
            "premise: the name's lock is free"
        );
        let said = clear_for(&socket, NAME);
        assert!(
            socket
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_symlink()),
            "spyc's check removed the link at the name ({said:?})"
        );
        assert!(
            elsewhere
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_socket()),
            "spyc's check removed the socket the link at the name leads to ({said:?})"
        );
    }

    /// A file at the name that isn't a socket, its lock free: spyc's check
    /// leaves it as it was.
    #[test]
    fn spycs_check_leaves_a_file_at_the_name_that_isnt_a_socket() {
        let dir = TestDir::new("cf");
        let socket = at_a_free_lock(dir.path());
        std::fs::write(&socket, b"no jar's").unwrap();
        assert_eq!(
            spyc_jar::lock::holder(&socket),
            Holder::Free,
            "premise: the name's lock is free"
        );
        let said = clear_for(&socket, NAME);
        assert_eq!(
            std::fs::read(&socket).ok().as_deref(),
            Some(&b"no jar's"[..]),
            "spyc's check removed a file at the name that isn't a socket ({said:?})"
        );
    }

    /// A dead socket at the name, its lock free, in a directory that fails
    /// the ownership check (open to others): spyc's check leaves it.
    #[test]
    fn spycs_check_leaves_a_socket_in_a_directory_that_fails_the_ownership_check() {
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};
        let dir = TestDir::new("cu");
        let socket = at_a_free_lock(dir.path());
        dead_socket(&socket);
        let sessions = socket.parent().unwrap();
        std::fs::set_permissions(sessions, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            super::super::place::trusted_dir(sessions).is_err(),
            "premise: the sessions directory fails the ownership check"
        );
        assert_eq!(
            spyc_jar::lock::holder(&socket),
            Holder::Free,
            "premise: the name's lock is free"
        );
        let said = clear_for(&socket, NAME);
        assert!(
            socket
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_socket()),
            "spyc's check removed a socket in a directory that fails the ownership check ({said:?})"
        );
    }

    /// A start's jar takes the name's lock and binds; another spyc's check
    /// for the name then leaves its socket, which still answers.
    #[test]
    fn spycs_check_leaves_a_started_jars_socket_answering() {
        use std::os::unix::fs::MetadataExt;
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("cj");
        let place = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(60),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
        let bound = socket.symlink_metadata().map(|m| m.ino()).ok();
        let said = clear_for(&socket, NAME);
        let after = socket.symlink_metadata().map(|m| m.ino()).ok();
        let answers = spyc_jar::client::answers_now(&socket);
        end_jar_at(&socket, None);
        assert!(ended.is_ok(), "premise: the start started: {ended:?}");
        assert!(
            bound.is_some() && after == bound,
            "another spyc's check removed a started jar's socket ({said:?})"
        );
        assert!(
            answers,
            "a started jar's socket doesn't answer after another spyc's check ({said:?})"
        );
    }

    /// Whether a start ended refused, not taken, as can't tell, naming `path`.
    fn cant_tell_naming(ended: &Ended, path: &Path) -> bool {
        matches!(ended, Err((false, why))
            if why.contains("can't tell") && why.contains(&path.display().to_string()))
    }

    /// The name's lock file there and free, and at the name a socket that
    /// turns a connection away with `EACCES`: something listens, and its
    /// mode lets no one connect. spyc's check leaves it to the jar, which
    /// can't tell whether a jar listens there and refuses to run; the start
    /// says so as the jar does, naming the socket, and the socket stays.
    #[test]
    fn free_lock_and_a_socket_refusing_with_eacces_is_cant_tell_naming_it() {
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("fe");
        let place = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(60),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        let _listening = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::write(spyc_jar::lock::path(&socket), b"").unwrap();
        let reached = spyc_jar::client::reach_now(&socket);
        assert!(
            reached
                .as_ref()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied),
            "premise: a connection to the socket is turned away with EACCES: {reached:?}"
        );
        assert_eq!(
            spyc_jar::lock::holder(&socket),
            Holder::Free,
            "premise: the name's lock is free"
        );
        let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
        assert!(
            socket
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_socket()),
            "the socket was removed: {ended:?}"
        );
        assert!(
            cant_tell_naming(&ended, &socket),
            "a free lock and a socket turning a connection away with EACCES wasn't refused as can't tell naming the socket: {ended:?}"
        );
    }

    /// A listener at `path` whose backlog is full: on Linux a connection to
    /// it that doesn't wait fails with `EAGAIN`, not `ECONNREFUSED` (macOS
    /// refuses it as it does one to a socket nothing listens at).
    #[cfg(target_os = "linux")]
    fn busy_listener(path: &Path) -> (rustix::fd::OwnedFd, std::os::unix::net::UnixStream) {
        use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType};
        let listener = rustix::net::socket_with(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::CLOEXEC,
            None,
        )
        .unwrap();
        rustix::net::bind(&listener, &SocketAddrUnix::new(path).unwrap()).unwrap();
        rustix::net::listen(&listener, 0).unwrap();
        let filler = std::os::unix::net::UnixStream::connect(path).unwrap();
        let reached = spyc_jar::client::reach_now(path);
        assert!(
            reached
                .as_ref()
                .is_err_and(|e| e.kind() != std::io::ErrorKind::ConnectionRefused),
            "premise: a full backlog turns a connection away otherwise than refused: {reached:?}"
        );
        (listener, filler)
    }

    /// The name's lock file there and free, and at the name a listener whose
    /// backlog is full: the jar can't tell whether a jar listens there and
    /// refuses to run; the start says so as the jar does, naming the socket,
    /// and the socket stays.
    #[cfg(target_os = "linux")]
    #[test]
    fn free_lock_and_a_full_backlog_is_cant_tell_naming_it() {
        use std::os::unix::fs::FileTypeExt;
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("fb");
        let place = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(60),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        let _busy = busy_listener(&socket);
        std::fs::write(spyc_jar::lock::path(&socket), b"").unwrap();
        assert_eq!(
            spyc_jar::lock::holder(&socket),
            Holder::Free,
            "premise: the name's lock is free"
        );
        let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
        assert!(
            socket
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_socket()),
            "the socket was removed: {ended:?}"
        );
        assert!(
            cant_tell_naming(&ended, &socket),
            "a free lock and a socket whose backlog is full wasn't refused as can't tell naming the socket: {ended:?}"
        );
    }

    /// A jar whose refusal is hostile: control characters, escape sequences
    /// and a path longer than a tab shows. The start shows it as a client
    /// shows a refusal: no control character and so no escape, cut to
    /// `SHOWN_AT_MOST` characters with the cut marked, and still naming the
    /// path's start.
    #[test]
    fn a_jars_hostile_refusal_is_shown_cleaned_and_bounded() {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("fh");
        let long = format!("/{}", "ROSEMARY_THYME/".repeat(40));
        let hostile = dir.path().join("hostile-jar");
        crate::fork_lock::write_program(
            &hostile,
            format!(
                "#!/bin/sh\nprintf 'Error: can\\047t tell whether a jar listens on %s\\033[2J\\033]0;a title\\007\\r\\b; it stays\\n' '{long}' >&2\nexit 1\n"
            ),
        )
        .unwrap();
        let place = place(dir.path(), state.path(), hostile, Duration::from_secs(60));
        let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
        let Err((false, why)) = &ended else {
            panic!("a jar that refused to run didn't end its start as refused: {ended:?}");
        };
        let said = why.split_once("(exit status: 1): ").map(|(_, said)| said);
        assert!(
            said.is_some_and(|said| said.starts_with(
                "can't tell whether a jar listens on /ROSEMARY_THYME/ROSEMARY_THYME/"
            )),
            "the start didn't show the jar's refusal, naming the path's start: {why:?}"
        );
        assert!(
            !why.chars().any(char::is_control),
            "the start showed a control character of the jar's refusal: {why:?}"
        );
        assert!(
            said.is_some_and(
                |said| said.chars().count() <= spyc_jar::client::SHOWN_AT_MOST
                    && said.contains("… (+")
                    && said.ends_with(" more chars)")
            ),
            "the start showed the jar's refusal unbounded, or cut unmarked: {why:?}"
        );
    }

    /// A session jar's standard error, where it says why it refused to run,
    /// is a file with no name that only this user can read, `0600` at
    /// whatever umask this process has (`state::private_tests` runs it at
    /// each), where a plain create at the usual umask 022 is `0644`. Read
    /// through the jar's `/proc` entry while it waits at `lock-taken`.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_session_jars_error_file_is_this_users_alone() {
        use std::os::unix::fs::MetadataExt as _;
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("fq");
        let held = held_at(dir.path(), "lock-taken");
        let place = place(dir.path(), state.path(), held, Duration::from_secs(3600));
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        let started = start_on(place, state.path(), dir.path(), || {});
        let Some(locked) = at_pause(&dir.path().join("lock-taken"), &started) else {
            panic!(
                "the start ended before its jar held the name's lock: {:?}",
                started.join().unwrap()
            );
        };
        let jar = jar_pid(dir.path()).expect("the held jar wrote its pid");
        let errors = format!("/proc/{jar}/fd/2");
        let named = std::fs::read_link(&errors);
        let errors = std::fs::metadata(&errors);
        drop(locked);
        let ended = wait_for(started);
        end_jar_at(&socket, None);
        assert!(ended.is_ok(), "premise: the held jar started: {ended:?}");
        let errors = errors.expect("the jar's standard error");
        assert!(
            errors.nlink() == 0
                && named
                    .as_ref()
                    .is_ok_and(|p| p.to_string_lossy().ends_with(" (deleted)")),
            "the jar's error file has a name: {named:?}"
        );
        assert_eq!(
            errors.mode() & 0o777,
            0o600,
            "the jar's error file is open to other users"
        );
        assert_eq!(
            errors.uid(),
            rustix::process::getuid().as_raw(),
            "the jar's error file isn't this user's"
        );
    }

    /// The name's lock file there and free, of a mode that lets the jar read
    /// it but not take it (0400): the jar refuses to run, and the start says
    /// why as the jar does, the lock file it couldn't open and the cause.
    #[test]
    fn a_lock_file_the_jar_cant_take_is_named_with_its_cause() {
        use std::os::unix::fs::PermissionsExt;
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("fm");
        let place = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(60),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        let lock = spyc_jar::lock::path(&socket);
        std::fs::write(&lock, b"").unwrap();
        std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o400)).unwrap();
        assert_eq!(
            spyc_jar::lock::holder(&socket),
            Holder::Free,
            "premise: the name's lock is free"
        );
        let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
        assert!(
            matches!(&ended, Err((false, why))
                if why.contains(&lock.display().to_string()) && why.contains("Permission denied")),
            "a start whose jar couldn't take the name's lock didn't say why, naming the lock file: {ended:?}"
        );
    }

    /// The inode at `path`, not following a link: which file is there.
    fn ino(path: &Path) -> Option<u64> {
        use std::os::unix::fs::MetadataExt;
        path.symlink_metadata().map(|m| m.ino()).ok()
    }

    /// The jar `binary` started alone at `socket`, as any starter runs
    /// it, its standard error on `/dev/null`, tied to the test.
    fn jar_alone(binary: &Path, socket: &Path, cwd: &Path) -> std::process::Child {
        let start = spyc_jar::cli::Start {
            token: super::super::tokens::new().unwrap(),
            socket: socket.to_path_buf(),
            cwd: Some(cwd.to_path_buf()),
            rows: 24,
            cols: 80,
            hold: None,
            exit_linger: None,
            argv: vec!["/bin/sh".into()],
        };
        std::process::Command::new(binary)
            .args(["--wire", &spyc_jar::proto::VERSION.to_string()])
            .env(crate::test_jars::LIFELINE, crate::test_jars::lifeline())
            .stdin(crate::child_io::input(&start.encode()).unwrap())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .fork_spawn()
            .unwrap()
    }

    /// With the name's lock file there and free, spyc's check removes
    /// nothing. A dead socket of this user's in a trusted directory is still
    /// there, the same file, once the start's own jar holds the name's lock
    /// (`lock-taken`); the jar then removes it and starts.
    #[test]
    fn spycs_check_leaves_a_dead_socket_at_a_free_lock_for_the_jar() {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("cd");
        let held = held_at(dir.path(), "lock-taken");
        let place = place(dir.path(), state.path(), held, Duration::from_secs(3600));
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        dead_socket(&socket);
        std::fs::write(spyc_jar::lock::path(&socket), b"").unwrap();
        assert_eq!(
            spyc_jar::lock::holder(&socket),
            Holder::Free,
            "premise: the name's lock is free"
        );
        let dead = ino(&socket);
        let started = start_on(place, state.path(), dir.path(), || {});
        let Some(locked) = at_pause(&dir.path().join("lock-taken"), &started) else {
            panic!(
                "the start ended before its jar held the name's lock: {:?}",
                started.join().unwrap()
            );
        };
        let jar = jar_pid(dir.path()).expect("the held jar wrote its pid");
        let holder = spyc_jar::lock::holder(&socket);
        let at_lock = ino(&socket);
        drop(locked);
        let ended = wait_for(started);
        end_jar_at(&socket, None);
        assert_eq!(
            holder,
            Holder::Held(jar),
            "premise: the jar holds the name's lock at lock-taken"
        );
        assert_eq!(
            at_lock, dead,
            "spyc's check removed a dead socket at a free lock before the jar held the name's lock"
        );
        assert!(ended.is_ok(), "the start didn't start: {ended:?}");
    }

    /// A lock file of this user's of another mode (0000: no one reads it;
    /// 0400: read, never taken) beside a dead socket: whatever the start
    /// says, the socket stays, and the name isn't read as taken.
    #[test]
    fn a_lock_file_of_another_mode_leaves_the_socket() {
        use std::os::unix::fs::PermissionsExt;
        for mode in [0o000, 0o400] {
            let state = tempfile::tempdir().unwrap();
            let dir = TestDir::new("cm");
            let place = place(
                dir.path(),
                state.path(),
                built_jar(),
                Duration::from_secs(60),
            );
            let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
            dead_socket(&socket);
            let dead = ino(&socket);
            let lock = spyc_jar::lock::path(&socket);
            std::fs::write(&lock, b"").unwrap();
            std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(mode)).unwrap();
            let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
            assert_eq!(
                ino(&socket),
                dead,
                "mode {mode:o}: the dead socket was removed ({ended:?})"
            );
            assert!(
                !matches!(ended, Err((true, _))),
                "mode {mode:o}: read as taken: {ended:?}"
            );
        }
    }

    /// A live jar holds the name's lock and stops at `lock-taken`, a dead
    /// socket still at the name: spyc's check reads the name taken and
    /// removes nothing, the dead socket being the holder's to remove.
    #[test]
    fn spycs_check_leaves_a_dead_socket_whose_name_a_live_jar_holds() {
        use std::os::unix::fs::OpenOptionsExt;
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("ch");
        let held = held_at(dir.path(), "lock-taken");
        let place = place(
            dir.path(),
            state.path(),
            held.clone(),
            Duration::from_secs(3600),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        dead_socket(&socket);
        let dead = ino(&socket);
        let mut jar = jar_alone(&held, &socket, dir.path());
        let fifo = dir.path().join("lock-taken");
        let mut paused = None;
        crate::patience::until("the jar at lock-taken, or ended", LOOK, || {
            paused = std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&fifo)
                .ok();
            paused.is_some() || jar.try_wait().unwrap().is_some()
        });
        let holder = spyc_jar::lock::holder(&socket);
        let said = clear_for(&socket, NAME);
        let after = ino(&socket);
        let _ = jar.kill();
        let _ = jar.wait();
        drop(paused);
        assert_eq!(
            holder,
            Holder::Held(jar.id()),
            "premise: the jar holds the name's lock at lock-taken"
        );
        assert!(
            said.as_ref()
                .is_err_and(|e| e.downcast_ref::<NameTaken>().is_some()),
            "spyc's check at a name a live jar holds: {said:?}"
        );
        assert_eq!(
            after, dead,
            "spyc's check removed a dead socket at a name a live jar holds"
        );
    }

    /// A dead socket with no lock file in a sessions directory that fails the
    /// ownership check (mode 0755). The jar alone refuses to run, takes no
    /// lock there and leaves the socket; spyc's check can't tell, naming it,
    /// and spyc's start refuses and leaves it.
    #[test]
    fn a_dead_socket_in_a_directory_that_fails_the_ownership_check_is_left() {
        use std::os::unix::fs::PermissionsExt;
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("co");
        let place = place(
            dir.path(),
            state.path(),
            built_jar(),
            Duration::from_secs(60),
        );
        let sessions = place.prepare_sessions().unwrap();
        let socket = socket_in(&sessions, NAME).unwrap();
        dead_socket(&socket);
        let dead = ino(&socket);
        std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut jar = jar_alone(&built_jar(), &socket, dir.path());
        crate::patience::until("the jar alone to end", LOOK, || {
            jar.try_wait().unwrap().is_some()
        });
        let status = jar.try_wait().unwrap();
        let after_jar = ino(&socket);
        let lock_after_jar = spyc_jar::lock::path(&socket).symlink_metadata().is_ok();
        let checked = clear_for(&socket, NAME).map_err(|e| format!("{e:#}"));
        let after_check = ino(&socket);
        let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
        let after_start = ino(&socket);
        assert!(
            status.is_some_and(|s| !s.success()),
            "the jar ran in a directory that fails the ownership check: {status:?}"
        );
        assert_eq!(
            after_jar, dead,
            "the jar removed a dead socket in a directory that fails the ownership check"
        );
        assert!(
            !lock_after_jar,
            "the jar made the name's lock file in a directory that fails the ownership check"
        );
        assert!(
            checked.as_ref().is_err_and(
                |why| why.contains("can't tell") && why.contains(&socket.display().to_string())
            ),
            "spyc's check in a directory that fails the ownership check: {checked:?}"
        );
        assert_eq!(
            after_check, dead,
            "spyc's check removed a dead socket in a directory that fails the ownership check"
        );
        assert!(
            matches!(ended, Err((false, _))),
            "spyc's start in a directory that fails the ownership check: {ended:?}"
        );
        assert_eq!(
            after_start, dead,
            "spyc's start removed a dead socket in a directory that fails the ownership check"
        );
    }

    /// A FIFO at the name's lock path. spyc's check before a start opens the
    /// lock file to read who holds the name, and an open of a FIFO to read
    /// waits for a writer: the start doesn't wait there, and refuses as
    /// can't tell, naming the lock file. Past its hang guard the test opens a
    /// writer, which lets a start waiting there go on.
    #[test]
    fn a_fifo_at_the_names_lock_path_doesnt_hold_spycs_check() {
        use std::os::unix::fs::OpenOptionsExt;
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("cq");
        let place = place(
            dir.path(),
            state.path(),
            dir.path().join("no-jar"),
            Duration::from_secs(60),
        );
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        let lock = spyc_jar::lock::path(&socket);
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&lock)
                .fork_status()
                .unwrap()
                .success()
        );
        let started = start_on(place, state.path(), dir.path(), || {});
        crate::patience::until_seen(
            "the start at a FIFO at the name's lock path to end",
            LOOK,
            || started.is_finished(),
            || {
                let writer = std::fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(&lock);
                format!(
                    "spyc's check waits at the FIFO; a writer there to let it go on: {writer:?}"
                )
            },
        );
        let ended = started.join().unwrap();
        assert!(
            cant_tell_naming(&ended, &lock),
            "a start at a FIFO at the name's lock path wasn't refused as can't tell naming it: {ended:?}"
        );
    }

    /// The start's own jar holds the name's lock (stopped at `lock-taken`)
    /// while another's listener whose backlog is full is still at the name,
    /// which the jar refuses to run over. A start that connected there would
    /// wait on that backlog for ever: the start keeps asking whether to stop,
    /// and stops when told. Past its hang guard the test takes the backlog's
    /// connection, which lets a start waiting there go on.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_start_whose_jar_holds_its_lock_beside_a_full_backlog_still_asks_to_stop() {
        use std::sync::atomic::AtomicUsize;
        #[derive(Clone, Default)]
        struct Asking {
            asked: Arc<AtomicUsize>,
            stop: Arc<AtomicBool>,
        }
        impl StartNotes for Asking {
            fn stopped(&mut self) -> bool {
                self.asked.fetch_add(1, Ordering::SeqCst);
                self.stop.load(Ordering::SeqCst)
            }
        }
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("fw");
        let held = held_at(dir.path(), "lock-taken");
        let place = place(dir.path(), state.path(), held, Duration::from_secs(3600));
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        let (listener, _filler) = busy_listener(&socket);
        std::fs::write(spyc_jar::lock::path(&socket), b"").unwrap();
        let asking = Asking::default();
        let started = start_on(place, state.path(), dir.path(), asking.clone());
        let Some(locked) = at_pause(&dir.path().join("lock-taken"), &started) else {
            panic!(
                "the start ended before its jar held the name's lock: {:?}",
                started.join().unwrap()
            );
        };
        let jar = jar_pid(dir.path()).expect("the held jar wrote its pid");
        assert_eq!(
            spyc_jar::lock::holder(&socket),
            Holder::Held(jar),
            "premise: the jar holds the name's lock at lock-taken"
        );
        let from = asking.asked.load(Ordering::SeqCst);
        crate::patience::until_seen(
            "the start to ask again whether to stop, its jar holding the name's lock",
            LOOK,
            || asking.asked.load(Ordering::SeqCst) >= from + 5,
            || {
                asking.stop.store(true, Ordering::SeqCst);
                let taken = rustix::net::accept(&listener);
                format!(
                    "the start stopped asking after {} times: it waits on a connection to the full backlog at its name; the backlog's connection taken: {}",
                    asking.asked.load(Ordering::SeqCst) - from,
                    taken.is_ok()
                )
            },
        );
        asking.stop.store(true, Ordering::SeqCst);
        let ended = wait_for(started);
        drop(locked);
        assert!(
            matches!(&ended, Err((false, why)) if why.contains("stopped waiting")),
            "a start told to stop while its jar held the name's lock beside a full backlog: {ended:?}"
        );
    }

    /// Notes that count each time the start asks whether to stop, and stop
    /// once told to.
    #[cfg(target_os = "linux")]
    #[derive(Clone, Default)]
    struct Asking {
        asked: Arc<std::sync::atomic::AtomicUsize>,
        stop: Arc<AtomicBool>,
    }

    #[cfg(target_os = "linux")]
    impl StartNotes for Asking {
        fn stopped(&mut self) -> bool {
            self.asked.fetch_add(1, Ordering::SeqCst);
            self.stop.load(Ordering::SeqCst)
        }
    }

    /// The start's own jar holds the name's lock (stopped at `lock-taken`),
    /// nothing was at the name when the start began, and then another's
    /// listener whose backlog is full is bound there: a start that connected
    /// to it with a blocking connect would wait on it for ever on Linux. The
    /// start keeps asking whether to stop, and stops when told. Past its hang
    /// guard the test takes the backlog's connection, which lets a start
    /// waiting there go on.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_full_backlog_bound_at_the_name_after_the_start_began_still_lets_it_stop() {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("fa");
        let held = held_at(dir.path(), "lock-taken");
        let place = place(dir.path(), state.path(), held, Duration::from_secs(3600));
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        let asking = Asking::default();
        let started = start_on(place, state.path(), dir.path(), asking.clone());
        let Some(locked) = at_pause(&dir.path().join("lock-taken"), &started) else {
            panic!(
                "the start ended before its jar held the name's lock: {:?}",
                started.join().unwrap()
            );
        };
        let jar = jar_pid(dir.path()).expect("the held jar wrote its pid");
        assert_eq!(
            spyc_jar::lock::holder(&socket),
            Holder::Held(jar),
            "premise: the jar holds the name's lock at lock-taken"
        );
        let (listener, _filler) = busy_listener(&socket);
        let from = asking.asked.load(Ordering::SeqCst);
        crate::patience::until_seen(
            "the start to ask again whether to stop, a full backlog bound at its name after it began",
            LOOK,
            || asking.asked.load(Ordering::SeqCst) >= from + 5,
            || {
                asking.stop.store(true, Ordering::SeqCst);
                let taken = rustix::net::accept(&listener);
                format!(
                    "the start stopped asking after {} times: it waits on a connection to a full backlog bound at its name after it began; the backlog's connection taken: {}",
                    asking.asked.load(Ordering::SeqCst) - from,
                    taken.is_ok()
                )
            },
        );
        asking.stop.store(true, Ordering::SeqCst);
        let ended = wait_for(started);
        drop(locked);
        assert!(
            matches!(&ended, Err((false, why)) if why.contains("stopped waiting")),
            "a start told to stop while a full backlog bound after it began was at its name: {ended:?}"
        );
    }

    /// The start's connection to a full backlog at its name concludes nothing
    /// from a count of tries or a clock, and only being told to stop (`^d`)
    /// ends it. Each try asks whether to stop, and tries are at least
    /// `CONNECT_RETRY` (10 ms) apart, so the asks seen after the backlog was
    /// bound hold the test past `TRIES` tries and past 20 s, more than any
    /// clock a give-up would read (the start's hold, 2 s here, the welcome's
    /// 5 s): a hold that an event ends, not a verdict. The start is still
    /// trying then, and ends only once told to stop, saying it stopped.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_start_tries_its_connection_until_told_to_stop_whatever_the_tries_or_the_time() {
        const TRIES: usize = 2000;
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("fr");
        let held = held_at(dir.path(), "lock-taken");
        let place = place(dir.path(), state.path(), held, Duration::from_secs(2));
        let socket = socket_in(&place.prepare_sessions().unwrap(), NAME).unwrap();
        let asking = Asking::default();
        let started = start_on(place, state.path(), dir.path(), asking.clone());
        let Some(locked) = at_pause(&dir.path().join("lock-taken"), &started) else {
            panic!(
                "the start ended before its jar held the name's lock: {:?}",
                started.join().unwrap()
            );
        };
        let (listener, _filler) = busy_listener(&socket);
        let from = asking.asked.load(Ordering::SeqCst);
        let asked = || asking.asked.load(Ordering::SeqCst) - from;
        crate::patience::until_seen(
            "the start to have tried its connection to a full backlog at its name many times",
            LOOK,
            || started.is_finished() || asked() >= TRIES,
            || {
                asking.stop.store(true, Ordering::SeqCst);
                let taken = rustix::net::accept(&listener);
                format!(
                    "the start asked whether to stop {} times: it waits on its connection; the backlog's connection taken: {}",
                    asked(),
                    taken.is_ok()
                )
            },
        );
        let gave_up = started.is_finished();
        let tries = asked();
        asking.stop.store(true, Ordering::SeqCst);
        let ended = wait_for(started);
        drop(locked);
        assert!(
            !gave_up,
            "the start gave its connection up after {tries} tries, untold to stop: {ended:?}"
        );
        assert!(
            matches!(&ended, Err((false, why)) if why.contains("stopped waiting")),
            "a start told to stop after {tries} tries of its connection didn't say it stopped: {ended:?}"
        );
    }

    /// A jar that panics before it runs (a debug build's fault point at
    /// `lock-taken`, before the jar sets its own panic hook) writes Rust's
    /// default report, whose last line is the hint to set `RUST_BACKTRACE`.
    /// The start shows the panic's message, not the hint.
    #[test]
    fn a_jar_that_panics_before_it_runs_shows_the_panic() {
        panics_before_it_runs("fp", "unset RUST_BACKTRACE RUST_LIB_BACKTRACE");
    }

    /// The same jar with `RUST_BACKTRACE=full` set: a full backtrace follows
    /// the panic's report, longer than the 4 KiB a start reads first from the
    /// end of the jar's standard error. The start shows the panic's message,
    /// not a frame.
    #[test]
    fn a_jar_that_panics_before_it_runs_shows_the_panic_past_a_full_backtrace() {
        panics_before_it_runs("fk", "export RUST_BACKTRACE=full");
    }

    /// A start whose jar panics at `lock-taken`, `env` run in its shell
    /// first, shows the panic's message and no hint.
    fn panics_before_it_runs(tag: &str, env: &str) {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new(tag);
        let panics = dir.path().join("panics-at-lock-taken");
        crate::fork_lock::write_program(
            &panics,
            format!(
                "#!/bin/sh\n{env}\nSPYC_JAR_PANIC_AT=lock-taken exec '{}' \"$@\"\n",
                built_jar().display()
            ),
        )
        .unwrap();
        let place = place(dir.path(), state.path(), panics, Duration::from_secs(60));
        let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
        assert!(
            matches!(&ended, Err((false, why))
                if why.contains("a panic at lock-taken") && !why.contains("RUST_BACKTRACE")),
            "a jar that panicked before it ran ({env}) didn't show its panic: {ended:?}"
        );
    }

    /// A jar that writes a megabyte to its standard error and then refuses
    /// to run: the start reads the refusal from the end of what it wrote,
    /// not its start.
    #[test]
    fn a_refusal_after_a_megabyte_of_stderr_is_read_from_its_end() {
        let state = tempfile::tempdir().unwrap();
        let dir = TestDir::new("ft");
        let verbose = dir.path().join("verbose-jar");
        crate::fork_lock::write_program(
            &verbose,
            "#!/bin/sh\nhead -c 1000000 /dev/zero | tr '\\000' x >&2\nprintf '\\nError: refused at /PARSLEY_SAGE\\n' >&2\nexit 1\n",
        )
        .unwrap();
        let place = place(dir.path(), state.path(), verbose, Duration::from_secs(60));
        let ended = wait_for(start_on(place, state.path(), dir.path(), || {}));
        let said = match &ended {
            Err((false, why)) => why.split_once("(exit status: 1): ").map(|(_, said)| said),
            _ => None,
        };
        assert!(
            said.is_some_and(|said| said.starts_with("refused at /PARSLEY_SAGE")),
            "a refusal after a megabyte of the jar's standard error wasn't shown: {:?}",
            format!("{ended:?}").chars().take(400).collect::<String>()
        );
    }
}
