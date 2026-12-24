//! A jarred tab's input while an upgrade is asked over the same connection
//! (#2073): a jar's upgrade thread sends its refusal whenever its park ends,
//! out of the order of the connection's frames, so it can fall between the
//! pings around an input frame. It answers the upgrade, never the frame;
//! and input a jar refuses with an upgrade's reason once the upgrade has its
//! answer, as one held after a failed upgrade does, is never taken as sent.
//! Another client's upgrade of the same jar is told to spyc too, asked or not,
//! and changes neither (#2123).

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::time::Duration;

    use spyc_jar::proto;

    use super::super::tests::{END, built_jar, place_in, read_until, short_dir, spawn_in};
    use super::super::{place, tokens};
    use crate::fork_lock::Fork;
    use crate::pane::jar::UpgradeAnswer;
    use crate::pane::pty_host::PtyHost;

    /// `n` bytes of lines of `byte`, the last ending the last line.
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

    /// What ends what the program records.
    const MARK: &[u8] = b"\nEND\n";

    /// Type [`MARK`] until the program says `done`.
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

    /// A jar that stops at each of `points` until the test opens its FIFO.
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

    /// The FIFO the jar stops at for the pause point `name`.
    fn pause_point(dir: &Path, name: &str) -> PathBuf {
        let fifo = dir.join(name);
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .fork_status()
                .unwrap()
                .success()
        );
        fifo
    }

    /// Once the jar has stopped at `fifo`, the end that lets it go on when
    /// dropped: opening it for writing waits for the jar to open it there.
    fn stopped_at(fifo: &Path) -> std::fs::File {
        let (tx, rx) = mpsc::channel();
        let fifo = fifo.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(std::fs::OpenOptions::new().write(true).open(&fifo));
        });
        let mut patience = crate::patience::Patience::new("the jar to reach its pause point");
        loop {
            if let Ok(opened) = rx.try_recv() {
                return opened.expect("open the pause point");
            }
            patience.tick(String::new);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The jar takes every frame of a paste, and the refusal of an upgrade
    /// asked over the same connection (busy, as a jar's upgrade thread sends
    /// it whenever its park ends) comes between one frame's pongs. The jar
    /// took the paste whole, so the program reads it whole; the upgrade hears
    /// that it is busy.
    #[test]
    fn an_upgrades_refusal_between_a_frames_pongs_never_cuts_a_paste_the_jar_took() {
        let answer = refused_as_a_paste_goes(proto::reason::UPGRADE_BUSY);
        assert!(matches!(answer, UpgradeAnswer::Busy(_)), "{answer:?}");
    }

    /// The same, the upgrade failing after its new binary accepted, its jar
    /// running on: the one reason a held jar also refuses input with, so only
    /// the upgrade still waiting says whose it is.
    #[test]
    fn an_upgrades_failure_between_a_frames_pongs_never_cuts_a_paste_the_jar_took() {
        let answer = refused_as_a_paste_goes(proto::reason::UPGRADE_FAILED);
        assert!(matches!(answer, UpgradeAnswer::Refused(_)), "{answer:?}");
    }

    /// What the tab's upgrade hears when the jar refuses it for `reason`
    /// between the pongs around a paste's second frame. The jar takes the
    /// paste whole.
    fn refused_as_a_paste_goes(reason: u16) -> UpgradeAnswer {
        use super::super::fake::{Heard, host_in_fake_jar};
        use spyc_jar::proto::Msg;
        let (jar, mut host) = host_in_fake_jar(std::process::id());
        let signals = host.jar_signals().expect("a jarred host's signals");
        let (tx, answered) = mpsc::channel();
        std::thread::spawn(move || {
            let asked = signals.upgrade(Path::new("/nowhere/spyc-jar"), Duration::from_secs(5));
            let _ = tx.send(asked);
        });
        loop {
            match jar.heard_for("the upgrade's request") {
                Heard::Frame(Msg::Upgrade { .. }) => break,
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the connection closed"),
            }
        }
        jar.stray_refusal_after(1, reason);
        let paste = bracketed(&lines(3 << 20, b'u'));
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
        let answer = answered.recv().expect("the upgrade's answer");
        let notes = host.take_jar_notes();
        assert!(
            took == paste,
            "the jar took {} of the paste's {} bytes, every frame it was sent; the upgrade was \
             answered {answer:?}; the tab said {notes:?}",
            took.len(),
            paste.len()
        );
        answer
    }

    /// The frames the fake jar takes until a write ends in `END`, `END` left
    /// out.
    fn taken_until_end(jar: &super::super::fake::FakeJar) -> Vec<u8> {
        use super::super::fake::Heard;
        use spyc_jar::proto::Msg;
        let mut took = Vec::new();
        while !took.ends_with(b"END") {
            match jar.heard_for("the paste's frames, then the key") {
                Heard::Frame(Msg::Input { bytes }) => took.extend(bytes),
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the connection closed; the jar took {} bytes", took.len()),
            }
        }
        took.truncate(took.len() - 3);
        took
    }

    /// Ask the fake jar's tab for an upgrade, on a thread of its own, and
    /// wait until the jar has the request: the answer comes on the channel.
    fn upgrade_asked(
        jar: &super::super::fake::FakeJar,
        host: &PtyHost,
    ) -> mpsc::Receiver<UpgradeAnswer> {
        use super::super::fake::Heard;
        use spyc_jar::proto::Msg;
        let signals = host.jar_signals().expect("a jarred host's signals");
        let (tx, answered) = mpsc::channel();
        std::thread::spawn(move || {
            let asked = signals.upgrade(Path::new("/nowhere/spyc-jar"), Duration::from_secs(5));
            let _ = tx.send(asked);
        });
        loop {
            match jar.heard_for("the upgrade's request") {
                Heard::Frame(Msg::Upgrade { .. }) => return answered,
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the connection closed"),
            }
        }
    }

    /// A jar held after a failed upgrade tells its connection so, unasked,
    /// which answers the upgrade asked over it, then refuses every frame with
    /// the same reason. Input it refuses so is never taken as sent: the write
    /// stops at the refused frame, and the tab says none of it went.
    #[test]
    fn input_a_jar_held_after_a_failed_upgrade_refuses_is_never_taken_as_sent() {
        use super::super::fake::host_in_fake_jar;
        use spyc_jar::proto::Msg;
        let (mut jar, mut host) = host_in_fake_jar(std::process::id());
        let answered = upgrade_asked(&jar, &host);
        jar.send(&Msg::Refused {
            reason: proto::reason::UPGRADE_FAILED,
            why: "the new image couldn't resume".into(),
        });
        let answer = answered.recv().expect("the upgrade's answer");
        assert!(
            matches!(answer, UpgradeAnswer::Refused(_)),
            "premise: the upgrade hears that it failed: {answer:?}"
        );
        jar.refuse_inputs(1, proto::reason::UPGRADE_FAILED);
        let paste = bracketed(&lines(3 << 20, b'f'));
        host.write_confirmed_pipe(paste.clone())
            .expect("the paste is taken");
        host.write_all(b"END")
            .expect("a key after the paste is taken");
        let took = taken_until_end(&jar);
        let notes = host.take_jar_notes();
        let not_sent = ["input not sent: its jar no longer takes this tab's input"];
        assert!(
            took.is_empty() && notes == not_sent,
            "the jar took {} of the paste's {} bytes, its first frame refused; the tab said \
             {notes:?}",
            took.len(),
            paste.len()
        );
    }

    /// A refusal that answers no frame of the input's, heard while no input
    /// waits on the jar, is said as the jar's refusal of a request, never
    /// kept for the input (C4). The upgrade's answer comes behind it on the
    /// same connection, so once the upgrade has its answer, the tab has heard
    /// the refusal.
    #[test]
    fn a_refusal_while_no_input_waits_is_said_never_kept_for_the_input() {
        use super::super::fake::host_in_fake_jar;
        use spyc_jar::proto::Msg;
        let (mut jar, host) = host_in_fake_jar(std::process::id());
        jar.send(&Msg::Refused {
            reason: proto::reason::INVALID,
            why: "a snapshot too big to hand back".into(),
        });
        let answered = upgrade_asked(&jar, &host);
        jar.send(&Msg::Upgraded {
            build: "later".into(),
        });
        let answer = answered.recv().expect("the upgrade's answer");
        assert_eq!(
            answer,
            UpgradeAnswer::Upgraded("later".into()),
            "premise: the upgrade hears its answer"
        );
        assert_eq!(
            host.take_jar_notes(),
            ["its jar refused a request: a snapshot too big to hand back"]
        );
    }

    /// With a real jar: an upgrade asked as a paste goes. The jar's reader is
    /// held inside the paste's first pair (its first ping answered, the frame
    /// being queued), so the upgrade can't park it and is refused busy, its
    /// refusal sent behind the first pong. The jar then takes the frame, and
    /// the program reads the paste whole.
    #[test]
    fn an_upgrade_refused_while_a_paste_frame_is_between_its_pings_never_cuts_the_paste() {
        let dir = short_dir();
        let got = dir.path().join("got");
        let jar_bin = paused_jar(
            dir.path(),
            "upgrade-validated,input-queues,upgrade-answered",
        );
        let validated = pause_point(dir.path(), "upgrade-validated");
        let queues = pause_point(dir.path(), "input-queues");
        let answered_at = pause_point(dir.path(), "upgrade-answered");
        let place = place_in(dir.path(), jar_bin);
        let program = format!(
            "stty -echo; printf ready; sed '/^END$/q' > '{}'; printf done; exec cat >/dev/null",
            got.display()
        );
        let mut host = spawn_in(&place, &program, dir.path()).unwrap();
        read_until(&host, "ready");
        let signals = host.jar_signals().expect("a jarred host's signals");
        let (tx, upgrade) = mpsc::channel();
        let binary = built_jar();
        std::thread::spawn(move || {
            let _ = tx.send(signals.upgrade(&binary, Duration::from_secs(30)));
        });
        let at_validated = stopped_at(&validated);
        let paste = bracketed(&lines(3 << 20, b'p'));
        host.write_confirmed_pipe(paste.clone())
            .expect("the paste is queued");
        let at_queue = stopped_at(&queues);
        drop(at_validated);
        let at_answered = stopped_at(&answered_at);
        drop(at_queue);
        drop(at_answered);
        mark_reaches(&mut host);
        let got = std::fs::read(&got).expect("what the program read");
        let notes = host.take_jar_notes();
        let answer = upgrade.recv().expect("the upgrade's answer");
        let whole = [&paste[..], MARK].concat();
        let read = got.len().saturating_sub(MARK.len());
        assert!(
            got == whole && matches!(answer, UpgradeAnswer::Busy(_)),
            "the program read {read} of the paste's {} bytes; the upgrade was answered \
             {answer:?}; the tab said {notes:?}",
            paste.len()
        );
        host.shutdown(END);
    }

    /// An upgrade answered `Upgraded` waits on nothing more, so a refusal
    /// with an upgrade's reason heard after it is the input's: a paste whose
    /// first frame the jar refuses so stops there, and the tab says none of
    /// it went.
    #[test]
    fn input_refused_with_an_upgrades_reason_after_it_upgraded_is_never_taken_as_sent() {
        use super::super::fake::host_in_fake_jar;
        use spyc_jar::proto::Msg;
        let (mut jar, mut host) = host_in_fake_jar(std::process::id());
        let answered = upgrade_asked(&jar, &host);
        jar.send(&Msg::Upgraded {
            build: "later".into(),
        });
        let answer = answered.recv().expect("the upgrade's answer");
        assert_eq!(
            answer,
            UpgradeAnswer::Upgraded("later".into()),
            "premise: the upgrade hears its answer"
        );
        jar.refuse_inputs(1, proto::reason::UPGRADE_FAILED);
        let paste = bracketed(&lines(3 << 20, b'x'));
        host.write_confirmed_pipe(paste.clone())
            .expect("the paste is taken");
        host.write_all(b"END")
            .expect("a key after the paste is taken");
        let took = taken_until_end(&jar);
        let notes = host.take_jar_notes();
        let not_sent = ["input not sent: its jar no longer takes this tab's input"];
        assert!(
            took.is_empty() && notes == not_sent,
            "the jar took {} of the paste's {} bytes, its first frame refused; the tab said \
             {notes:?}",
            took.len(),
            paste.len()
        );
    }

    /// #2123: another client's upgrade of the jar succeeds while the tab's
    /// own is asked, and the jar's word of it is taken for the tab's answer.
    /// The jar then refuses the tab's own upgrade for `reason`, between the
    /// pongs around the first frame of a paste, every frame of which it
    /// takes. A jar gives `reason` to an upgrade alone, so the paste is sent
    /// whole, and the tab says nothing of its input.
    fn a_paste_goes_whole_though_the_tabs_upgrade_is_refused_after_anothers(reason: u16) {
        use super::super::fake::host_in_fake_jar;
        use spyc_jar::proto::Msg;
        let (mut jar, mut host) = host_in_fake_jar(std::process::id());
        let answered = upgrade_asked(&jar, &host);
        jar.send(&Msg::Upgraded {
            build: "theirs".into(),
        });
        let answer = answered.recv().expect("the upgrade's answer");
        assert_eq!(
            answer,
            UpgradeAnswer::Upgraded("theirs".into()),
            "premise: the tab's upgrade hears the other client's"
        );
        jar.stray_refusal_after(0, reason);
        let paste = bracketed(&lines(3 << 20, b'o'));
        host.write_confirmed_pipe(paste.clone())
            .expect("the paste is taken");
        host.write_all(b"END")
            .expect("a key after the paste is taken");
        let took = taken_until_end(&jar);
        let notes = host.take_jar_notes();
        assert!(
            took == paste && notes.is_empty(),
            "the jar took {} of the paste's {} bytes, every frame it was sent; the tab said \
             {notes:?}",
            took.len(),
            paste.len()
        );
    }

    #[test]
    fn a_busy_refusal_after_anothers_upgraded_never_cuts_a_paste() {
        a_paste_goes_whole_though_the_tabs_upgrade_is_refused_after_anothers(
            proto::reason::UPGRADE_BUSY,
        );
    }

    #[test]
    fn a_rejected_refusal_after_anothers_upgraded_never_cuts_a_paste() {
        a_paste_goes_whole_though_the_tabs_upgrade_is_refused_after_anothers(
            proto::reason::UPGRADE_REJECTED,
        );
    }

    /// Busy and rejected answer an upgrade, whatever the count of upgrades
    /// asked: with none, one and two waiting, and behind each frame of a paste
    /// the jar takes, the paste goes whole and the tab says nothing. Each
    /// refusal answers one upgrade, so the count goes down by one: one left
    /// too high would take a held jar's refusal of a frame for an upgrade's.
    #[test]
    fn a_busy_or_rejected_refusal_answers_one_upgrade_and_never_a_frame() {
        use super::super::fake::host_in_fake_jar;
        for reason in [proto::reason::UPGRADE_BUSY, proto::reason::UPGRADE_REJECTED] {
            for waiting in 0..=2_u32 {
                for behind in 0..3 {
                    let (jar, mut host) = host_in_fake_jar(std::process::id());
                    let counted = |host: &PtyHost| {
                        let signals = host.jar_signals().expect("a jarred host's signals");
                        let count = &signals.0.upgrades_unanswered;
                        count.load(std::sync::atomic::Ordering::Acquire)
                    };
                    let _asked: Vec<_> = (0..waiting).map(|_| upgrade_asked(&jar, &host)).collect();
                    let at = format!("reason {reason}, {waiting} waiting, behind frame {behind}");
                    assert_eq!(counted(&host), waiting, "premise: {at}");
                    jar.stray_refusal_after(behind, reason);
                    let paste = bracketed(&lines(3 << 20, b'c'));
                    host.write_confirmed_pipe(paste.clone())
                        .expect("the paste is taken");
                    host.write_all(b"END")
                        .expect("a key after the paste is taken");
                    let took = taken_until_end(&jar);
                    let notes = host.take_jar_notes();
                    assert!(
                        took == paste && notes.is_empty(),
                        "{at}: the jar took {} of the paste's {} bytes; the tab said {notes:?}",
                        took.len(),
                        paste.len()
                    );
                    assert_eq!(counted(&host), waiting.saturating_sub(1), "{at}");
                }
            }
        }
    }

    /// With a real jar (#2123): another client upgrades it, and the tab's own
    /// request comes while it is parked, so the new image tells the tab of
    /// the other's upgrade before it reads the tab's request. That one is
    /// refused busy while the paste's first frame is between its pings. The
    /// program reads the paste whole.
    #[test]
    fn an_upgrade_asked_as_anothers_parks_the_jar_never_cuts_a_paste() {
        use spyc_jar::proto::{Msg, Role};
        let dir = short_dir();
        let got = dir.path().join("got");
        let jar_bin = paused_jar(
            dir.path(),
            "upgrade-validated,upgrade-parked,input-queues,upgrade-answered",
        );
        let validated = pause_point(dir.path(), "upgrade-validated");
        let parked = pause_point(dir.path(), "upgrade-parked");
        let queues = pause_point(dir.path(), "input-queues");
        let answered_at = pause_point(dir.path(), "upgrade-answered");
        let place = place_in(dir.path(), jar_bin);
        let program = format!(
            "stty -echo; printf ready; sed '/^END$/q' > '{}'; printf done; exec cat >/dev/null",
            got.display()
        );
        let mut host = spawn_in(&place, &program, dir.path()).unwrap();
        read_until(&host, "ready");
        let socket = host.jar_socket().expect("its jar's socket").to_path_buf();
        let token = tokens::load(&place, &socket).expect("its jar's token");
        let binary = built_jar();
        let (other, _) =
            place::connect(&socket, Role::Reader, Duration::from_secs(30), &token).unwrap();
        other
            .send(&Msg::Upgrade {
                binary: binary.display().to_string(),
            })
            .unwrap();
        drop(stopped_at(&validated));
        let at_parked = stopped_at(&parked);
        let signals = host.jar_signals().expect("a jarred host's signals");
        let asked = signals.clone();
        let (tx, upgrade) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(asked.upgrade(&binary, Duration::from_secs(60)));
        });
        let mut patience = crate::patience::Patience::new("the tab to ask for its upgrade");
        while signals
            .0
            .upgrades_unanswered
            .load(std::sync::atomic::Ordering::Acquire)
            == 0
        {
            patience.tick(String::new);
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(at_parked);
        let answer = upgrade.recv().expect("the upgrade's answer");
        assert!(
            matches!(answer, UpgradeAnswer::Upgraded(_)),
            "premise: the tab's upgrade hears the other client's: {answer:?}"
        );
        // The new image, at the tab's own request.
        let at_validated = stopped_at(&validated);
        let paste = bracketed(&lines(3 << 20, b'r'));
        host.write_confirmed_pipe(paste.clone())
            .expect("the paste is queued");
        let at_queue = stopped_at(&queues);
        drop(at_validated);
        let at_answered = stopped_at(&answered_at);
        drop(at_queue);
        drop(at_answered);
        mark_reaches(&mut host);
        let got = std::fs::read(&got).expect("what the program read");
        let notes = host.take_jar_notes();
        let whole = [&paste[..], MARK].concat();
        assert!(
            got == whole && notes.is_empty(),
            "the program read {} of the paste's {} bytes; the tab said {notes:?}",
            got.len().saturating_sub(MARK.len()),
            paste.len()
        );
        drop(other);
        host.shutdown(END);
    }
}
