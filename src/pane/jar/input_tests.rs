//! What a jarred tab's input survives, as a tab without a jar survives it:
//! a confirmed file pipe larger than one of the jar's frames (the 3.0
//! review, C5), and a paste sent while the jar's inbox is past its cap,
//! which reaches the program whole or not at all (#2073).

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::time::Duration;

    use spyc_jar::proto;

    use super::super::tests::{END, built_jar, place_in, read_until, short_dir, spawn_in};
    use crate::fork_lock::Fork;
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
        let mut patience = crate::patience::Patience::new("`end` to reach the program");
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
            patience.tick(|| format!("it read {:?}", String::from_utf8_lossy(&seen)));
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
        let mut patience = crate::patience::Patience::new("the program to read the pipe whole");
        let mut seen = Vec::new();
        while !String::from_utf8_lossy(&seen).contains("whole") {
            patience.tick(String::new);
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

    /// `n` bytes of lines of `byte`, the last ending the last line: a
    /// terminal in canonical mode hands a reader no partial line.
    fn lines(n: usize, byte: u8) -> Vec<u8> {
        let line = [vec![byte; 99], vec![b'\n']].concat();
        let mut text = line.repeat(n / line.len() + 1);
        text.truncate(n);
        *text.last_mut().expect("some text") = b'\n';
        text
    }

    /// `text` as a bracketed paste.
    fn bracketed(text: &[u8]) -> Vec<u8> {
        [&b"\x1b[200~"[..], text, b"\x1b[201~"].concat()
    }

    /// Queue `bytes` as a confirmed pipe once the tab's input queue has room
    /// for it: what went before may still fill it.
    fn pipe_once_room(host: &mut PtyHost, bytes: &[u8]) {
        let mut patience = crate::patience::Patience::new("room in the input queue for the pipe");
        loop {
            match host.write_confirmed_pipe(bytes.to_vec()) {
                Ok(()) => return,
                Err(e) if format!("{e:#}").contains("queue full") => {}
                Err(e) => panic!("the pipe is refused otherwise: {e:#}"),
            }
            patience.tick(String::new);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The first note the tab takes of its jar.
    fn first_note(host: &PtyHost) -> String {
        let mut patience = crate::patience::Patience::new("a note of the tab's jar");
        loop {
            if let Some(note) = host.take_jar_notes().into_iter().next() {
                return note;
            }
            patience.tick(String::new);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The marker that ends what the gated program records, after a line
    /// break that ends whatever came before it.
    const MARK: &[u8] = b"\nEND\n";

    /// Type [`MARK`] until the program says `done`. A mark typed into a
    /// full inbox may be refused, and is typed again, as a user would.
    fn mark_reaches(host: &mut PtyHost) {
        use crate::pane::pty_host::PtyEvent;
        let mut patience = crate::patience::Patience::new("the mark to reach the program");
        let mut seen = Vec::new();
        loop {
            match host.write_all(MARK) {
                Ok(()) => {}
                Err(e) if e.to_string().contains("queue full") => {}
                Err(e) => panic!("the mark is refused otherwise: {e:#}"),
            }
            let rx = host.event_rx.as_ref().expect("the host's output");
            while let Ok(PtyEvent::Bytes(b)) = rx.recv_timeout(Duration::from_millis(200)) {
                seen.extend(b);
            }
            if String::from_utf8_lossy(&seen).contains("done") {
                return;
            }
            patience.tick(|| format!("it said {:?}", String::from_utf8_lossy(&seen)));
        }
    }

    /// A program that reads nothing of its terminal until a line is written
    /// to the FIFO `gate`, then records what it reads to `got`, up to a
    /// line that is `END`, and says `done`.
    fn gated_reader(gate: &std::path::Path, got: &std::path::Path) -> String {
        format!(
            "stty -echo; printf ready; read go < '{}'; sed '/^END$/q' > '{}'; printf done; \
             exec cat >/dev/null",
            gate.display(),
            got.display()
        )
    }

    /// How much of `paste` `got` holds after `before`, for a failure's
    /// message.
    fn paste_read(got: &[u8], before: &[u8], paste: &[u8]) -> String {
        let after = got.get(before.len()..).unwrap_or_default();
        let read = after.strip_suffix(MARK).unwrap_or(after);
        format!(
            "{} of the paste's {} bytes, its start {}, its end {}",
            read.len(),
            paste.len(),
            if read.starts_with(b"\x1b[200~") {
                "read"
            } else {
                "missing"
            },
            if read.ends_with(b"\x1b[201~") {
                "read"
            } else {
                "missing"
            },
        )
    }

    /// #2073: a paste sent while the jar's inbox is past its cap reaches the
    /// program whole once the program reads, or not at all, never with its
    /// end missing. The program reads nothing until the test lets it: a pipe
    /// as large as the inbox holds goes first, then the paste, whose first
    /// frame the jar takes and the next it refuses, the inbox past its cap.
    /// The program is let read once the tab has a note of its jar's.
    #[test]
    fn a_paste_behind_a_full_inbox_reaches_the_program_whole_or_not_at_all() {
        let dir = short_dir();
        let gate = dir.path().join("gate");
        let got = dir.path().join("got");
        let made = std::process::Command::new("mkfifo")
            .arg(&gate)
            .fork_status()
            .expect("run mkfifo");
        assert!(made.success(), "premise: the gate is made");
        let place = place_in(dir.path(), built_jar());
        let mut host = spawn_in(&place, &gated_reader(&gate, &got), dir.path()).unwrap();
        read_until(&host, "ready");
        let first = lines(spyc_jar::limits::INBOX_CAP, b'a');
        host.write_confirmed_pipe(first.clone())
            .expect("a pipe the inbox holds is taken");
        let paste = bracketed(&lines(3 << 20, b'b'));
        pipe_once_room(&mut host, &paste);
        let note = first_note(&host);
        {
            use std::io::Write as _;
            let mut open = std::fs::OpenOptions::new()
                .write(true)
                .open(&gate)
                .expect("open the gate");
            open.write_all(b"go\n").expect("let the program read");
        }
        mark_reaches(&mut host);
        let got = std::fs::read(&got).expect("what the program read");
        let whole = [&first[..], &paste, MARK].concat();
        let none = [&first[..], MARK].concat();
        assert!(
            got.starts_with(&first),
            "premise: the program read the first pipe whole; the tab's note: {note:?}"
        );
        assert!(
            got == whole || got == none,
            "the program read {}; the tab's note: {note:?}",
            paste_read(&got, &first, &paste)
        );
        host.shutdown(END);
    }

    /// #2073, the paste's start: the jar refuses the frame that carries it
    /// (its inbox past the cap) and takes the later ones (the program has
    /// read below the cap), as a jar of version 1 does. What the jar takes of
    /// the paste is all of it, in order, or none of it: its lines never
    /// reach the program without the start that makes them a paste.
    #[test]
    fn a_paste_whose_first_frame_is_refused_never_reaches_the_program_without_its_start() {
        use super::super::fake::{Heard, host_in_fake_jar};
        use spyc_jar::proto::Msg;
        let (jar, mut host) = host_in_fake_jar(std::process::id());
        jar.refuse_inputs(1, proto::reason::INVALID);
        let paste = bracketed(&lines(3 << 20, b'c'));
        host.write_confirmed_pipe(paste.clone())
            .expect("the paste is taken");
        host.write_all(b"END")
            .expect("a key after the paste is taken");
        let mut took = Vec::new();
        while !took.ends_with(b"END") {
            match jar.heard_for("the paste's frames, then the key") {
                Heard::Frame(Msg::Input { bytes }) => took.extend(bytes),
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the connection closed; the jar took {} bytes", took.len()),
            }
        }
        took.truncate(took.len() - 3);
        assert!(
            took == paste || took.is_empty(),
            "the jar took {}",
            paste_read(&took, &[], &paste)
        );
    }

    /// The tab says when input waits for its program to read: a paste the
    /// jar refused while full is held, not lost, and the user hears so.
    #[test]
    fn input_the_jar_refuses_while_full_is_held_and_the_tab_says_so() {
        use super::super::fake::{Heard, host_in_fake_jar};
        use spyc_jar::proto::Msg;
        let (jar, mut host) = host_in_fake_jar(std::process::id());
        jar.refuse_inputs(2, proto::reason::INVALID);
        let paste = bracketed(&lines(2 << 20, b'd'));
        host.write_confirmed_pipe(paste.clone())
            .expect("the paste is taken");
        let mut took = Vec::new();
        while took.len() < paste.len() {
            match jar.heard_for("the paste's frames") {
                Heard::Frame(Msg::Input { bytes }) => took.extend(bytes),
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the connection closed; the jar took {} bytes", took.len()),
            }
        }
        assert!(
            took == paste,
            "the jar took {}",
            paste_read(&took, &[], &paste)
        );
        let notes = host.take_jar_notes();
        assert!(
            notes
                .iter()
                .any(|n| n.starts_with("input waits: the program isn't reading its input; ")),
            "the tab said: {notes:?}"
        );
    }

    /// A frame the jar refuses otherwise than for a full inbox (here as
    /// once the owner's lease has gone) ends the write there: no later part
    /// of it is sent, so the program never reads one without what came
    /// before it, and the tab says how much went. The next write goes on
    /// its own.
    #[test]
    fn a_write_the_jar_stops_taking_sends_nothing_after_the_refused_frame_and_says_so() {
        use super::super::fake::{Heard, host_in_fake_jar};
        use spyc_jar::proto::Msg;
        let (jar, mut host) = host_in_fake_jar(std::process::id());
        jar.refuse_inputs_after(1, 1, proto::reason::ROLE_NOT_PERMITTED);
        let paste = bracketed(&lines(3 << 20, b'e'));
        host.write_confirmed_pipe(paste.clone())
            .expect("the paste is taken");
        host.write_all(b"END")
            .expect("a key after the paste is taken");
        let mut took = Vec::new();
        while !took.ends_with(b"END") {
            match jar.heard_for("the paste's first frame, then the key") {
                Heard::Frame(Msg::Input { bytes }) => took.extend(bytes),
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the connection closed; the jar took {} bytes", took.len()),
            }
        }
        took.truncate(took.len() - 3);
        assert!(
            took == paste[..1 << 20],
            "the jar took {}: the paste's first frame alone, the frame after it refused",
            paste_read(&took, &[], &paste)
        );
        assert_eq!(
            first_note(&host),
            format!(
                "input cut: {} of {} bytes went, then its jar no longer takes this tab's input",
                1 << 20,
                paste.len()
            )
        );
    }

    /// A write waiting on the jar's answer ends with its connection: a batch
    /// sent to a jar that stopped reading, then went, doesn't hold the tab's
    /// input queue.
    #[test]
    fn a_write_waiting_on_a_jar_that_goes_ends_with_its_connection() {
        use super::super::fake::host_in_fake_jar;
        let (jar, mut host) = host_in_fake_jar(std::process::id());
        let _held = jar.hold();
        host.write_all(b"typed as the jar reads nothing")
            .expect("queued");
        jar.vanish();
        let big = vec![b'x'; crate::pane::pty_host::MAX_INPUT_BYTES];
        let mut patience =
            crate::patience::Patience::new("the tab's input queue to drain once its jar went");
        loop {
            match host.write_all(&big) {
                Ok(()) => break,
                Err(e) if format!("{e:#}").contains("queue full") => {}
                Err(e) => panic!("refused otherwise: {e:#}"),
            }
            patience.tick(|| "the batch sent before the jar went still holds the queue".into());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The control: the same pipe and the same key, with no jar.
    #[test]
    fn a_pipe_over_the_frame_limit_leaves_a_tabs_input_working_without_a_jar() {
        let dir = short_dir();
        let mut host = PtyHost::spawn(crate::pane::pty_host::PtySpec {
            project_env: &[],
            shell: None,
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
            record_process: None,
            earlier: crate::pane::earlier::Earlier::None,
            forget: crate::pane::earlier::Forget::default(),
            keep_unfinished: false,
        })
        .unwrap();
        read_until(&host, "ready");
        host.write_confirmed_pipe(over_a_frame()).unwrap();
        end_reaches(&mut host);
        host.shutdown(END);
    }
}
