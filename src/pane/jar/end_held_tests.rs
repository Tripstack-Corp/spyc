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

    use super::super::ReplayGate;
    use super::super::place::{HOLD, Place};
    use super::super::take::LET_GO_POLL;
    use super::super::test_dir::TestDir;
    use super::super::tests::host_in_fake_jar_gated;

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
        let ended = super::super::end_held(&place, jar.socket(), None, Some(&own), None);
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
    /// still runs, and so may its program, is refused at the restart's
    /// bound, never read as ended (the refuter's probe). It is asked again
    /// at most once a `LET_GO_POLL`, never in a spin: each ask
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
        let ended = super::super::end_held(&place, &socket, None, None, None);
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
    /// connection has nothing left to end: the jar has gone, so its program
    /// has, and the restart goes on. It refused, starting nothing, on the
    /// connection's end.
    #[test]
    fn a_restart_whose_jar_goes_as_it_connects_goes_on() {
        let dir = TestDir::new("je");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("eeee");
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        let jar = jar_that_ends_once_it_welcomes(&socket);
        let ended = super::super::end_held(&place, &socket, None, None, None);
        jar.join().unwrap();
        assert!(
            ended.is_ok(),
            "the restart refused though its jar went: {:#}",
            ended.unwrap_err()
        );
    }
}
