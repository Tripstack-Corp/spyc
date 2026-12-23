//! A tab's start or restart that finds its last jar ending waits for it on
//! the jar's own word, never taking it for one that runs because a clock ran
//! out (#1454): a restart's end of the jar's program (`take::end_held`), and
//! a start's look at the last jar (`jar::spawn`).

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    use std::time::Duration;

    use spyc_jar::proto::{Msg, Role, reason};

    use super::super::place::{HOLD, Place};
    use super::super::test_dir::TestDir;
    use super::super::{ENDING_POLL, NoUsableJar, Spec, end_held, spawn, tokens};

    /// How often a wait looks again.
    const POLL: Duration = Duration::from_millis(10);

    /// More looks than a start makes at its last jar in 2 s, one each
    /// [`ENDING_POLL`] at most: a jar still there after this many was waited
    /// for past any 2 s cut-off, with no clock read here.
    const LOOKS_PAST_TWO_SECONDS: usize = (2000 / ENDING_POLL.as_millis()) as usize + 2;

    /// Just past 2 s: a jar silent this long, timed by a sleep from its first
    /// lookup, was waited for past any 2 s cut-off. A count of lookups would
    /// take as long as the code's rounds, which are slow on some machines
    /// (#1823).
    const SILENT_PAST_TWO_SECONDS: Duration = Duration::from_millis(2100);

    /// A place for a tab's jar in `dir`, with this spyc's token for its socket.
    fn place_with_token(dir: &Path) -> (Place, PathBuf) {
        let place = Place {
            binary: "/nonexistent".into(),
            dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
            tokens: dir.join("tokens"),
            hold: HOLD,
            repaint_hold: Duration::from_secs(2),
        };
        place.prepare().unwrap();
        let socket = place.socket("0123456789abcdef");
        tokens::save(&place, &socket, b"0123456789abcdef0123").unwrap();
        (place, socket)
    }

    /// A spec that starts a tab at `place`'s socket for its name.
    fn spec(place: Place) -> Spec {
        Spec {
            place,
            name: "0123456789abcdef".into(),
            adopt: None,
            adopt_process: None,
            retake: false,
            only_back: false,
            after_quit: None,
            replay_from: None,
            exit_linger: None,
            watch: None,
            info: Vec::new(),
        }
    }

    /// A jar at `socket` with no lock file, so a look finds it running for
    /// as long as it listens. `answer` replies to each `hello` by its role
    /// (`None` for a look that sends nothing), and says whether the jar has
    /// now gone: its socket removed, its listener closed. Stopped by the flag
    /// it returns and a connection.
    fn listening_jar(
        socket: &Path,
        mut answer: impl FnMut(Option<Role>, &mut UnixStream) -> bool + Send + 'static,
    ) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
        let listener = UnixListener::bind(socket).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let at = socket.to_path_buf();
        let thread = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if stopping.load(SeqCst) {
                    break;
                }
                let Ok(mut conn) = conn else { continue };
                let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
                let role = match spyc_jar::proto::read_msg(&mut conn) {
                    Ok(Some(Msg::Hello { role, .. })) => Some(role),
                    _ => None,
                };
                if answer(role, &mut conn) {
                    let _ = std::fs::remove_file(&at);
                    break;
                }
            }
        });
        (stop, thread)
    }

    /// Stop a [`listening_jar`] and see it go.
    fn stop_jar(socket: &Path, (stop, jar): (Arc<AtomicBool>, std::thread::JoinHandle<()>)) {
        stop.store(true, SeqCst);
        let _ = UnixStream::connect(socket);
        jar.join().unwrap();
    }

    /// A jar that closes a restart's connection unanswered as it ends (its
    /// program's exit collected, its socket and lock not yet gone) is waited
    /// for on its lock, not taken for one that refused the restart. It
    /// starts nothing and asserts no count of copies: `end_held` alone, not
    /// a proof that a program never runs twice.
    #[test]
    fn a_jar_ending_as_its_restart_connects_is_waited_for() {
        let dir = TestDir::new("eh");
        let (place, socket) = place_with_token(dir.path());
        // The jar's lock, held as a running jar holds it.
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(spyc_jar::lock::path(&socket))
            .unwrap();
        // Held as the jar holds it. A look from this same process sees a
        // `flock` on macOS; on Linux it sees no lock this process takes, so
        // there the restart reads the jar gone and never connects, and the
        // test shows only that a jar whose lock is free is gone.
        #[cfg(target_os = "linux")]
        rustix::fs::fcntl_lock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
        #[cfg(not(target_os = "linux"))]
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let ending = std::thread::spawn(move || end_held(&place, &socket, None, None, None));
        // The restart connects, unless it read the lock free (on Linux) and
        // has nothing to end.
        let mut first = None;
        crate::patience::until("the restart to connect to its jar", POLL, || {
            first = listener.accept().ok();
            first.is_some() || ending.is_finished()
        });
        // Its connection is closed unanswered. The jar goes, its listener
        // then its lock, once the restart has judged that with the lock held:
        // it has given up, or it is connecting again.
        drop(first);
        let mut again = None;
        crate::patience::until(
            "the restart to judge its jar's closed connection",
            POLL,
            || {
                again = listener.accept().ok();
                again.is_some() || ending.is_finished()
            },
        );
        drop(again);
        drop(listener);
        drop(lock);
        let ended = ending.join().unwrap();
        // Gone before any kill went, its program's exit not seen here: the
        // start looks for what the program left before it starts (#1792).
        let gone_first = ended
            .as_ref()
            .is_err_and(|e| e.downcast_ref::<crate::pane::jar::GoneFirst>().is_some());
        assert!(ended.is_ok() || gone_first, "{ended:?}");
    }

    /// A restart whose jar closes every connection unanswered and stays
    /// can't tell whether its program still runs, and says so once its wait
    /// runs out: nobody saw the program run.
    #[test]
    fn a_restart_whose_jar_never_answers_says_it_cant_tell() {
        let dir = TestDir::new("eu");
        let (place, socket) = place_with_token(dir.path());
        let jar = listening_jar(&socket, |_, _| false);
        let ended = end_held(&place, &socket, None, None, None);
        stop_jar(&socket, jar);
        let e = ended.expect_err("a restart whose jar never answered started nothing");
        assert!(
            format!("{e:#}").contains("can't tell whether its program still runs"),
            "{e:#}"
        );
    }

    /// A restart its jar refuses for good (the token isn't the jar's) fails
    /// at once with the jar's reason: only a connection closed unanswered,
    /// as by a jar ending, is asked again.
    #[test]
    fn a_restart_its_jar_refuses_fails_at_once_with_the_jars_reason() {
        let dir = TestDir::new("rf");
        let (place, socket) = place_with_token(dir.path());
        let refusals = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&refusals);
        let jar = listening_jar(&socket, move |role, conn| {
            if role.is_none() {
                return false;
            }
            let refused = Msg::Refused {
                reason: reason::WRONG_TOKEN,
                why: "not this jar's token".into(),
            };
            let _ = spyc_jar::proto::write_msg(conn, &refused);
            counted.fetch_add(1, SeqCst);
            false
        });
        let ended = end_held(&place, &socket, None, None, None);
        stop_jar(&socket, jar);
        let e = ended.expect_err("a restart its jar refused started nothing");
        assert!(format!("{e:#}").contains("not this jar's token"), "{e:#}");
        assert_eq!(
            refusals.load(SeqCst),
            1,
            "asked again after a refusal: {e:#}"
        );
    }

    /// What a [`describing_jar`] saw: whether it described itself, and the
    /// looks at it since.
    #[derive(Default)]
    struct Seen {
        described: AtomicBool,
        looks_after: AtomicUsize,
    }

    /// A [`listening_jar`] that closes each lookup unanswered for `silent`
    /// from its first, then describes itself to each, with `exit` when its
    /// program has `ended`; once it has, it goes after `gone_after` more
    /// looks (never, for `None`).
    fn describing_jar(
        socket: &Path,
        silent: Duration,
        ended: bool,
        gone_after: Option<usize>,
    ) -> ((Arc<AtomicBool>, std::thread::JoinHandle<()>), Arc<Seen>) {
        let seen = Arc::new(Seen::default());
        let seeing = Arc::clone(&seen);
        // Set when its silence is over, by a thread that sleeps through it.
        let spoken = Arc::new(AtomicBool::new(silent.is_zero()));
        let mut timed = false;
        let jar = listening_jar(socket, move |role, conn| {
            match role {
                None if seeing.described.load(SeqCst) => {
                    let n = seeing.looks_after.fetch_add(1, SeqCst) + 1;
                    return gone_after.is_some_and(|after| n > after);
                }
                Some(Role::Lookup) => {}
                _ => return false,
            }
            if !timed && !spoken.load(SeqCst) {
                timed = true;
                let speaking = Arc::clone(&spoken);
                std::thread::spawn(move || {
                    std::thread::sleep(silent);
                    speaking.store(true, SeqCst);
                });
            }
            if !spoken.load(SeqCst) {
                return false;
            }
            let welcome = Msg::Welcome {
                version: spyc_jar::proto::VERSION,
                child_pid: 0,
                head: 0,
                base: 0,
                rows: 24,
                cols: 80,
            };
            if spyc_jar::proto::write_msg(conn, &welcome).is_ok()
                && matches!(spyc_jar::proto::read_msg(conn), Ok(Some(Msg::Describe)))
            {
                let mut fields = vec![("pid".to_string(), "0".to_string())];
                if ended {
                    fields.push(("exit".to_string(), "0".to_string()));
                }
                let _ = spyc_jar::proto::write_msg(conn, &Msg::Description { fields });
                seeing.described.store(true, SeqCst);
            }
            false
        });
        (jar, seen)
    }

    /// Start a tab at `place`, whose last jar is at `socket`, and stop
    /// that jar.
    fn start_beside(
        place: Place,
        dir: &Path,
        socket: &Path,
        jar: (Arc<AtomicBool>, std::thread::JoinHandle<()>),
    ) -> anyhow::Result<()> {
        let started = spawn(
            &spec(place),
            "true",
            &["true".into()],
            dir,
            (24, 80),
            &[],
            (
                crate::pane::earlier::Earlier::None,
                &crate::pane::earlier::Forget::default(),
            ),
        );
        stop_jar(socket, jar);
        started.map(drop)
    }

    /// A start whose last jar says its program has ended waits for that jar
    /// to go, on the jar's word, however long it is looked at first; it isn't
    /// refused as one whose program still runs.
    #[test]
    fn a_start_waits_for_a_last_jar_that_says_its_program_has_ended() {
        let dir = TestDir::new("sw");
        let (place, socket) = place_with_token(dir.path());
        let (jar, _) = describing_jar(&socket, Duration::ZERO, true, Some(LOOKS_PAST_TWO_SECONDS));
        let e = start_beside(place, dir.path(), &socket, jar).expect_err("a jar at /nonexistent");
        // Its last jar gone, the start goes on to the jar this place names,
        // which doesn't exist.
        assert!(
            e.downcast_ref::<NoUsableJar>().is_some(),
            "refused while its last jar ended: {e:#}"
        );
    }

    /// A start whose last jar is silent for a while, then says its program
    /// has ended, waits for it too: silence past any 2 s concludes nothing.
    #[test]
    fn a_start_waits_for_a_last_jar_silent_a_while_then_ending() {
        let dir = TestDir::new("ss");
        let (place, socket) = place_with_token(dir.path());
        let (jar, _) = describing_jar(&socket, SILENT_PAST_TWO_SECONDS, true, Some(1));
        let e = start_beside(place, dir.path(), &socket, jar).expect_err("a jar at /nonexistent");
        assert!(
            e.downcast_ref::<NoUsableJar>().is_some(),
            "refused while its last jar ended: {e:#}"
        );
    }

    /// A start whose last jar says its program runs is refused at once, on
    /// that word: it doesn't look at the jar again first.
    #[test]
    fn a_start_whose_last_jar_says_its_program_runs_is_refused_at_once() {
        let dir = TestDir::new("sr");
        let (place, socket) = place_with_token(dir.path());
        let (jar, seen) = describing_jar(&socket, Duration::ZERO, false, None);
        let e = start_beside(place, dir.path(), &socket, jar).expect_err("started beside its jar");
        assert!(
            seen.described.load(SeqCst),
            "refused without asking the jar: {e:#}"
        );
        assert_eq!(
            seen.looks_after.load(SeqCst),
            0,
            "looked at the jar again once it said its program runs: {e:#}"
        );
        assert!(
            format!("{e:#}").contains("this tab's jar still runs at"),
            "{e:#}"
        );
    }

    /// A start whose last jar is still there and never answers can't tell
    /// whether its program still runs, and says so; it doesn't start it.
    #[test]
    fn a_start_whose_last_jar_never_answers_says_it_cant_tell() {
        let dir = TestDir::new("sn");
        let (place, socket) = place_with_token(dir.path());
        let jar = listening_jar(&socket, |_, _| false);
        let started = spawn(
            &spec(place),
            "true",
            &["true".into()],
            dir.path(),
            (24, 80),
            &[],
            (
                crate::pane::earlier::Earlier::None,
                &crate::pane::earlier::Forget::default(),
            ),
        );
        stop_jar(&socket, jar);
        let Err(e) = started else {
            panic!("started beside a jar that may still run");
        };
        assert!(format!("{e:#}").contains("can't tell whether"), "{e:#}");
    }
}
