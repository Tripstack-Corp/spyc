//! #1695: a restart's end of the program in its tab's jar, when the jar
//! goes while the restart holds a connection to it. A jar whose exit the
//! replaced tab acknowledged ends at once, and can welcome the restart's
//! connection just before it does: that connection closes unanswered.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::os::unix::net::UnixListener;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    use std::time::Duration;

    use spyc_jar::proto::{self, Msg, Role};

    use crate::fork_lock::Fork;

    use super::super::ReplayGate;
    use super::super::place::{HOLD, Place};
    use super::super::take::LET_GO_POLL;
    use super::super::test_dir::TestDir;
    use super::super::tests::host_in_fake_jar_gated;

    /// `end_held` on a thread of its own, its result within the hang guard:
    /// a restart that waits on fails the test there, never hangs the run.
    fn ended_in_guard(
        place: Place,
        socket: PathBuf,
        process: Option<super::super::JarProcess>,
        own: Option<super::super::OwnLink>,
    ) -> anyhow::Result<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(super::super::end_held(
                &place,
                &socket,
                process,
                own.as_ref(),
                None,
            ));
        });
        arrived("the restart to end", &rx)
    }

    /// What `rx` brings, waited for through `crate::patience`: only its hang
    /// guard ends the wait.
    fn arrived<T>(what: &str, rx: &std::sync::mpsc::Receiver<T>) -> T {
        let mut got = None;
        crate::patience::until(what, Duration::from_millis(20), || {
            got = got.take().or_else(|| rx.try_recv().ok());
            got.is_some()
        });
        got.expect("until returns once it has come")
    }

    /// A place in `dir` whose jars this test never starts.
    fn place_in(dir: &Path) -> Place {
        Place {
            binary: PathBuf::from("/nonexistent"),
            dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
            tokens: dir.join("tokens"),
            hold: HOLD,
            repaint_hold: Duration::from_secs(2),
        }
    }

    /// A jar at `socket` that welcomes one owner and then ends as a jar
    /// does: its socket goes, then the process, which closes the connection
    /// before the program's exit was sent on it. It has no lock file, so a
    /// look at it asks whether it answers, on a connection that sends nothing.
    fn jar_that_ends_once_it_welcomes(socket: &Path) -> std::thread::JoinHandle<()> {
        let listener = UnixListener::bind(socket).unwrap();
        let socket = socket.to_path_buf();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let mut conn = conn.unwrap();
                let Ok(Some(Msg::Hello {
                    role: Role::Owner, ..
                })) = proto::read_msg(&mut conn)
                else {
                    continue;
                };
                let welcome = Msg::Welcome {
                    version: proto::VERSION,
                    child_pid: 0,
                    head: 0,
                    base: 0,
                    rows: 24,
                    cols: 80,
                };
                proto::write_msg(&mut conn, &welcome).unwrap();
                std::fs::remove_file(&socket).unwrap();
                let _ = conn.shutdown(std::net::Shutdown::Both);
                return;
            }
        })
    }

    /// A jar at `socket` whose program runs on, and which welcomes each
    /// owner and closes its connection at once, its socket answering
    /// throughout: what each owner's hello was counted in, and its stop.
    fn jar_that_drops_each_owner(
        socket: &Path,
    ) -> (
        Arc<AtomicUsize>,
        Arc<AtomicBool>,
        std::thread::JoinHandle<()>,
    ) {
        let listener = UnixListener::bind(socket).unwrap();
        let hellos = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (counted, stopped) = (hellos.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if stopped.load(SeqCst) {
                    return;
                }
                let Ok(mut conn) = conn else { continue };
                let Ok(Some(Msg::Hello {
                    role: Role::Owner, ..
                })) = proto::read_msg(&mut conn)
                else {
                    continue;
                };
                counted.fetch_add(1, SeqCst);
                let welcome = Msg::Welcome {
                    version: proto::VERSION,
                    child_pid: 0,
                    head: 0,
                    base: 0,
                    rows: 24,
                    cols: 80,
                };
                let _ = proto::write_msg(&mut conn, &welcome);
                let _ = conn.shutdown(std::net::Shutdown::Both);
            }
        });
        (hellos, stop, thread)
    }

    /// A jar at `socket` whose program runs on, which welcomes each owner,
    /// reads what it sends until a signal comes, and then closes its
    /// connection, its socket answering throughout: each owner's hello
    /// counted, and its stop.
    fn jar_that_drops_each_owner_once_signalled(
        socket: &Path,
    ) -> (
        Arc<AtomicUsize>,
        Arc<AtomicBool>,
        std::thread::JoinHandle<()>,
    ) {
        let listener = UnixListener::bind(socket).unwrap();
        let hellos = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (counted, stopped) = (hellos.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if stopped.load(SeqCst) {
                    return;
                }
                let Ok(mut conn) = conn else { continue };
                let Ok(Some(Msg::Hello {
                    role: Role::Owner, ..
                })) = proto::read_msg(&mut conn)
                else {
                    continue;
                };
                counted.fetch_add(1, SeqCst);
                let welcome = Msg::Welcome {
                    version: proto::VERSION,
                    child_pid: 0,
                    head: 0,
                    base: 0,
                    rows: 24,
                    cols: 80,
                };
                let _ = proto::write_msg(&mut conn, &welcome);
                while let Ok(Some(msg)) = proto::read_msg(&mut conn) {
                    if matches!(msg, Msg::Signal { .. }) {
                        break;
                    }
                }
                let _ = conn.shutdown(std::net::Shutdown::Both);
            }
        });
        (hellos, stop, thread)
    }

    /// A jar at `socket` that sees its program's end only once its owner has
    /// been heard from `times` times after the kill, and lets an owner silent
    /// past the jar's deadline go, as a jar does; the end acknowledged, its
    /// socket goes, then the jar. Each owner's hello counted, and its stop.
    fn jar_slow_to_see_its_programs_end(
        socket: &Path,
        times: usize,
    ) -> (
        Arc<AtomicUsize>,
        Arc<AtomicBool>,
        std::thread::JoinHandle<()>,
    ) {
        let listener = UnixListener::bind(socket).unwrap();
        let socket = socket.to_path_buf();
        let hellos = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (counted, stopped) = (hellos.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if stopped.load(SeqCst) {
                    return;
                }
                let Ok(mut conn) = conn else { continue };
                let Ok(Some(Msg::Hello {
                    role: Role::Owner, ..
                })) = proto::read_msg(&mut conn)
                else {
                    continue;
                };
                counted.fetch_add(1, SeqCst);
                let welcome = Msg::Welcome {
                    version: proto::VERSION,
                    child_pid: 0,
                    head: 0,
                    base: 0,
                    rows: 24,
                    cols: 80,
                };
                let _ = proto::write_msg(&mut conn, &welcome);
                conn.set_read_timeout(Some(spyc_jar::limits::OWNER_DEADLINE))
                    .unwrap();
                let mut since_kill = None;
                while let Ok(Some(msg)) = proto::read_msg(&mut conn) {
                    match (msg, since_kill.as_mut()) {
                        (Msg::Signal { .. }, _) => since_kill = Some(0),
                        (_, Some(heard)) => *heard += 1,
                        (_, None) => {}
                    }
                    if since_kill == Some(times) {
                        let exited = Msg::Exited {
                            code: 9,
                            signaled: true,
                        };
                        let _ = proto::write_msg(&mut conn, &exited);
                        let _ = proto::read_msg(&mut conn);
                        std::fs::remove_file(&socket).unwrap();
                        return;
                    }
                }
                let _ = conn.shutdown(std::net::Shutdown::Both);
            }
        });
        (hellos, stop, thread)
    }

    /// Once the kill has gone, no timer decides the restart: a jar that
    /// takes the kill and closes the connection, its socket still answering,
    /// leaves the restart saying the program was told to end and its end
    /// wasn't seen, never that it still runs, and starting nothing.
    #[test]
    fn a_jar_that_drops_its_owner_once_told_to_end_is_said_to_have_been_told() {
        let dir = TestDir::new("jk");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("kkkk");
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        let (_, stop, jar) = jar_that_drops_each_owner_once_signalled(&socket);
        let ended = ended_in_guard(place, socket.clone(), None, None);
        stop.store(true, SeqCst);
        let _ = std::os::unix::net::UnixStream::connect(&socket);
        jar.join().unwrap();
        let said = format!(
            "{:#}",
            ended.expect_err("a dropped connection was read as the program's end")
        );
        assert!(
            said.contains("told to end") && !said.contains("still runs"),
            "{said}"
        );
        assert!(said.contains("nothing was started"), "{said}");
    }

    /// Once the kill has gone, the restart's connection outlasts the jar's
    /// deadline, however long the program's end takes to come: the restart
    /// is heard from, so the jar keeps it, and no timer refuses it (the
    /// refuter's round 2, #1792). The end comes over that one connection.
    #[test]
    fn a_restart_waiting_on_its_programs_end_keeps_its_connection() {
        let dir = TestDir::new("jw");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("wwww");
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        let past_the_deadline = usize::try_from(
            spyc_jar::limits::OWNER_DEADLINE.as_millis() / super::super::PING_EVERY.as_millis(),
        )
        .unwrap()
            + 2;
        let (hellos, stop, jar) = jar_slow_to_see_its_programs_end(&socket, past_the_deadline);
        let ended = ended_in_guard(place, socket.clone(), None, None);
        stop.store(true, SeqCst);
        let _ = std::os::unix::net::UnixStream::connect(&socket);
        jar.join().unwrap();
        assert!(
            ended.is_ok(),
            "the restart didn't wait for its program's end: {:#}",
            ended.unwrap_err()
        );
        assert_eq!(
            hellos.load(SeqCst),
            1,
            "the jar let the restart's connection go"
        );
    }

    /// A live tab's restart whose jar reads its own connection but never
    /// answers the restart's ping, as a stopped jar doesn't, is refused
    /// having sent the program nothing: no kill waits in the connection for
    /// the jar to carry out when it reads again (#1792, the refuter's RF-A).
    #[test]
    fn a_restart_whose_jar_doesnt_answer_its_own_connection_sends_nothing() {
        let (jar, host) = host_in_fake_jar_gated(4242, ReplayGate::open());
        let own = host
            .own_link()
            .expect("premise: the tab's connection stands");
        let dir = TestDir::new("jn");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let ended = ended_in_guard(place, jar.socket().to_path_buf(), None, Some(own));
        let heard = jar.heard();
        let refused = ended.expect_err("ended over a jar that never answered");
        assert!(
            !heard.iter().any(|m| matches!(m, Msg::Signal { .. })),
            "a kill went to a jar that never answered: {heard:?}: {refused:#}"
        );
        assert!(
            format!("{refused:#}").contains("nothing was started"),
            "{refused:#}"
        );
    }

    /// A connection's end is no exit: a jar that drops each owner while it
    /// still runs, and so may its program, is refused, never read as ended
    /// (the refuter's probe): at the restart's bound while no kill has
    /// reached it, and as its connection closes once one has. It is asked
    /// again at most once a `LET_GO_POLL`, never in a spin: each ask
    /// after the first comes a poll after the one before, and none comes past
    /// the restart's bound, so there are at most as many as polls fit in it,
    /// and one more. Load only makes fewer.
    #[test]
    fn a_jar_that_drops_each_owner_while_it_runs_is_refused_never_ended() {
        let dir = TestDir::new("jd");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("dddd");
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        let (hellos, stop, jar) = jar_that_drops_each_owner(&socket);
        let ended = ended_in_guard(place, socket.clone(), None, None);
        let asked = hellos.load(SeqCst);
        stop.store(true, SeqCst);
        let _ = std::os::unix::net::UnixStream::connect(&socket);
        jar.join().unwrap();
        let refused = ended.expect_err("a dropped connection was read as the program's end");
        assert!(
            format!("{refused:#}").contains("nothing was started"),
            "{refused:#}"
        );
        assert!(asked >= 1, "premise: the jar was asked");
        let most =
            usize::try_from(super::super::END_HELD_WAIT.as_millis() / LET_GO_POLL.as_millis())
                .unwrap()
                + 1;
        assert!(asked <= most, "{asked} asks: more than one a poll");
    }

    /// A restart whose tab's jar goes once it has welcomed the restart's
    /// connection has nothing left to end there, and the restart goes on:
    /// whether the program outlived the jar is left to its caller, once its
    /// kill had gone (`GoneUnseen`) or before (`GoneFirst`, #1792). It
    /// refused, starting nothing, on the connection's end.
    #[test]
    fn a_restart_whose_jar_goes_as_it_connects_goes_on() {
        let dir = TestDir::new("je");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("eeee");
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        let jar = jar_that_ends_once_it_welcomes(&socket);
        let ended = ended_in_guard(place, socket, None, None);
        jar.join().unwrap();
        if let Err(e) = ended {
            assert!(
                e.downcast_ref::<super::super::GoneUnseen>().is_some()
                    || e.downcast_ref::<super::super::GoneFirst>().is_some(),
                "the restart refused though its jar went: {e:#}"
            );
        }
    }
    /// A jar at `socket` that welcomes one owner, reads what it sends until
    /// the kill comes, then takes its socket away and closes the connection
    /// before the program's exit was sent on it, as a jar ending does; its
    /// process runs on until the test ends it. A look at it asks whether it
    /// answers, on a connection that sends nothing.
    fn jar_that_goes_quiet_once_told(socket: &Path) -> std::thread::JoinHandle<()> {
        let listener = UnixListener::bind(socket).unwrap();
        let socket = socket.to_path_buf();
        std::thread::spawn(move || {
            let mut conn = listener
                .incoming()
                .filter_map(Result::ok)
                .find_map(|mut conn| {
                    matches!(
                        proto::read_msg(&mut conn),
                        Ok(Some(Msg::Hello {
                            role: Role::Owner,
                            ..
                        }))
                    )
                    .then_some(conn)
                })
                .unwrap();
            let welcome = Msg::Welcome {
                version: proto::VERSION,
                child_pid: 0,
                head: 0,
                base: 0,
                rows: 24,
                cols: 80,
            };
            proto::write_msg(&mut conn, &welcome).unwrap();
            while let Ok(Some(msg)) = proto::read_msg(&mut conn) {
                if matches!(msg, Msg::Signal { .. }) {
                    break;
                }
            }
            std::fs::remove_file(&socket).unwrap();
            let _ = conn.shutdown(std::net::Shutdown::Both);
        })
    }

    /// Once the kill has gone, no timer refuses the restart, not even a
    /// jar's look that comes round again (the refuter's round 3, mutant
    /// 2098b): a jar that takes the kill, then takes its socket away and
    /// closes the connection but runs on past the checks' time, is waited
    /// out. Once it has gone, the program's end unseen, whether the program
    /// outlived it is its caller's to look (`GoneUnseen`), never refused
    /// as told to end.
    #[test]
    fn a_jar_that_runs_on_past_the_checks_once_told_to_end_is_waited_out() {
        let dir = TestDir::new("jq");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("qqqq");
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        // The jar as a process: one that runs until the test ends it.
        let mut process = std::process::Command::new("sleep")
            .arg("600")
            .fork_spawn()
            .unwrap();
        let jar = super::super::process_of(process.id()).expect("premise: its start reads");
        let quiet = jar_that_goes_quiet_once_told(&socket);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(super::super::end_held(
                &place,
                &socket,
                Some(jar),
                None,
                None,
            ));
        });
        quiet.join().unwrap();
        // Past the checks' time, a timer would have refused by now.
        std::thread::sleep(super::super::END_HELD_WAIT + LET_GO_POLL * 5);
        let early = rx.try_recv().ok();
        let _ = process.kill();
        let _ = process.wait();
        let ended = early.unwrap_or_else(|| arrived("the restart to end", &rx));
        let e = ended.expect_err("premise: the program's end wasn't seen");
        assert!(
            e.downcast_ref::<super::super::GoneUnseen>().is_some(),
            "refused while it waited on its jar once the kill went: {e:#}"
        );
    }
}
