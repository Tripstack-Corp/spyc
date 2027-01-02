//! What a jarred tab's input survives, as a tab without a jar survives it:
//! a confirmed file pipe larger than one of the jar's frames (#1430), and a
//! paste sent while the jar's inbox is past its cap, which reaches the
//! program whole or not at all (#2073).

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use spyc_jar::pause::Gate;
    use spyc_jar::proto::{self, JarSignal};

    use super::super::Spec;
    use super::super::tests::{
        END, built_jar, new_spec, place_in, read_until, short_dir, spawn_in, spawn_spec,
    };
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

    /// A confirmed pipe over the jar's frame limit (16 MiB) into a jarred tab
    /// leaves its input working, as it does without a jar: whatever becomes
    /// of the pipe, what is typed after it reaches the program.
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

    /// A jar's inbox holds one frame's worth (16 MiB), and no version 1 frame
    /// says what the program has read, so a larger pipe can't reach a jarred
    /// program whole. None of it is sent: the pipe is refused naming the
    /// limit, and the program reads nothing of it.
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

    /// What spyc holds for a jar that has stopped reading its socket is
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
                "only {} of {} bytes of input were sent: its jar no longer takes this tab's input",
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

    /// What never went to the fake jar, now gone, for the pane that takes its
    /// tab back to send.
    fn kept_once_it_went(host: &PtyHost) -> Vec<Vec<u8>> {
        crate::patience::until(
            "the tab to hear that its jar went",
            Duration::from_millis(10),
            || host.own_link().is_none(),
        );
        host.take_unsent_input()
    }

    /// #2608: the jar takes a key, and its connection ends before it says so,
    /// as when spyc is stopped past its lease just as it sends one. The
    /// program has read the key, or may have: it never goes again, and the
    /// tab says that it was held back.
    #[test]
    fn a_key_the_jar_took_unsaid_never_goes_again_and_the_tab_says_so() {
        use super::super::fake::{Heard, host_in_fake_jar};
        use spyc_jar::proto::Msg;
        let (jar, mut host) = host_in_fake_jar(std::process::id());
        jar.hold_answers();
        host.write_all(b"K").expect("queued");
        loop {
            match jar.heard_for("the key") {
                Heard::Frame(Msg::Input { bytes }) if bytes == b"K" => break,
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the connection closed before the key"),
            }
        }
        jar.vanish();
        let again = kept_once_it_went(&host);
        assert!(again.is_empty(), "the key would go twice: {again:?}");
        let note = first_note(&host);
        assert!(
            note.contains("may not have reached the program") && note.contains("1 byte"),
            "the tab said: {note:?}"
        );
    }

    /// A paste the jar took the first frame of never goes again from its start,
    /// though its second surely never went: the tab says where it was cut.
    #[test]
    fn a_paste_cut_as_its_jar_goes_never_goes_again_from_its_start() {
        use super::super::fake::{Heard, host_in_fake_jar};
        use spyc_jar::proto::Msg;
        let (jar, mut host) = host_in_fake_jar(std::process::id());
        // The second frame, more than the socket holds, never goes whole.
        jar.hold_after_answering(1);
        let paste = bracketed(&lines(2 << 20, b'f'));
        host.write_confirmed_pipe(paste.clone())
            .expect("the paste is taken");
        loop {
            match jar.heard_for("the paste's first frame") {
                Heard::Frame(Msg::Input { bytes }) if bytes == paste[..1 << 20] => break,
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the connection closed before the paste"),
            }
        }
        let taken = || host.jar_signals().expect("a jar").0.input.pairs_answered();
        crate::patience::until(
            "the tab to hear that the first frame was taken",
            Duration::from_millis(10),
            || taken() == 1,
        );
        jar.vanish();
        let again = kept_once_it_went(&host);
        assert!(
            again.is_empty(),
            "{} bytes would go again",
            again.concat().len()
        );
        assert_eq!(
            first_note(&host),
            format!(
                "only {} of {} bytes of input were sent: its jar's connection ended",
                1 << 20,
                paste.len()
            )
        );
    }

    /// A paste of one frame that never went whole goes again, all of it: the
    /// jar acts on whole frames alone. So does one the jar refused.
    #[test]
    fn a_paste_the_jar_surely_never_took_goes_again_whole() {
        use super::super::fake::host_in_fake_jar;
        for refused in [false, true] {
            let (jar, mut host) = host_in_fake_jar(std::process::id());
            let paste = bracketed(&lines(900 << 10, b'g'));
            if refused {
                jar.refuse_inputs(1, proto::reason::INVALID);
                jar.hold_after_answering(1);
            } else {
                jar.hold();
            }
            host.write_confirmed_pipe(paste.clone())
                .expect("the paste is taken");
            if refused {
                assert!(first_note(&host).starts_with("input waits: "));
            }
            jar.vanish();
            assert!(
                kept_once_it_went(&host).concat() == paste,
                "the paste was dropped, refused by the jar: {refused}"
            );
        }
    }

    /// A jar that ends a tab's lease shuts its own writing half and leaves the
    /// other open, so a paste it isn't reading stays in the write in hand.
    /// Part of a frame is no frame: the paste goes again whole, the tab says
    /// nothing of a lost one, and the jar, reading on, never gets it.
    #[test]
    fn a_paste_in_hand_as_its_jar_ends_the_lease_goes_again_whole() {
        let (jar, mut host) = super::super::fake::host_in_fake_jar(std::process::id());
        let held = jar.hold();
        let paste = bracketed(&lines(900 << 10, b'h'));
        host.write_confirmed_pipe(paste.clone())
            .expect("the paste is taken");
        jar.ends_the_lease();
        let again = kept_once_it_went(&host).concat();
        let said = host.take_jar_notes();
        assert!(
            again == paste,
            "{} of {} bytes go again; the tab said {said:?}",
            again.len(),
            paste.len()
        );
        assert_eq!(said, Vec::<String>::new());
        held.go_on();
        let frames = jar.rest();
        assert!(
            !frames
                .iter()
                .any(|m| matches!(m, proto::Msg::Input { bytes } if !bytes.is_empty())),
            "the paste that goes again reached the jar too"
        );
    }

    /// A `spyc-jar` that stops at each of `points` whose FIFO a test has made
    /// in `dir`.
    fn paused_jar(dir: &Path, points: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let jar = dir.join("paused-jar");
        crate::fork_lock::write_file(
            &jar,
            format!(
                "#!/bin/sh\nSPYC_JAR_PAUSE={points} SPYC_JAR_PAUSE_DIR='{}' exec '{}' \"$@\"\n",
                dir.display(),
                built_jar().display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&jar, std::fs::Permissions::from_mode(0o755)).unwrap();
        jar
    }

    fn fifo(at: &Path) {
        let made = std::process::Command::new("mkfifo").arg(at).fork_status();
        assert!(made.unwrap().success(), "mkfifo {}", at.display());
    }

    /// The jar stands at the point of the FIFO `at`, until this is dropped.
    fn stands_at(at: &Path) -> Gate {
        let mut held = None;
        crate::patience::until(
            "the jar to reach its pause point",
            Duration::from_millis(10),
            || {
                held = Gate::open_now(at).ok();
                held.is_some()
            },
        );
        held.expect("the jar stands there")
    }

    /// What came of input sent to a real jar that let its owner go with the
    /// input still on its way.
    struct LetGo {
        /// What the program read, the old owner's input and the new one's.
        read: Vec<u8>,
        /// What the old owner kept for the new one, which sent it.
        again: Vec<u8>,
        said: Vec<String>,
    }

    /// Send `paste` to a real jar whose reader stands at a frame ahead of it
    /// or, with `first_taken`, just behind its first frame. Then its program
    /// asks to be detached, so the jar lets the owner go with what it sent
    /// unread. The next owner sends what was kept, the old connection is read
    /// to its end, and only then does the next owner type `END`.
    fn let_go_with_input_on_its_way(paste: &[u8], first_taken: bool) -> LetGo {
        let dir = short_dir();
        let at = |name: &str| dir.path().join(name);
        let place = place_in(
            dir.path(),
            paused_jar(dir.path(), "owner-acts,input-queues,owner-read-ended"),
        );
        let (asks, got) = (at("asks"), at("got"));
        fifo(&asks);
        let mut ask = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&asks)
            .unwrap();
        // A script, since an interactive shell, as a tab's may be, would put
        // the `cat` in a background group, which can't read the terminal.
        let script = at("program");
        let lines = format!(
            "stty raw -echo; exec 3<&0; cat <&3 > '{}' & exec '{}' program-events < '{}'",
            got.display(),
            built_jar().display(),
            asks.display()
        );
        crate::fork_lock::write_file(&script, lines).unwrap();
        let program = format!("exec sh '{}'", script.display());
        let mut host = spawn_in(&place, &program, dir.path()).unwrap();
        read_until(&host, "program: attached");
        let socket = host.jar_socket().expect("a jarred tab").to_path_buf();
        let signals = host.jar_signals().expect("a jar");
        let written = || {
            crate::patience::until("the frames to go", Duration::from_millis(10), || {
                signals.0.out.queued() == 0
            });
        };
        let read = || std::fs::read(&got).unwrap_or_default();
        let reader = if first_taken {
            fifo(&at("input-queues"));
            host.write_confirmed_pipe(paste.to_vec()).expect("taken");
            let first = stands_at(&at("input-queues"));
            fifo(&at("owner-acts"));
            host.signal(JarSignal::Continue).expect("a frame behind it");
            written();
            drop(first);
            let reader = stands_at(&at("owner-acts"));
            crate::patience::until(
                "the program to read the first frame",
                Duration::from_millis(10),
                || read().len() == 1 << 20,
            );
            reader
        } else {
            fifo(&at("owner-acts"));
            host.signal(JarSignal::Continue).expect("a frame before it");
            let reader = stands_at(&at("owner-acts"));
            host.write_confirmed_pipe(paste.to_vec()).expect("taken");
            reader
        };
        if paste.len() < 8000 {
            written();
        }
        fifo(&at("owner-read-ended"));
        ask.write_all(b"detach\n").expect("ask to be detached");
        let again = kept_once_it_went(&host).concat();
        let said = host.take_jar_notes();
        host.sever_jar();
        std::mem::forget(host);
        let back = Spec {
            adopt: Some(socket),
            retake: true,
            ..new_spec(&place, "0123456789abcdef")
        };
        let forget = crate::pane::earlier::Forget::default();
        let mut next = spawn_spec(back, &forget, &program, dir.path()).unwrap();
        if !again.is_empty() {
            next.write_confirmed_pipe(again.clone()).expect("taken");
        }
        drop(reader);
        drop(stands_at(&at("owner-read-ended")));
        next.write_all(b"END").expect("taken");
        crate::patience::until(
            "the program to read the new owner's END",
            Duration::from_millis(10),
            || read().ends_with(b"END"),
        );
        next.shutdown(END);
        LetGo {
            read: read(),
            again,
            said,
        }
    }

    /// A real jar lets its owner go, its reader not at the paste yet: part of
    /// the frame is in the connection, the rest in the write in hand. The
    /// program reads the paste once, by the next owner, and nothing is said.
    #[test]
    fn a_paste_half_way_to_a_real_jar_that_lets_go_is_read_once() {
        let paste = bracketed(&lines(900 << 10, b'r'));
        let LetGo { read, again, said } = let_go_with_input_on_its_way(&paste, false);
        assert!(
            again == paste,
            "{} of {} bytes go again; the tab said {said:?}",
            again.len(),
            paste.len()
        );
        assert_eq!(said, Vec::<String>::new());
        assert!(
            read == [&paste[..], b"END"].concat(),
            "the program read {} bytes of a paste of {}",
            read.len(),
            paste.len()
        );
    }

    /// The same with input that went whole. A jar acts on nothing of an owner
    /// it has let go, but spyc can't tell that from one that took it: the input
    /// never goes again, and the tab says so.
    #[test]
    fn input_gone_whole_to_a_real_jar_that_lets_go_is_said_and_never_goes_again() {
        let paste = bracketed(b"one\ntwo\n");
        let LetGo { read, again, said } = let_go_with_input_on_its_way(&paste, false);
        assert!(again.is_empty(), "it would go again: {again:?}");
        assert!(
            matches!(&said[..], [note] if note.starts_with("20 of 20 bytes of input may not")),
            "the tab said {said:?}"
        );
        assert_eq!(String::from_utf8_lossy(&read), "END");
    }

    /// The same with a paste whose first frame the program has read and whose
    /// second is half way. None of it goes again, the tab says where it was
    /// cut, and the jar closes the paste ahead of what the next owner types.
    #[test]
    fn a_paste_a_real_jar_lets_go_of_half_taken_is_closed_and_never_goes_again() {
        let paste = bracketed(&lines(2 << 20, b's'));
        let LetGo { read, again, said } = let_go_with_input_on_its_way(&paste, true);
        assert!(again.is_empty(), "{} bytes would go again", again.len());
        assert_eq!(
            said,
            [format!(
                "only {} of {} bytes of input were sent: its jar's connection ended",
                1 << 20,
                paste.len()
            )]
        );
        assert!(
            read == [&paste[..1 << 20], b"\x1b[201~END"].concat(),
            "the program read {} bytes, which end {:?}",
            read.len(),
            String::from_utf8_lossy(&read[read.len().saturating_sub(20)..])
        );
    }

    /// The same with input that ends at the edge of what macOS's socket holds
    /// (8 KiB), so that none, all but the last byte, or all of it is in the
    /// connection as a real jar lets go: the program reads it once if it goes
    /// again, and the tab says so if it doesn't.
    #[test]
    fn input_at_the_edge_of_a_real_jars_socket_is_read_once_or_said() {
        let marks = bracketed(b"").len();
        let ahead =
            proto::encode(&proto::Msg::Ping { n: 0 }).len() + proto::encode(&input(b"")).len();
        for end in [8000, 8164, 8165, 8178, 8179, 8180, 8193, 8207] {
            let paste = bracketed(&vec![b'e'; end - ahead - marks]);
            let LetGo { read, again, said } = let_go_with_input_on_its_way(&paste, false);
            if again.is_empty() {
                assert!(read == b"END", "ending at {end}: {} bytes read", read.len());
                assert!(
                    matches!(&said[..], [note] if note.contains("may not have reached")),
                    "ending at {end}: the tab said {said:?}"
                );
            } else {
                assert!(again == paste, "ending at {end}: part of it goes again");
                assert!(
                    read == [&paste[..], b"END"].concat(),
                    "ending at {end}: {} bytes read of a paste of {}",
                    read.len(),
                    paste.len()
                );
                assert_eq!(said, Vec::<String>::new(), "ending at {end}");
            }
            if end == 8000 || !cfg!(target_os = "macos") {
                assert!(again.is_empty(), "ending at {end}: it went, and goes again");
            } else if end > 8192 {
                assert!(!again.is_empty(), "ending at {end}: it never went whole");
            }
            eprintln!("ending at {end}: goes again: {}", !again.is_empty());
        }
    }

    /// What goes again never reached the jar. A frame can be in the socket
    /// whole, the ping behind it held back, as its jar ends the lease: macOS
    /// then ends the write with an error alone, which doesn't say how much of
    /// it went. Each length is at the edge of what a socket holds there
    /// (8 KiB); Linux's holds them all.
    #[test]
    fn input_whole_in_the_socket_as_its_jar_ends_the_lease_never_goes_again() {
        use super::super::fake::host_in_fake_jar;
        use proto::Msg;
        let ahead = proto::encode(&Msg::Ping { n: 0 }).len() + proto::encode(&input(b"")).len();
        for end in [8185, 8192, 8193] {
            let (jar, mut host) = host_in_fake_jar(std::process::id());
            // Nothing waits in the socket: the jar reads no further than a key.
            jar.hold_after_answering(1);
            host.write_all(b"K").expect("queued");
            let link = host.jar_signals().expect("a jar");
            crate::patience::until(
                "the jar to answer the key",
                Duration::from_millis(1),
                || link.0.input.pairs_answered() == 1,
            );
            let typed = vec![b'i'; end - ahead];
            host.write_all(&typed).expect("queued");
            crate::patience::until(
                "the input to go to the connection's writer",
                Duration::from_millis(1),
                || link.0.out.sent_together().len() == 2,
            );
            jar.ends_the_lease();
            let again = kept_once_it_went(&host).concat();
            let said = host.take_jar_notes();
            drop((link, host));
            jar.hold().go_on();
            let took = jar.rest().contains(&input(&typed));
            assert!(
                again.is_empty() || (again == typed && !took),
                "ending at byte {end}: {} bytes go again, and the jar took them: {took}",
                again.len()
            );
            assert!(
                !again.is_empty() || said.iter().any(|n| n.contains("may not have reached")),
                "ending at byte {end}: nothing goes again, and the tab said {said:?}"
            );
        }
    }

    /// #2608: the jar refuses a key, and its connection ends before the pong
    /// behind the refusal. The refusal alone says that the program never read
    /// the key: it goes again, and the tab says nothing of a lost one.
    #[test]
    fn a_key_refused_as_its_jar_goes_goes_again() {
        let (jar, mut host) = super::super::fake::host_in_fake_jar(std::process::id());
        jar.hold_answers();
        jar.refuse_inputs(1, proto::reason::INVALID);
        host.write_all(b"K").expect("queued");
        jar.until_an_answer_is_held();
        jar.vanish();
        assert_eq!(kept_once_it_went(&host), [b"K".to_vec()]);
        assert_eq!(host.take_jar_notes(), Vec::<String>::new());
    }

    /// #2608: a program that ends with a key unanswered will never read it, and
    /// its tab isn't taken back. Its writer leaves the connection open: closed
    /// under a jar that reads slowly, it could drop the word that its exit was
    /// heard, which the jar waits for.
    #[test]
    fn a_key_unanswered_as_its_program_ends_closes_nothing() {
        let (mut jar, host) = a_key_unanswered();
        jar.send(&proto::Msg::Exited {
            code: 0,
            signaled: false,
        });
        assert_eq!(kept_once_it_went(&host), Vec::<Vec<u8>>::new());
        assert_eq!(host.take_jar_notes(), Vec::<String>::new());
        assert!(
            !host.jar_signals().expect("a jar").closing(),
            "the writer closed the connection as the program ended"
        );
    }

    /// The next `count` bytes the jar takes, as the `Input` and `Reply` frames
    /// they came in, empty ones aside.
    fn frames_of(jar: &super::super::fake::FakeJar, count: usize) -> Vec<proto::Msg> {
        use super::super::fake::Heard;
        use spyc_jar::proto::Msg;
        let (mut frames, mut taken) = (Vec::new(), 0);
        while taken < count {
            match jar.heard_for("the tab's input") {
                Heard::Frame(m @ (Msg::Input { .. } | Msg::Reply { .. })) => {
                    let (Msg::Input { bytes } | Msg::Reply { bytes }) = &m else {
                        unreachable!("matched above");
                    };
                    if !bytes.is_empty() {
                        taken += bytes.len();
                        frames.push(m);
                    }
                }
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the connection closed; the jar took {taken} bytes"),
            }
        }
        frames
    }

    /// `bytes` as one `Input` frame.
    fn input(bytes: &[u8]) -> proto::Msg {
        proto::Msg::Input {
            bytes: bytes.to_vec(),
        }
    }

    /// A tab whose jar has yet to answer its first key, `a`: what is typed
    /// next is all queued by the time the jar answers.
    fn a_key_unanswered() -> (super::super::fake::FakeJar, PtyHost) {
        let (jar, mut host) = super::super::fake::host_in_fake_jar(std::process::id());
        jar.hold_answers();
        host.write_all(b"a").expect("the first key is queued");
        assert!(
            frames_of(&jar, 1) == [input(b"a")],
            "premise: the first key goes at once"
        );
        (jar, host)
    }

    /// #2349: typing never falls behind a jar that answers late. Two keys are
    /// typed for each answer, as at a key every 100 ms with the jar's answer
    /// 200 ms away, thirty in all; the last goes within two answers of being
    /// typed. Counted in answers, so no clock decides.
    #[test]
    fn the_last_of_thirty_keys_typed_two_an_answer_goes_within_two_answers() {
        use spyc_jar::proto::Msg;
        let (mut jar, mut host) = super::super::fake::host_in_fake_jar(std::process::id());
        jar.hold_answers();
        let keys: Vec<u8> = (b'a'..=b'z').chain(b'0'..=b'3').collect();
        let mut took = Vec::new();
        let mut take_a_frame = |jar: &mut super::super::fake::FakeJar| {
            for frame in frames_of(jar, 1) {
                if let Msg::Input { bytes } = frame {
                    took.extend(bytes);
                }
            }
            jar.answer_one();
            took.len()
        };
        let mut gone = 0;
        for two in keys.chunks(2) {
            for key in two {
                host.write_all(&[*key]).expect("the key is queued");
            }
            gone = take_a_frame(&mut jar);
        }
        let mut answers = 0;
        while gone < keys.len() {
            gone = take_a_frame(&mut jar);
            answers += 1;
        }
        assert!(
            answers <= 2,
            "the last key went {answers} answers after it was typed"
        );
        assert_eq!(took, keys, "every key, in order");
    }

    /// #2349: a frame of keys that went together, refused while the jar's
    /// inbox is full, goes again before any later key: no hole.
    #[test]
    fn keys_that_go_together_and_are_refused_go_again_before_a_later_key() {
        use spyc_jar::proto::Msg;
        let (mut jar, mut host) = a_key_unanswered();
        for key in b'b'..=b'y' {
            host.write_all(&[key]).expect("the key is queued");
        }
        jar.refuse_inputs(1, proto::reason::INVALID);
        jar.answer_all();
        assert!(
            first_note(&host).ends_with("; 24 bytes held"),
            "premise: the refused frame held every key typed meanwhile"
        );
        host.write_all(b"z").expect("the key is queued");
        let took: Vec<u8> = frames_of(&jar, 25)
            .into_iter()
            .flat_map(|m| match m {
                Msg::Input { bytes } => bytes,
                _ => Vec::new(),
            })
            .collect();
        assert_eq!(took, (b'b'..=b'z').collect::<Vec<u8>>());
    }

    /// #2349: keys that went together in a frame the jar will not take are
    /// lost together, none of them read without those before it, and the tab
    /// says so; a key typed after goes on its own.
    #[test]
    fn keys_that_go_together_and_are_not_taken_are_lost_together() {
        let (mut jar, mut host) = a_key_unanswered();
        for key in b'b'..=b'y' {
            host.write_all(&[key]).expect("the key is queued");
        }
        jar.refuse_inputs(1, proto::reason::ROLE_NOT_PERMITTED);
        jar.answer_all();
        assert_eq!(
            first_note(&host),
            "input not sent: its jar no longer takes this tab's input"
        );
        host.write_all(b"z").expect("the key is queued");
        assert_eq!(frames_of(&jar, 1), [input(b"z")]);
    }

    /// #2349: a paste typed around goes whole in one frame, and one that
    /// would take the frame past 64 KiB goes in a frame of its own.
    #[test]
    fn a_paste_queued_among_keys_goes_whole_in_one_frame() {
        let (mut jar, mut host) = a_key_unanswered();
        let small = bracketed(&lines(1000, b'p'));
        let large = bracketed(&lines(64 << 10, b'q'));
        for typed in [&b"b"[..], &small, b"c", &large, b"d"] {
            host.write_all(typed).expect("queued");
        }
        jar.answer_all();
        let frames = frames_of(&jar, small.len() + large.len() + 3);
        let sizes: Vec<usize> = frames
            .iter()
            .map(|m| match m {
                proto::Msg::Input { bytes } => bytes.len(),
                _ => 0,
            })
            .collect();
        assert!(
            frames
                == [
                    input(&[b"b", &small[..], b"c"].concat()),
                    input(&large),
                    input(b"d")
                ],
            "the frames held {sizes:?} bytes"
        );
    }

    /// #2349: an answer to the program's query and a confirmed pipe each go
    /// on their own, in the order they came among the keys.
    #[test]
    fn a_reply_and_a_confirmed_pipe_keep_their_place_among_keys() {
        let (mut jar, mut host) = a_key_unanswered();
        let typed = |host: &mut PtyHost, keys: &[&[u8]]| {
            for key in keys {
                host.write_all(key).expect("the key is queued");
            }
        };
        typed(&mut host, &[b"b", b"c"]);
        host.reply_writer()
            .send(b"\x1b[?62c".to_vec())
            .expect("the reply is queued");
        typed(&mut host, &[b"d", b"e"]);
        host.write_confirmed_pipe(b"piped".to_vec())
            .expect("the pipe is queued");
        typed(&mut host, &[b"f", b"g"]);
        jar.answer_all();
        assert_eq!(
            frames_of(&jar, 17),
            [
                input(b"bc"),
                proto::Msg::Reply {
                    bytes: b"\x1b[?62c".to_vec()
                },
                input(b"de"),
                input(b"piped"),
                input(b"fg"),
            ]
        );
    }

    /// #2349: a key whose meaning hangs on what is read with it goes on its
    /// own: `Esc` then `j`, read together, is Alt+j; an agent takes text and
    /// its Enter, read together, for a paste; and a terminal drops what is
    /// unread at a `^C`.
    #[test]
    fn escape_enter_and_interrupt_keys_go_in_frames_of_their_own() {
        let (mut jar, mut host) = a_key_unanswered();
        let typed: [&[u8]; 14] = [
            b"b", b"c", b"\r", b"d", b"\x1b", b"j", b"k", b"\x1b[", b"A", b"\x03", b"\x1b[A",
            b"\x1b[A", b"\x1bb", b"e",
        ];
        for key in typed {
            host.write_all(key).expect("the key is queued");
        }
        jar.answer_all();
        assert_eq!(
            frames_of(&jar, typed.concat().len()),
            [
                input(b"bc"),
                input(b"\r"),
                input(b"d"),
                input(b"\x1b"),
                input(b"jk"),
                input(b"\x1b["),
                input(b"A"),
                input(b"\x03"),
                input(b"\x1b[A\x1b[A\x1bbe"),
            ]
        );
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
