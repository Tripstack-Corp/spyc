//! What a jarred tab's input survives, as a tab without a jar survives it:
//! a confirmed file pipe larger than one of the jar's frames (the 3.0
//! review, C5).

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::time::{Duration, Instant};

    use spyc_jar::proto;

    use super::super::tests::{END, built_jar, place_in, read_until, short_dir, spawn_in};
    use crate::pane::pty_host::PtyHost;

    /// What the tests' program reads: lines, until one that is `end`.
    const PROGRAM: &str = "stty -echo; printf ready; exec grep --line-buffered -x end";

    /// A pipe of lines, more than one of the jar's frames holds.
    fn over_a_frame() -> Vec<u8> {
        let line = [vec![b'a'; 99], vec![b'\n']].concat();
        let payload = line.repeat(170_000);
        assert!(
            payload.len() > proto::MAX_FRAME,
            "premise: over the frame limit"
        );
        payload
    }

    /// Type `end` until the program has read it. What the pipe left unread
    /// may still fill the room ahead of the program (the input queue, or the
    /// jar's inbox, which refuses more while full), so a key typed into it
    /// is typed again, as a user would; a write that fails otherwise fails
    /// the test.
    fn end_reaches(host: &mut PtyHost) -> String {
        use crate::pane::pty_host::PtyEvent;
        let until = Instant::now() + Duration::from_secs(60);
        let mut seen = Vec::new();
        loop {
            match host.write_all(b"end\n") {
                Ok(()) => {}
                Err(e) if e.to_string().contains("queue full") => {}
                Err(e) => panic!("input after a large pipe is still accepted: {e:#}"),
            }
            let rx = host.event_rx.as_ref().expect("the host's output");
            while let Ok(PtyEvent::Bytes(b)) = rx.recv_timeout(Duration::from_millis(200)) {
                seen.extend(b);
            }
            let text = String::from_utf8_lossy(&seen);
            if text.contains("end") {
                return text.into_owned();
            }
            assert!(
                Instant::now() < until,
                "`end` never reached the program: {:?}",
                String::from_utf8_lossy(&seen)
            );
        }
    }

    /// C5: a confirmed pipe over the jar's frame limit (16 MiB) into a jarred
    /// tab leaves its input working, as it does without a jar: whatever
    /// becomes of the pipe, what is typed after it reaches the program.
    #[test]
    fn a_pipe_over_the_frame_limit_leaves_a_jarred_tabs_input_working() {
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        let mut host = spawn_in(&place, PROGRAM, dir.path()).unwrap();
        read_until(&host, "ready");
        let _ = host.write_confirmed_pipe(over_a_frame());
        end_reaches(&mut host);
        host.shutdown(END);
    }

    /// C5, as the owner decided: a jar's inbox holds one frame's worth (16
    /// MiB), and no version 1 frame says what the program has read, so a
    /// larger pipe can't reach a jarred program whole. None of it is sent:
    /// the pipe is refused naming the limit, and the program reads nothing of
    /// it.
    #[test]
    fn a_pipe_over_the_jars_inbox_is_refused_whole_naming_its_limit() {
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        let mut host = spawn_in(&place, "stty -echo; printf ready; exec cat", dir.path()).unwrap();
        read_until(&host, "ready");
        let refused = host
            .write_confirmed_pipe(over_a_frame())
            .expect_err("a pipe over the jar's inbox was taken");
        let limit = format!("{} MiB", proto::MAX_FRAME >> 20);
        assert!(format!("{refused:#}").contains(&limit), "{refused:#}");
        let read = end_reaches(&mut host);
        assert!(!read.contains("aaaa"), "the program read some of the pipe");
        host.shutdown(END);
    }

    /// A confirmed pipe as large as the jar's inbox holds, more than one
    /// frame can carry with its header, reaches a jarred program whole, in
    /// order: it goes as several frames.
    #[test]
    fn a_pipe_within_the_jars_inbox_reaches_a_jarred_program_whole() {
        let line = [vec![b'a'; 99], vec![b'\n']].concat();
        let mut payload = line.repeat(spyc_jar::limits::INBOX_CAP / line.len());
        payload.resize(spyc_jar::limits::INBOX_CAP, b'a');
        // A terminal in canonical mode hands a reader no partial line.
        *payload.last_mut().expect("a payload") = b'\n';
        assert!(
            payload.len() == spyc_jar::limits::INBOX_CAP && payload.len() >= proto::MAX_FRAME,
            "premise: a pipe the jar's inbox holds and one frame can't"
        );
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        let program = format!(
            "stty -echo; printf ready; head -c {} >/dev/null && printf whole; exec cat",
            payload.len()
        );
        let mut host = spawn_in(&place, &program, dir.path()).unwrap();
        read_until(&host, "ready");
        host.write_confirmed_pipe(payload)
            .expect("the pipe is taken");
        // The program reads 16 MiB through its terminal first, which a loaded
        // machine takes its time over: waited for as a state.
        let rx = host.event_rx.as_ref().expect("the host's output");
        let until = Instant::now() + Duration::from_secs(120);
        let mut seen = Vec::new();
        while !String::from_utf8_lossy(&seen).contains("whole") {
            assert!(
                Instant::now() < until,
                "the program never read the pipe whole"
            );
            if let Ok(crate::pane::pty_host::PtyEvent::Bytes(b)) =
                rx.recv_timeout(Duration::from_millis(200))
            {
                seen.extend(b);
            }
        }
        end_reaches(&mut host);
        host.shutdown(END);
    }

    /// C4: what spyc holds for a jar that has stopped reading its socket is
    /// bounded: past the input queue's bound a write is refused "input was
    /// not sent", as a tab without a jar refuses one, and stays refused while
    /// the jar is stopped, rather than spyc's queue growing without end. The
    /// jar is stopped with `SIGSTOP` and continued before the test ends, well
    /// inside its connection's `WRITE_STALL`. A hundred refusals in a row end
    /// the writing; more than four input queues taken fails the test.
    #[test]
    #[ignore = "red until #1429: fix/jar-input-refused-1429"]
    fn input_for_a_stopped_jar_is_held_in_spyc_no_further_than_the_queues_bound() {
        use rustix::process::{Pid, Signal, kill_process};
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        let mut host =
            spawn_in(&place, "printf ready; exec tail -f /dev/null", dir.path()).unwrap();
        read_until(&host, "ready");
        let socket = host.jar_socket().expect("a jarred tab").to_path_buf();
        let fields = spyc_jar::client::describe(&socket).expect("the jar describes itself");
        let jar = fields
            .iter()
            .find(|(k, _)| k == "pid")
            .and_then(|(_, v)| v.parse().ok())
            .and_then(Pid::from_raw)
            .expect("the jar names its pid");
        kill_process(jar, Signal::STOP).unwrap();
        let chunk = vec![b'x'; 1 << 20];
        let bound = 4 * crate::pane::pty_host::MAX_INPUT_BYTES;
        let (mut taken, mut refused_in_a_row) = (0, 0);
        let outcome = loop {
            if refused_in_a_row >= 100 {
                break Ok(());
            }
            if taken > bound {
                break Err(format!(
                    "{taken} bytes taken for a jar that reads nothing, past {bound}"
                ));
            }
            match host.write_all(&chunk) {
                Ok(()) => {
                    taken += chunk.len();
                    refused_in_a_row = 0;
                }
                Err(e) if format!("{e:#}").contains("input was not sent") => {
                    refused_in_a_row += 1;
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => break Err(format!("the write failed otherwise: {e:#}")),
            }
        };
        kill_process(jar, Signal::CONT).unwrap();
        host.shutdown(END);
        outcome.unwrap();
    }

    /// The control: the same pipe and the same key, with no jar.
    #[test]
    fn a_pipe_over_the_frame_limit_leaves_a_tabs_input_working_without_a_jar() {
        let dir = short_dir();
        let mut host = PtyHost::spawn(crate::pane::pty_host::PtySpec {
            project_env: &[],
            command: PROGRAM,
            rows: 24,
            cols: 80,
            cwd: dir.path(),
            env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: None,
            record: None,
        })
        .unwrap();
        read_until(&host, "ready");
        host.write_confirmed_pipe(over_a_frame()).unwrap();
        end_reaches(&mut host);
        host.shutdown(END);
    }
}
