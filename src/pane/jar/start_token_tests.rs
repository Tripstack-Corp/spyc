//! What a tab's start does with the token its socket's name keeps (#2512): a
//! start that is refused, or whose jar never runs, leaves the token it found
//! there, and one that wins has its own in place before its jar runs.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    use super::super::place::{Place, SocketState, socket_state};
    use super::super::start_token::{StartToken, Starting};
    use super::super::test_dir::built_jar;
    use super::super::tests::{END, place_in, short_dir};
    use super::super::watch::Starting as Tab;
    use super::super::{JarProcess, Spec, Watch, process_of, tokens};
    use crate::fork_lock::Fork as _;
    use crate::pane::earlier::{Earlier, Forget};
    use crate::pane::pty_host::{PtyHost, PtySpec};

    const NAME: &str = "0123456789abcdef";

    /// Start the tab [`NAME`] in `place`, or take back the jar at `adopt`, in
    /// the place of the program `earlier`.
    fn start(place: &Place, adopt: Option<PathBuf>, earlier: Earlier) -> anyhow::Result<PtyHost> {
        start_watched(place, adopt, earlier, None)
    }

    /// [`start`], for the starting tab `watch` sees.
    fn start_watched(
        place: &Place,
        adopt: Option<PathBuf>,
        earlier: Earlier,
        watch: Option<Watch>,
    ) -> anyhow::Result<PtyHost> {
        PtyHost::spawn(PtySpec {
            project_env: &[],
            shell: None,
            command: "exec cat",
            rows: 24,
            cols: 80,
            cwd: place.tokens.parent().expect("a test's directory"),
            env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: Some(Spec {
                place: place.clone(),
                name: NAME.into(),
                adopt,
                adopt_process: None,
                retake: false,
                only_back: false,
                after_quit: None,
                replay_from: None,
                exit_linger: None,
                watch,
                info: Vec::new(),
            }),
            record: None,
            record_process: None,
            earlier,
            forget: Forget::default(),
            keep_unfinished: false,
        })
    }

    /// Leave the jar of `host` and its program running, as a crash of spyc
    /// does.
    fn crash(host: PtyHost) {
        host.sever_jar();
        std::mem::forget(host);
    }

    /// Take the jar at `place`'s socket back with the token kept for it.
    fn taken_back(place: &Place) -> Result<PtyHost, String> {
        let host =
            start(place, Some(place.socket(NAME)), Earlier::None).map_err(|e| format!("{e:#}"))?;
        if host.adopted() {
            Ok(host)
        } else {
            Err("the tab was left without its program".into())
        }
    }

    /// Where the token of the tab's jar is kept: by its socket's name.
    fn token_path(place: &Place) -> PathBuf {
        place.tokens.join(place.socket(NAME).file_stem().unwrap())
    }

    fn owner_path(place: &Place) -> PathBuf {
        let owners = place.tokens.with_file_name("jar-token-owners");
        owners.join(token_path(place).file_name().unwrap())
    }

    /// The token kept for the tab and its owner record, each with its file's
    /// inode, which a file written anew changes.
    fn kept(place: &Place) -> [Option<(String, u64)>; 2] {
        [token_path(place), owner_path(place)].map(|path| {
            let text = std::fs::read_to_string(&path).ok()?;
            Some((text, path.metadata().ok()?.ino()))
        })
    }

    /// A `spyc-jar` in `dir` that is `script`.
    fn scripted_jar(dir: &Path, name: &str, script: &str) -> PathBuf {
        let path = dir.join(name);
        crate::fork_lock::write_file(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// The socket and lock file of a running jar, out of the way until this
    /// is dropped, as a logout's cleanup takes them and the jar puts them
    /// back.
    struct FilesGone(Vec<(PathBuf, PathBuf)>);

    impl FilesGone {
        fn of(socket: &Path) -> Self {
            let aside = socket.with_file_name("aside");
            std::fs::create_dir(&aside).unwrap();
            let moved = [socket.to_path_buf(), spyc_jar::lock::path(socket)].map(|from| {
                let to = aside.join(from.file_name().unwrap());
                std::fs::rename(&from, &to).unwrap();
                (from, to)
            });
            assert_eq!(
                socket_state(socket),
                SocketState::Missing,
                "premise: no socket and no lock file"
            );
            Self(moved.into())
        }
    }

    impl Drop for FilesGone {
        fn drop(&mut self) {
            for (from, to) in &self.0 {
                let _ = std::fs::rename(to, from);
            }
        }
    }

    /// #2512: a tab whose save names neither its jar's process nor its
    /// program is refused a start while that jar runs, its files gone for a
    /// moment. The start leaves the jar's token file as it was, never written
    /// even for a moment, so a crash midway loses nothing; and once the jar's
    /// files are back, the tab is taken back.
    #[test]
    fn a_refused_start_leaves_a_running_jars_token_and_the_tab_is_taken_back() {
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        crash(start(&place, None, Earlier::None).unwrap());
        let before = kept(&place);
        assert!(before[0].is_some(), "premise: the running jar's token");
        let gone = FilesGone::of(&place.socket(NAME));
        let earlier = Earlier::Unknown {
            told: false,
            saved: true,
            jarred: true,
        };
        let e = start(&place, None, earlier).err().expect("a refused start");
        assert!(
            crate::pane::earlier::refused(&e).is_some(),
            "premise: refused for the tab's earlier program: {e:#}"
        );
        assert_eq!(
            kept(&place),
            before,
            "the refused start changed the running jar's token or its owner"
        );
        drop(gone);
        let mut host = taken_back(&place).expect("the running jar is taken back");
        host.shutdown(END);
    }

    /// Two starts of one tab at once, as two spycs restoring one session make
    /// them: the first's jar is slow to bind, and the second comes meanwhile.
    /// One wins, and its token is the one kept, whatever the other did: the
    /// winner's spyc crashed, its tab is taken back.
    #[test]
    fn of_two_starts_at_once_the_one_that_wins_has_its_token_kept() {
        let dir = short_dir();
        let (began, go) = (dir.path().join("began"), dir.path().join("go"));
        let gated = crate::test_programs::gated_jar(Some(&began), &go, &built_jar());
        let slow = place_in(dir.path(), scripted_jar(dir.path(), "gated-jar", &gated));
        let place = place_in(dir.path(), built_jar());
        let first = std::thread::spawn(move || start(&slow, None, Earlier::None));
        crate::patience::until(
            "the first start's jar to run",
            Duration::from_millis(10),
            || began.exists(),
        );
        let second = {
            let place = place.clone();
            std::thread::spawn(move || start(&place, None, Earlier::None))
        };
        // A hold, not a verdict: a start that doesn't wait for the first has
        // this long to finish; one that waits passes however long it is.
        std::thread::sleep(Duration::from_secs(3));
        std::fs::write(&go, "").unwrap();
        let (mut won, mut refused) = (Vec::new(), Vec::new());
        for outcome in [first.join().unwrap(), second.join().unwrap()] {
            match outcome {
                Ok(host) => won.push(host),
                Err(e) => refused.push(format!("{e:#}")),
            }
        }
        assert_eq!(won.len(), 1, "one start wins; refused: {refused:?}");
        won.into_iter().for_each(crash);
        let mut host = taken_back(&place).unwrap_or_else(|e| {
            panic!("the winner's jar can't be taken back: {e}; refused: {refused:?}")
        });
        host.shutdown(END);
        let lock = place.socket(NAME).with_extension("sock.starting");
        assert!(!lock.exists(), "a start's lock file stayed");
    }

    /// A start that fails gives nothing back over a token another start kept
    /// since. The socket folder is wiped while the first start holds its lock,
    /// so the second takes a lock of its own and wins; once the first's jar is
    /// refused, the second's token is still there and its tab is taken back.
    #[test]
    fn a_start_that_fails_leaves_the_token_another_start_kept_since() {
        let dir = short_dir();
        let (began, go) = (dir.path().join("began"), dir.path().join("go"));
        let gated = crate::test_programs::gated_jar(Some(&began), &go, &built_jar());
        let slow = place_in(dir.path(), scripted_jar(dir.path(), "gated-jar", &gated));
        let place = place_in(dir.path(), built_jar());
        let first = std::thread::spawn(move || start(&slow, None, Earlier::None));
        crate::patience::until(
            "the first start's jar to run",
            Duration::from_millis(10),
            || began.exists(),
        );
        std::fs::remove_dir_all(place.sockets()).unwrap();
        crash(start(&place, None, Earlier::None).expect("the second start wins"));
        let winners = kept(&place);
        std::fs::write(&go, "").unwrap();
        let refused = first.join().unwrap().err().map(|e| format!("{e:#}"));
        let after = kept(&place);
        let back = taken_back(&place);
        assert!(refused.is_some(), "premise: the first start fails");
        let mut host = back.unwrap_or_else(|e| {
            panic!("the winner's jar can't be taken back: {e}; the first: {refused:?}")
        });
        host.shutdown(END);
        assert_eq!(after, winners, "(the winner's token, its owner)");
    }

    /// Two starts of one tab at once, the second's jar slow too: while the
    /// second is under way the token kept stays the first's, so a crash of
    /// either spyc, the second's before it gives anything back too, leaves a
    /// jar that can be taken back. The second is refused.
    #[test]
    fn a_start_under_way_beside_another_never_keeps_its_token_in_place_of_the_winners() {
        let dir = short_dir();
        let gated = |name: &str| {
            let began = dir.path().join(format!("{name}-began"));
            let go = dir.path().join(format!("{name}-go"));
            let script = crate::test_programs::gated_jar(Some(&began), &go, &built_jar());
            let place = place_in(dir.path(), scripted_jar(dir.path(), name, &script));
            (place, began, go)
        };
        let (first_place, first_began, first_go) = gated("first");
        let (second_place, second_began, second_go) = gated("second");
        let place = first_place.clone();
        let first = std::thread::spawn(move || start(&first_place, None, Earlier::None));
        crate::patience::until(
            "the first start's jar to run",
            Duration::from_millis(10),
            || first_began.exists(),
        );
        let firsts = kept(&place);
        let second = std::thread::spawn(move || start(&second_place, None, Earlier::None));
        // A hold, not a verdict: a second start that doesn't wait for the
        // first has this long to keep its token and run its jar.
        for _ in 0..300 {
            if second_began.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let beside = kept(&place);
        std::fs::write(&first_go, "").unwrap();
        crash(first.join().unwrap().expect("the first start wins"));
        let back = taken_back(&place);
        std::fs::write(&second_go, "").unwrap();
        let refused = second.join().unwrap().err().map(|e| format!("{e:#}"));
        let mut host = back.unwrap_or_else(|e| {
            panic!("the winner's jar can't be taken back: {e}; the second: {refused:?}")
        });
        assert!(refused.is_some(), "the second start ran a copy");
        host.shutdown(END);
        assert_eq!(
            beside, firsts,
            "the second start's token stood in its place"
        );
    }

    /// A start whose jar never runs, none there or one that won't run, gives
    /// back the token and the owner it found, and leaves none where it found
    /// none.
    #[test]
    fn a_start_whose_jar_never_runs_gives_back_the_token_it_found() {
        for found in [true, false] {
            for missing in [true, false] {
                let dir = short_dir();
                let binary = if missing {
                    dir.path().join("missing")
                } else {
                    scripted_jar(dir.path(), "old-jar", "#!/bin/sh\nexit 75\n")
                };
                let place = place_in(dir.path(), binary);
                place.prepare().unwrap();
                if found {
                    tokens::save(&place, &place.socket(NAME), b"another start's token").unwrap();
                }
                let texts = |place: &Place| kept(place).map(|f| f.map(|(text, _)| text));
                let before = texts(&place);
                assert_eq!(before[0].is_some(), found, "premise");
                let e = start(&place, None, Earlier::None).err();
                assert!(e.is_some(), "premise: the start fails");
                assert_eq!(
                    texts(&place),
                    before,
                    "(the token, its owner) after a start whose jar never ran; \
                     a jar there: {}, a token found: {found}",
                    !missing
                );
            }
        }
    }

    /// A start that can't write its token, as on a full disk, changes
    /// neither the token nor whose it says it is, and runs no jar.
    #[test]
    fn a_start_that_cant_keep_its_token_changes_nothing() {
        if rustix::process::geteuid().is_root() {
            return; // Nothing keeps root from writing there.
        }
        let dir = short_dir();
        let ran = dir.path().join("ran");
        let script = format!("#!/bin/sh\n: > '{}'\nexit 75\n", ran.display());
        let place = place_in(dir.path(), scripted_jar(dir.path(), "noting-jar", &script));
        place.prepare().unwrap();
        tokens::save(&place, &place.socket(NAME), b"an older spyc's token").unwrap();
        // An older spyc's, which recorded no owner.
        std::fs::remove_file(owner_path(&place)).unwrap();
        let before = kept(&place);
        let mode = |bits| std::fs::Permissions::from_mode(bits);
        std::fs::set_permissions(&place.tokens, mode(0o500)).unwrap();
        let e = start(&place, None, Earlier::None).err();
        std::fs::set_permissions(&place.tokens, mode(0o700)).unwrap();
        let said = e.map_or_default(|e| format!("{e:#}"));
        assert!(
            said.contains("write "),
            "premise: the token's write fails: {said}"
        );
        assert_eq!(kept(&place), before, "(the token, its owner)");
        assert!(!ran.exists(), "a jar ran without its token kept");
    }

    /// A start's token is kept before its jar runs, so before anything can
    /// ask that jar: a spyc that crashes from then on leaves a jar the next
    /// one can take back.
    #[test]
    fn a_starts_token_is_in_place_before_its_jar_runs() {
        let dir = short_dir();
        let seen = dir.path().join("seen");
        let token = place_in(dir.path(), PathBuf::new());
        let script = format!(
            "#!/bin/sh\ncat '{}' > '{}'\nexec '{}' \"$@\"\n",
            token_path(&token).display(),
            seen.display(),
            built_jar().display()
        );
        let place = place_in(dir.path(), scripted_jar(dir.path(), "looking-jar", &script));
        crash(start(&place, None, Earlier::None).unwrap());
        let token = std::fs::read_to_string(token_path(&place)).unwrap();
        assert_eq!(std::fs::read_to_string(&seen).unwrap(), token);
        let mut host = taken_back(&place).expect("the token kept is the jar's");
        host.shutdown(END);
    }

    /// A starting tab, what its start says on its screen, and the start's
    /// view of it: closed once the tab is dropped.
    fn starting_tab() -> (Arc<Tab>, mpsc::Receiver<Vec<u8>>, Watch) {
        let tab = Arc::new(Tab::default());
        let (notes, said) = mpsc::channel();
        let watch = Watch {
            notes,
            tab: Arc::downgrade(&tab),
        };
        (tab, said, watch)
    }

    /// A program that has ended with nothing of its group left to see, whose
    /// group a process can still be found in later: its pid is held,
    /// unreaped, until this drops. One look at the process table can miss what
    /// a program left, a process forked as the table is read, and the next
    /// find it.
    struct Ended {
        program: JarProcess,
        leader: std::process::Child,
        left: Option<std::process::Child>,
    }

    impl Ended {
        fn new() -> Self {
            let mut leader = Self::in_group(0);
            let program = process_of(leader.id()).expect("premise: its start reads");
            drop(leader.stdin.take());
            let pid = rustix::process::Pid::from_child(&leader);
            spyc_jar::child_end::wait(pid).expect("the program ends");
            let ended = Self {
                program,
                leader,
                left: None,
            };
            assert!(
                ended.earlier().shown_ended().is_ok(),
                "premise: it has ended"
            );
            ended
        }

        /// A process that runs until its input ends, in the group `group`.
        fn in_group(group: i32) -> std::process::Child {
            use std::os::unix::process::CommandExt as _;
            std::process::Command::new("cat")
                .process_group(group)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .fork_spawn()
                .unwrap()
        }

        fn earlier(&self) -> Earlier {
            Earlier::Ran {
                program: self.program,
                told: false,
                jarred: true,
            }
        }

        /// What it left is there to see from now on.
        fn left_is_seen(&mut self) {
            self.left = Some(Self::in_group(i32::try_from(self.leader.id()).unwrap()));
            assert!(
                self.earlier().shown_ended().is_err(),
                "premise: what the program left is found"
            );
        }
    }

    impl Drop for Ended {
        fn drop(&mut self) {
            if let Some(mut left) = self.left.take() {
                let _ = left.kill();
                let _ = left.wait();
            }
            let _ = self.leader.wait();
        }
    }

    /// A start that waits for another there, whose tab's program is found to
    /// have left something once the wait is over, while the jar that runs
    /// there has its files `away`: it is refused, the jar's token never
    /// touched, and the tab is taken back once the files are.
    fn refused_after_its_wait<T>(away: impl FnOnce(&Path) -> T) {
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        let socket = place.socket(NAME);
        crash(start(&place, None, Earlier::None).unwrap());
        let before = kept(&place);
        assert!(before[0].is_some(), "premise: the running jar's token");
        let files = away(&socket);
        let mut program = Ended::new();
        let other = Starting::alone_at(&socket, None, || Ok(())).unwrap();
        let (_tab, said, watch) = starting_tab();
        let waits = {
            let (place, earlier) = (place.clone(), program.earlier());
            std::thread::spawn(move || start_watched(&place, None, earlier, Some(watch)).err())
        };
        let line = said.recv().expect("the start waits for the other");
        let line = String::from_utf8_lossy(&line).into_owned();
        assert!(line.contains("waiting for it"), "premise: it waits: {line}");
        program.left_is_seen();
        drop(other);
        let e = waits.join().unwrap().expect("a refused start");
        assert!(
            crate::pane::earlier::refused(&e).is_some(),
            "premise: refused for what the tab's program left: {e:#}"
        );
        assert_eq!(
            kept(&place),
            before,
            "the refused start changed the running jar's token or its owner"
        );
        drop(files);
        let mut host = taken_back(&place).expect("the running jar is taken back");
        host.shutdown(END);
    }

    /// The running jar's socket and lock file gone, as a logout takes them.
    #[test]
    fn a_start_refused_after_its_wait_writes_no_token_over_a_running_jars() {
        refused_after_its_wait(FilesGone::of);
    }

    /// A free lock file in the place of the running jar's, so its socket reads
    /// as a jar's that has gone.
    #[test]
    fn a_start_refused_after_its_wait_forgets_no_token() {
        refused_after_its_wait(|socket| {
            let gone = FilesGone::of(socket);
            for (from, to) in &gone.0 {
                if *from == socket {
                    std::fs::rename(to, from).unwrap();
                } else {
                    std::fs::write(from, "").unwrap();
                }
            }
            assert_eq!(
                socket_state(socket),
                SocketState::Stale,
                "premise: read as gone"
            );
            gone
        });
    }

    /// A start beside another is refused at once, before it waits, when its
    /// tab's program may still run: that other start may be the one that
    /// started it, and the tab says so rather than wait for its own program.
    #[test]
    fn a_start_whose_program_may_run_never_waits_for_another() {
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        place.prepare().unwrap();
        let socket = place.socket(NAME);
        let _other = Starting::alone_at(&socket, None, || Ok(())).unwrap();
        let (_tab, said, watch) = starting_tab();
        let earlier = Earlier::Unknown {
            told: false,
            saved: false,
            jarred: true,
        };
        let look = || earlier.shown_ended().map_err(anyhow::Error::from);
        let e = Starting::alone_at(&socket, Some(&watch), look)
            .err()
            .expect("refused");
        assert!(
            crate::pane::earlier::refused(&e).is_some(),
            "refused for another reason than its program: {e:#}"
        );
        assert!(said.try_recv().is_err(), "the tab said it waited");
    }

    /// A start beside another whose jar already runs the tab's program is told
    /// so at once, though that other start never lets go, its spyc stopped
    /// just after its jar came up: not that it gave up waiting, which reads as
    /// if nothing ran.
    #[test]
    fn a_start_beside_a_running_jar_says_its_program_runs() {
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        crash(start(&place, None, Earlier::None).unwrap());
        let stopped = Starting::alone_at(&place.socket(NAME), None, || Ok(())).unwrap();
        let e = start(&place, None, Earlier::None).err().expect("refused");
        assert!(
            format!("{e:#}").contains("this tab's jar still runs"),
            "the running program isn't said: {e:#}"
        );
        drop(stopped);
        let mut host = taken_back(&place).expect("the running jar is taken back");
        host.shutdown(END);
    }

    /// A start's worker that panics once its jar runs leaves the jar its
    /// token: the tab is taken back.
    #[test]
    fn a_panic_in_a_start_leaves_its_running_jar_the_token() {
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        place.prepare().unwrap();
        let started = place.clone();
        let cwd = dir.path().to_path_buf();
        let (ran, running) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let socket = started.socket(NAME);
            let alone = Starting::alone_at(&socket, None, || Ok(())).unwrap();
            let token = StartToken::save_new(&started, &socket, alone).unwrap();
            let start = spyc_jar::cli::Start {
                token: token.bytes().to_vec(),
                socket: socket.clone(),
                cwd: Some(cwd),
                rows: 24,
                cols: 80,
                hold: Some(started.hold),
                exit_linger: None,
                argv: vec!["/bin/cat".into()],
            };
            let jar = std::process::Command::new(&started.binary)
                .args(["--wire", &spyc_jar::proto::VERSION.to_string()])
                .stdin(crate::child_io::input(&start.encode()).unwrap())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .fork_spawn()
                .unwrap();
            crate::patience::until("the jar to listen", Duration::from_millis(10), || {
                socket_state(&socket) == SocketState::Live && socket.exists()
            });
            ran.send(jar).unwrap();
            panic!("a start's worker, its jar running");
        });
        assert!(worker.join().is_err(), "premise: the worker panicked");
        let mut jar = running.recv().expect("premise: its jar runs");
        let back = taken_back(&place).map(|mut host| host.shutdown(END));
        let _ = jar.kill();
        let _ = jar.wait();
        assert!(back.is_ok(), "the running jar isn't taken back: {back:?}");
    }

    /// A start that fails with its jar running ends that jar before it gives
    /// back the token: a spyc that dies in between leaves no jar behind that
    /// no token opens. It dies here at that very write, by a panic: the write
    /// is one of a handover's with no fault point after the one before.
    #[test]
    fn a_failed_starts_jar_has_ended_when_its_token_is_given_back() {
        let dir = short_dir();
        let (pid, go) = (dir.path().join("pid"), dir.path().join("go"));
        let script = crate::test_programs::jar_starting_on_go(&pid, &go, dir.path(), &built_jar());
        let place = place_in(dir.path(), scripted_jar(dir.path(), "mute-jar", &script));
        place.prepare().unwrap();
        let found = b"another start's token";
        tokens::save(&place, &place.socket(NAME), found).unwrap();
        let (tab, _said, watch) = starting_tab();
        let start = {
            let place = place.clone();
            std::thread::spawn(move || {
                let _step = crate::handover_fault::step();
                start_watched(&place, None, Earlier::None, Some(watch)).err()
            })
        };
        let mut jar = None;
        crate::patience::until("the start's jar to run", Duration::from_millis(10), || {
            jar = std::fs::read_to_string(&pid)
                .ok()
                .and_then(|said| said.trim().parse::<u32>().ok());
            jar.is_some()
        });
        // The tab is closed: the start fails.
        drop(tab);
        assert!(start.join().is_err(), "premise: it died at the write");
        assert_eq!(
            std::fs::read(token_path(&place)).unwrap(),
            found,
            "premise: at the write that gave the token back"
        );
        let runs = crate::running::runs(jar.unwrap());
        std::fs::write(&go, "").unwrap();
        assert!(!runs, "a jar runs on that no token kept opens");
    }

    /// Of three starts, one that takes the lock file the one before it has
    /// just removed lets no third start in beside it. The second start runs in
    /// a process of its own, held where the race is: the file open, its lock
    /// not yet taken.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_start_never_goes_by_a_lock_file_the_last_one_removed() {
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        place.prepare().unwrap();
        let socket = place.socket(NAME);
        let lock = socket.with_extension("sock.starting");
        let first = Starting::alone_at(&socket, None, || Ok(())).unwrap();
        let second = Second::holding(&socket, &lock, dir.path(), || drop(first));
        let third = Starting::alone_at(&socket, None, || {
            anyhow::bail!("another start is under way")
        });
        drop(second);
        assert!(
            third.is_err(),
            "two starts of one tab went at once: its program runs twice"
        );
    }

    /// The socket [`a_second_start`] starts at, and the directory it says so
    /// in.
    #[cfg(target_os = "linux")]
    const SECOND: [&str; 2] = ["SPYC_TEST_SECOND_SOCKET", "SPYC_TEST_SECOND_DIR"];

    /// Another process of this test binary that has a start's lock, until this
    /// drops.
    #[cfg(target_os = "linux")]
    struct Second(std::process::Child);

    #[cfg(target_os = "linux")]
    impl Second {
        /// Start one at `socket` that takes the lock once `meanwhile` has
        /// run, which it does with `lock` open there and not yet locked.
        fn holding(socket: &Path, lock: &Path, dir: &Path, meanwhile: impl FnOnce()) -> Self {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "pane::jar::start_token_tests::checks::a_second_start",
                    "--ignored",
                    "--nocapture",
                    "--test-threads=1",
                    "-q",
                ])
                .env(SECOND[0], socket)
                .env(SECOND[1], dir)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null());
            let second = Self(
                crate::test_jars::in_this_slot(&mut command)
                    .fork_spawn()
                    .unwrap(),
            );
            let mut thread = None;
            crate::patience::until("the second start", Duration::from_millis(10), || {
                thread = std::fs::read_to_string(dir.join("thread"))
                    .ok()
                    .and_then(|tid| tid.trim().parse::<i32>().ok());
                thread.is_some()
            });
            stop_once_open(second.0.id(), thread.unwrap(), lock, || {
                std::fs::write(dir.join("traced"), "").unwrap();
            });
            meanwhile();
            nix::sys::ptrace::detach(nix::unistd::Pid::from_raw(thread.unwrap()), None).unwrap();
            crate::patience::until("the second start's lock", Duration::from_millis(10), || {
                dir.join("taken").exists()
            });
            second
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for Second {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let _ = self.0.wait();
        }
    }

    /// Trace `thread` of process `pid`, say so by `traced`, and let it run
    /// until the call that opens `file` has returned; it is stopped there.
    #[cfg(target_os = "linux")]
    fn stop_once_open(pid: u32, thread: i32, file: &Path, traced: impl FnOnce()) {
        use nix::sys::ptrace::{self, Options};
        use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
        let thread = nix::unistd::Pid::from_raw(thread);
        let next = || waitpid(thread, Some(WaitPidFlag::__WALL)).expect("the second start stops");
        ptrace::seize(thread, Options::PTRACE_O_TRACESYSGOOD).unwrap();
        ptrace::interrupt(thread).unwrap();
        next();
        traced();
        let open = || {
            std::fs::read_dir(format!("/proc/{pid}/fd"))
                .unwrap()
                .flatten()
                .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|to| to == file))
        };
        let mut signal = None;
        while !open() {
            ptrace::syscall(thread, signal).unwrap();
            signal = match next() {
                WaitStatus::Stopped(_, signal) => Some(signal),
                WaitStatus::Exited(..) | WaitStatus::Signaled(..) => {
                    panic!("the second start ended before it opened its lock file")
                }
                _ => None,
            };
        }
    }

    /// Run in a process of its own by [`Second`]: a start that takes its
    /// turn, and keeps it until its input ends.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "a process a start's lock test starts"]
    fn a_second_start() {
        use std::io::Read as _;
        let [Some(socket), Some(dir)] = SECOND.map(|var| std::env::var_os(var).map(PathBuf::from))
        else {
            return;
        };
        let thread = nix::unistd::gettid().to_string();
        std::fs::write(dir.join("thread.new"), thread).unwrap();
        std::fs::rename(dir.join("thread.new"), dir.join("thread")).unwrap();
        crate::patience::until("the trace", Duration::from_millis(10), || {
            dir.join("traced").exists()
        });
        let taken = Starting::alone_at(&socket, None, || Ok(())).unwrap();
        std::fs::write(dir.join("taken"), "").unwrap();
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
        drop(taken);
    }
}
