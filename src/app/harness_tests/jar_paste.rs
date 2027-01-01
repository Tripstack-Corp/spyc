//! Input as a tab is taken back from its jar.
//!
//! A paste (#2607): whether the program asked for pastes to be marked
//! (bracketed paste) is known once the pane has read what the jar replays; a
//! paste sent before that without its marks would have a shell run its lines as
//! commands.

use super::jar_start::{
    built_jar, eventually, jar_app, jar_says, land, lapse, script, short_dir, shows, tabs,
    type_into,
};
use super::*;
use crate::pane::engine::Engine;
use crate::pane::jar::fake::{FakeJar, Heard, host_in_fake_jar_at};
use spyc_jar::proto::Msg;
use std::time::Duration;

/// A test's program is ended before the test is: a pane's jar outlives it.
const END: Duration = Duration::from_millis(500);

/// Paste `text` as the terminal hands it, the pane in focus.
pub(super) fn paste(app: &mut App, text: &str) {
    app.set_pane_focus(true);
    let effects = app.handle_paste(text.into());
    deliver(app, effects);
}

/// Send the pane what `effects`, a key's or a paste's, hold for it.
pub(super) fn deliver(app: &mut App, effects: Vec<Effect>) {
    for effect in effects {
        let Effect::SendToPane {
            target,
            input,
            on_ok,
            err_prefix,
        } = effect
        else {
            panic!("it goes to the pane");
        };
        app.execute_pane_input(target, input, on_ok, err_prefix);
    }
}

/// Two lines are pasted while the tab's jar is being taken back, on the
/// stand-in, whose empty screen says nothing of the program's modes.
#[test]
fn a_paste_as_the_tab_is_taken_back_keeps_its_marks() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let got = dir.path().join("got");
        let program = format!(
            "sh -c \"stty raw -echo; printf '\\033[?2004hready' || exit 1; exec cat > '{}'\"",
            got.display()
        );
        assert!(app.open_pane_tab_in(&program, dir.path()));
        land(&mut app);
        shows(&mut app, "ready");
        lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        paste(&mut app, "one\ntwo\n");
        type_into(&mut app, b"k");
        land(&mut app);
        let read = || std::fs::read(&got).unwrap_or_default();
        eventually("the program reads the paste and the key", || {
            app.drain_pane_output();
            read().ends_with(b"k")
        });
        assert_eq!(
            String::from_utf8_lossy(&read()),
            "\x1b[200~one\ntwo\n\x1b[201~k",
            "the program read the paste without its marks"
        );
        tabs(&mut app).active_mut().shutdown_reporting(END, || {});
    });
}

/// The limit on what a starting tab holds isn't one on a tab taken back, whose
/// program runs: a paste past it is held whole, with what is typed after.
#[test]
fn a_big_paste_as_the_tab_is_taken_back_is_held() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in("cat", dir.path()));
        land(&mut app);
        lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        paste(&mut app, &"x".repeat(2 << 20));
        type_into(&mut app, b"k");
        let held = tabs(&mut app).active().held_bytes();
        land(&mut app);
        tabs(&mut app).active_mut().shutdown_reporting(END, || {});
        assert_eq!(held, (2 << 20) + 1);
    });
}

/// The program asked for marks, then printed more than its jar keeps, so no
/// replay says it asked; nor does a snapshot, due after a second of quiet or
/// five of output. The pane it had knew.
#[test]
fn a_paste_keeps_its_marks_past_what_the_jar_kept() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let got = dir.path().join("got");
        let program = format!(
            "sh -c \"stty raw -echo; printf '\\033[?2004h'; \
             head -c 5000000 /dev/zero | tr '\\000' y; \
             printf '\\r\\nready' || exit 1; exec cat > '{}'\"",
            got.display()
        );
        assert!(app.open_pane_tab_in(&program, dir.path()));
        land(&mut app);
        shows(&mut app, "ready");
        lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        paste(&mut app, "one\ntwo\n");
        type_into(&mut app, b"k");
        land(&mut app);
        let read = || std::fs::read(&got).unwrap_or_default();
        eventually("the program reads the paste and the key", || {
            app.drain_pane_output();
            read().ends_with(b"k")
        });
        assert_eq!(
            String::from_utf8_lossy(&read()),
            "\x1b[200~one\ntwo\n\x1b[201~k",
            "the program read the paste without its marks"
        );
        tabs(&mut app).active_mut().shutdown_reporting(END, || {});
    });
}

/// The tab of `app` taken back from a jar whose replay, `head` bytes, is
/// still to come.
fn taken_back(app: &mut App, head: usize) -> FakeJar {
    let head = u64::try_from(head).expect("a short replay");
    let (jar, host) = host_in_fake_jar_at(std::process::id(), head);
    let engine = <crate::pane::PaneEngine as Engine>::new(24, 80, 100);
    let pane = crate::pane::Pane::adopt(host, engine, std::sync::Arc::new(|| {}));
    let info = crate::pane::tabs::TabInfo::new("sh", app.state.cur().listing.dir.clone());
    let entry = crate::pane::tabs::TabEntry::new(pane, info);
    app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(entry));
    jar
}

/// What the program is sent once `text` is pasted, then `k` typed, before
/// the pane has read `replay`.
fn sent_before_the_replay(replay: &[u8], text: &str) -> String {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let mut jar = taken_back(&mut app, replay.len());
        paste(&mut app, text);
        type_into(&mut app, b"k");
        jar.send(&Msg::Output {
            offset: 0,
            bytes: replay.to_vec(),
        });
        eventually("the pane has read the replay", || {
            app.drain_pane_output();
            tabs(&mut app).active().host.replay_ended()
        });
        // The end may be noted just after that look.
        app.drain_pane_output();
        let sent = sent_up_to_k(&jar);
        jar.vanish();
        sent
    })
}

/// What the program is sent, up to the key `k`.
fn sent_up_to_k(jar: &FakeJar) -> String {
    let mut sent = Vec::new();
    while !sent.ends_with(b"k") {
        match jar.heard_for("the paste, then the key") {
            Heard::Frame(Msg::Input { bytes }) => sent.extend(bytes),
            Heard::Frame(_) => {}
            Heard::Closed => panic!("the connection closed after {sent:?}"),
        }
    }
    String::from_utf8(sent).expect("text")
}

/// The replay says the program takes marked pastes.
#[test]
fn a_paste_before_the_replay_is_read_goes_as_the_replay_says() {
    assert_eq!(
        sent_before_the_replay(b"\x1b[?2004hready", "one\ntwo\n"),
        "\x1b[200~one\ntwo\n\x1b[201~k"
    );
}

/// The replay says it doesn't: the marks would be typed at it.
#[test]
fn a_paste_before_the_replay_is_read_goes_unmarked_to_a_program_that_asked_for_no_marks() {
    assert_eq!(
        sent_before_the_replay(b"ready", "one\ntwo\n"),
        "one\ntwo\nk"
    );
}

/// #2608: a key went as the jar's connection ended, and nothing says whether
/// the program read it. As the tab is taken back, spyc says so.
#[test]
fn a_key_that_may_be_lost_is_said_as_the_tab_is_taken_back() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let jar = taken_back(&mut app, 0);
        jar.hold_answers();
        type_into(&mut app, b"k");
        loop {
            match jar.heard_for("the key") {
                Heard::Frame(Msg::Input { bytes }) if bytes == b"k" => break,
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the connection closed before the key"),
            }
        }
        jar.vanish();
        eventually("the tab's lease lapsed", || {
            // The pane alone is drained: the loop's drain says the note too.
            let tab = tabs(&mut app).active_mut();
            tab.drain_output();
            tab.lease_lapsed()
        });
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        let said = app.flash_text().unwrap_or_default();
        assert!(
            said.contains("may not have reached the program"),
            "spyc said: {said:?}"
        );
    });
}

/// The input's worker gets no further once the jar's connection has ended, as
/// on a machine too busy to run it, and spyc waits for it no longer: what it
/// had in hand goes to no program. As the tab is taken back, spyc says so.
#[test]
fn input_given_up_as_the_tab_is_taken_back_is_said() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let jar = taken_back(&mut app, 0);
        let stalled = tabs(&mut app).active_mut().host.stall_input();
        type_into(&mut app, b"kk");
        jar.vanish();
        eventually("the tab's lease lapsed", || {
            let tab = tabs(&mut app).active_mut();
            tab.drain_output();
            tab.lease_lapsed()
        });
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        let said = app.flash_text().unwrap_or_default();
        assert!(
            said.contains("2 bytes of input may not have reached the program"),
            "spyc said: {said:?}"
        );
        drop(stalled);
    });
}

/// The same as the connection ends with a key unanswered, of which the tab has a
/// note of its own: spyc says both, the one never in place of the other.
#[test]
fn input_given_up_is_said_beside_a_key_that_may_be_lost() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let jar = taken_back(&mut app, 0);
        jar.hold_answers();
        type_into(&mut app, b"K");
        jar.until_an_answer_is_held();
        jar.vanish();
        eventually("the key's note, its lease lapsed", || {
            let tab = tabs(&mut app).active_mut();
            tab.drain_output();
            tab.lease_lapsed() && tab.host.input_queued() == 0
        });
        let stalled = tabs(&mut app).active_mut().host.stall_input();
        type_into(&mut app, b"kk");
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        let said = app.flash_text().unwrap_or_default();
        for lost in ["1 of 1 byte of input may not", "2 bytes of input may not"] {
            assert!(said.contains(lost), "spyc said: {said:?}");
        }
        drop(stalled);
    });
}

/// A task taken back from its jar reads the replay itself. Moved to a tab, it
/// leaves its pane none to wait for: a paste there goes at once, marked as
/// what the task read says.
#[test]
fn a_paste_goes_in_a_tab_made_of_a_task_taken_back() {
    let replay = b"\x1b[?2004hready";
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
        let (mut jar, host) = host_in_fake_jar_at(std::process::id(), replay.len() as u64);
        app.start_landed_capture("cat", "cat", "cat");
        app.runtime.pending_capture.as_mut().expect("runs").host = host;
        app.background_capture();
        jar.send(&Msg::Output {
            offset: 0,
            bytes: replay.to_vec(),
        });
        eventually("the task has read the replay", || {
            app.drain_background_tasks();
            app.runtime.background_tasks.tasks[0].buffer[..] == *replay
        });
        app.promote_task_to_pane(None);
        paste(&mut app, "one\ntwo\n");
        type_into(&mut app, b"k");
        // What was pasted is let go as the loop drains the pane.
        eventually("the pane to know that it has no replay to read", || {
            app.drain_pane_output();
            tabs(&mut app).active().host.replay_ended()
        });
        app.drain_pane_output();
        assert_eq!(sent_up_to_k(&jar), "\x1b[200~one\ntwo\n\x1b[201~k");
        jar.vanish();
    });
}

/// What is sent of two pasted lines and `k` in a tab moved to a task and back,
/// which starts on a fresh screen; its program printed `printed` before.
fn sent_after_a_move_to_a_task_and_back(printed: &[u8]) -> String {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let mut jar = taken_back(&mut app, 0);
        jar.send(&Msg::Output {
            offset: 0,
            bytes: printed.to_vec(),
        });
        shows(&mut app, "ready");
        app.demote_pane_to_task();
        app.promote_task_to_pane(None);
        eventually("the pane to know that it has no replay to read", || {
            app.drain_pane_output();
            tabs(&mut app).active().host.replay_ended()
        });
        paste(&mut app, "one\ntwo\n");
        type_into(&mut app, b"k");
        let sent = sent_up_to_k(&jar);
        jar.vanish();
        sent
    })
}

/// The program asked for marks before the move, and doesn't ask again.
#[test]
fn a_paste_keeps_its_marks_in_a_tab_moved_to_a_task_and_back() {
    assert_eq!(
        sent_after_a_move_to_a_task_and_back(b"\x1b[?2004hready"),
        "\x1b[200~one\ntwo\n\x1b[201~k"
    );
}

/// One that never asked would have the marks typed at it.
#[test]
fn a_paste_gets_no_marks_from_a_move_to_a_task_and_back() {
    assert_eq!(
        sent_after_a_move_to_a_task_and_back(b"ready"),
        "one\ntwo\nk"
    );
}

/// What the program reads of two pasted lines and `k`, its tab moved to a
/// task, the session let go as `^d` does and taken back by another spyc, and
/// the task made a tab again. The program prints `says` first; with `then`, it
/// prints that too, while it is a task and past its jar's snapshot.
fn read_in_a_tab_of_a_task_taken_back(says: &str, then: Option<&str>) -> String {
    use crate::handover_fault::Point;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut first = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        first.state.session_name = Some("ANISE".into());
        let got = dir.path().join("got");
        let later = then.map_or_else(String::new, |then| {
            format!("head -c 1 > /dev/null; printf \"{then}\"; ")
        });
        let program = format!(
            "sh -c 'stty raw -echo; printf \"{says}ready\" || exit 1; {later}exec cat > {}'",
            got.display()
        );
        assert!(first.open_pane_tab_in(&program, dir.path()));
        land(&mut first);
        shows(&mut first, "ready");
        let socket = tabs(&mut first).active().host.jar_socket().unwrap();
        let socket = socket.to_path_buf();
        eventually("the jar to hold a snapshot, past the asking", || {
            first.drain_pane_output();
            jar_says(&socket, "snapshots").is_some_and(|kept| kept.contains('@'))
        });
        first.demote_pane_to_task();
        if then.is_some() {
            let host = &mut first.runtime.background_tasks.tasks[0].host;
            host.write_all(b"x").unwrap();
            eventually("the task to print what it says later", || {
                first.drain_background_tasks();
                first.runtime.background_tasks.tasks[0]
                    .buffer
                    .ends_with(b"later")
            });
        }
        let saved = first.save_released(Point::DetachSaved).unwrap();
        let id = saved.id();
        first.release_jars(saved, Point::DetachReleased);

        let manifests = crate::state::sessions::load_manifests();
        let manifest = manifests.iter().find(|m| m.id == id).expect("it was saved");
        assert_eq!(manifest.tasks.len(), 1, "premise: the task is saved");
        let mut second = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        second.restore_tasks(&manifest.tasks);
        super::jar_captures::land(&mut second);
        if then.is_some() {
            eventually("the task to read its replay", || {
                second.drain_background_tasks();
                second.runtime.background_tasks.tasks[0]
                    .buffer
                    .ends_with(b"later")
            });
        }
        second.promote_task_to_pane(None);
        paste(&mut second, "one\ntwo\n");
        type_into(&mut second, b"k");
        let read = || std::fs::read(&got).unwrap_or_default();
        eventually("the program reads the paste and the key", || {
            second.drain_pane_output();
            read().ends_with(b"k")
        });
        tabs(&mut second)
            .active_mut()
            .shutdown_reporting(END, || {});
        String::from_utf8(read()).expect("text")
    })
}

/// The program asked before its jar's snapshot, where the replay starts, so
/// only the snapshot says it did.
#[test]
fn a_paste_keeps_its_marks_in_a_tab_of_a_task_another_spyc_took_back() {
    assert_eq!(
        read_in_a_tab_of_a_task_taken_back("\\033[?2004h", None),
        "\x1b[200~one\ntwo\n\x1b[201~k"
    );
}

/// What the replay says comes after the snapshot; and a program that never
/// asked would have the marks typed at it.
#[test]
fn a_task_taken_back_marks_no_paste_for_a_program_that_wants_none() {
    for (says, then) in [("\\033[?2004h", Some("\\033[?2004llater")), ("", None)] {
        assert_eq!(
            read_in_a_tab_of_a_task_taken_back(says, then),
            "one\ntwo\nk",
            "the program printed {says:?}, then {then:?}"
        );
    }
}

/// What a pane says of the marks, for the pane that takes its place: nothing
/// until it has read the replay, or a tab whose lease lapsed again by then
/// would start with the marks off.
#[test]
fn a_pane_says_whether_pastes_are_marked_only_once_it_knows() {
    for (replay, marked) in [(&b"\x1b[?2004hready"[..], true), (b"ready", false)] {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let mut jar = taken_back(&mut app, replay.len());
            let says = |app: &mut App| tabs(app).active().known_paste_mode();
            assert_eq!(says(&mut app), None, "it has read nothing");
            jar.send(&Msg::Output {
                offset: 0,
                bytes: replay.to_vec(),
            });
            eventually("the pane has read the replay", || {
                app.drain_pane_output();
                tabs(&mut app).active().host.replay_ended()
            });
            assert_eq!(says(&mut app), Some(marked));
            jar.vanish();
        });
    }
}

/// A replay that has asked for marks but isn't read to its end is known to
/// have: the pane that takes this one's place starts with them on.
#[test]
fn a_pane_that_read_the_asking_says_so_before_its_replay_ends() {
    let asked = b"\x1b[?2004hready";
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let mut jar = taken_back(&mut app, asked.len() + 1);
        jar.send(&Msg::Output {
            offset: 0,
            bytes: asked.to_vec(),
        });
        shows(&mut app, "ready");
        let tab = tabs(&mut app).active();
        assert!(!tab.host.replay_ended(), "premise: a byte is still to come");
        assert_eq!(tab.known_paste_mode(), Some(true));
        jar.vanish();
    });
}

/// A program that reads nothing until the test opens `go`, a pipe, as a shell in
/// its startup file does, then prints what it is told to and notes all it is sent
/// in `got`.
pub(super) struct Slow {
    pub(super) dir: crate::pane::jar::test_dir::TestDir,
}

impl Slow {
    pub(super) fn new() -> Self {
        Self { dir: short_dir() }
    }

    /// A tab running it as `name`, landed, while it is still busy; it prints
    /// `says` once it goes on.
    pub(super) fn open(&self, name: &str, says: &str) -> App {
        let dir = self.dir.path();
        let body = format!(
            "stty raw -echo\nmkfifo '{dir}/go'\nprintf 'starting up'\n\
             : < '{dir}/go'\nprintf '{says}'\nexec cat > '{dir}/got'\n",
            dir = dir.display()
        );
        let program = script(dir, name, &body).display().to_string();
        let mut app = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&program, dir));
        land(&mut app);
        shows(&mut app, "starting up");
        app
    }

    pub(super) fn goes_on(&self) {
        std::fs::write(self.dir.path().join("go"), "").unwrap();
    }

    pub(super) fn got(&self) -> String {
        let got = std::fs::read(self.dir.path().join("got")).unwrap_or_default();
        String::from_utf8(got).expect("text")
    }

    /// What it was sent, once that ends with `last`.
    pub(super) fn got_up_to(&self, app: &mut App, last: char) -> String {
        eventually("the program to read what was sent", || {
            app.drain_pane_output();
            self.got().ends_with(last)
        });
        self.got()
    }
}

/// Whether the active tab holds lines for its program.
fn holds_lines(app: &mut App) -> bool {
    tabs(app).active().lines_held().is_some()
}

/// #2635: lines pasted into a shell still reading its startup file wait for it
/// to ask for marks, or it would run them one by one; a key typed behind them
/// stays behind them.
#[test]
fn lines_pasted_into_a_shell_still_starting_get_the_marks_it_then_asks_for() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("zsh", "\\033[?2004hready");
        paste(&mut app, "one\ntwo\n");
        type_into(&mut app, b"k");
        app.drain_pane_output();
        assert!(holds_lines(&mut app), "sent at once");
        slow.goes_on();
        let got = slow.got_up_to(&mut app, 'k');
        tabs(&mut app).active_mut().shutdown_reporting(END, || {});
        assert_eq!(got, "\x1b[200~one\ntwo\n\x1b[201~k");
    });
}

/// Leaving a shell with lines held for it is asked about, naming it, and one
/// that ends with them held never got them, which is said.
#[test]
fn lines_held_for_a_shell_are_named_at_a_detach_and_said_once_it_ends() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("sh", "ready");
        assert_eq!(app.unread_input(), None, "premise: nothing is held");
        paste(&mut app, "one\ntwo\n");
        let unread = app.unread_input().unwrap_or_default();
        let named = format!("{} hasn't read", tabs(&mut app).active_info().shown_label());
        assert!(unread.starts_with(&named), "{unread:?}, not {named:?}");
        let pid = tabs(&mut app).active().process_id().unwrap();
        let pid = rustix::process::Pid::from_raw(pid.cast_signed()).unwrap();
        rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
        eventually("spyc to say the lines weren't pasted", || {
            app.drain_pane_output();
            (app.flash_text()).is_some_and(|said| said.contains(" tab 1: not pasted: "))
        });
        assert!(!holds_lines(&mut app), "held for no program");
        assert_eq!(app.unread_input(), None);
    });
}

/// A tab whose lease lapsed holds lines for its shell still, and the pane that
/// takes the jar back waits for the shell to ask for marks as well.
#[test]
fn lines_held_for_a_shell_wait_on_once_its_tab_is_taken_back() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("zsh", "\\033[?2004hready");
        paste(&mut app, "one\ntwo\n");
        lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        type_into(&mut app, b"k");
        land(&mut app);
        eventually("the pane to read its replay", || {
            app.drain_pane_output();
            holds_lines(&mut app)
        });
        slow.goes_on();
        let got = slow.got_up_to(&mut app, 'k');
        tabs(&mut app).active_mut().shutdown_reporting(END, || {});
        assert_eq!(got, "\x1b[200~one\ntwo\n\x1b[201~k");
    });
}

/// A program that is no shell runs nothing of what it reads, and may never ask
/// for marks: its paste goes at once.
#[test]
fn lines_pasted_into_a_program_that_is_no_shell_go_at_once() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("reader", "ready");
        paste(&mut app, "one\ntwo\n");
        type_into(&mut app, b"k");
        assert!(!holds_lines(&mut app));
        slow.goes_on();
        let got = slow.got_up_to(&mut app, 'k');
        tabs(&mut app).active_mut().shutdown_reporting(END, || {});
        assert_eq!(got, "one\ntwo\nk");
    });
}

/// A key sent at once behind the `y` that restarts a tab comes before there is
/// a program to read it, and goes to the new one.
#[test]
fn what_is_typed_behind_a_restarts_y_goes_to_the_new_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in("cat", dir.path()));
        land(&mut app);
        app.set_pane_focus(true);
        app.restart_active_tab();
        app.handle_key(key('y')).unwrap();
        assert!(tabs(&mut app).active().starting(), "premise: it restarts");
        for typed in ['k', 'z'] {
            let typed = app.handle_key(key(typed)).unwrap();
            deliver(&mut app, typed);
        }
        land(&mut app);
        shows(&mut app, "kz");
        tabs(&mut app).active_mut().shutdown_reporting(END, || {});
    });
}

/// A paste waits in spyc for the replay of the tab just taken back: `^d` and
/// `:upgrade` name it, and neither the tab nor its project moves, until it has
/// gone.
#[test]
fn a_paste_waiting_for_the_replay_is_asked_about() {
    const REPLAY: &[u8] = b"ready";
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let mut jar = taken_back(&mut app, REPLAY.len());
        assert_eq!(app.unread_input(), None, "premise: nothing was typed");
        paste(&mut app, "one\n");
        let says = "hasn't read all its input and may lose it";
        let asks = app.unread_input().unwrap_or_default();
        assert!(asks.contains(says), "^d and :upgrade say {asks:?}");
        assert_eq!(app.tab_to_move(""), None, "the tab moved without it");
        let all = crate::app::detach::unread_tab(tabs(&mut app).tabs());
        assert!(all.is_some_and(|all| all.contains(says)), "its project did");
        jar.send(&Msg::Output {
            offset: 0,
            bytes: REPLAY.to_vec(),
        });
        // Whether the program has read it isn't this test's: the stand-in's
        // is the test itself, which has no terminal to say so.
        eventually("the paste goes", || {
            app.drain_pane_output();
            !tabs(&mut app).active().holds_input()
        });
        type_into(&mut app, b"k");
        assert_eq!(sent_up_to_k(&jar), "one\nk");
        jar.vanish();
    });
}

/// The jar of the active tab has ended its connection, and why is known.
fn closes(app: &mut App) {
    eventually("the tab to have closed, saying why", || {
        app.drain_pane_output();
        tabs(app).mark_exited();
        let tab = tabs(app).active();
        tab.is_closed() && tab.exit_status().is_some()
    });
}

/// A paste waiting for the replay as the tab's jar goes for good: it is said
/// once, and then holds up no `:detach project`.
#[test]
fn a_paste_no_jar_is_left_to_take_is_said_once() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let jar = taken_back(&mut app, 5);
        paste(&mut app, "one\n");
        // Its lock free, as a jar that has ended leaves it.
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        std::fs::write(spyc_jar::lock::path(&socket), "").unwrap();
        let _files = jar.vanish_leaving_files();
        closes(&mut app);
        assert!(
            !tabs(&mut app).active().lease_lapsed(),
            "premise: it's gone"
        );
        assert_eq!(app.tab_to_move(""), None, "an ended tab doesn't move");
        let why = app.flash_text().unwrap_or_default().to_owned();
        assert!(why.contains("its program has ended"), "it says {why:?}");
        let active = app.state.active;
        let said = app.what_cant_move(active).unwrap_or_default();
        assert!(
            said.starts_with("4 bytes typed into the tab sh"),
            "it says {said:?}"
        );
        assert_eq!(app.what_cant_move(active), None, "it can never move");
    });
}

/// The same for `spyc attach -d`, whose user can't see this terminal: what no
/// jar is left to take refuses it once, and never for good.
#[test]
fn a_paste_no_jar_is_left_to_take_keeps_no_session_from_another_terminal() {
    use crate::mcp_cmd::{McpCommand, McpResponse};
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let jar = taken_back(&mut app, 5);
        paste(&mut app, "one\n");
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        std::fs::write(spyc_jar::lock::path(&socket), "").unwrap();
        let _files = jar.vanish_leaving_files();
        closes(&mut app);
        app.state.session_id = Some(7);
        app.state.session_name = Some("ANISE".into());
        let asked = |app: &mut App| {
            let (ask, _outcome) = crate::mcp::DetachAsk::of(7, 1);
            app.execute_mcp_command(McpCommand::Detach { ask })
        };
        let first = asked(&mut app);
        assert!(
            matches!(&first, McpResponse::Error { message }
                if message.starts_with("4 bytes typed into the tab sh")),
            "{first:?}"
        );
        let again = asked(&mut app);
        assert!(matches!(again, McpResponse::Ok { .. }), "{again:?}");
    });
}

/// The same with the jar running on: the tab is to be taken back, and the
/// paste goes to the pane that takes it, so nothing is lost and it is waited
/// for each time.
#[test]
fn a_paste_held_as_the_lease_ends_is_never_said_to_be_lost() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let jar = taken_back(&mut app, 5);
        paste(&mut app, "one\n");
        jar.vanish();
        closes(&mut app);
        assert!(tabs(&mut app).active().lease_lapsed(), "premise: a lapse");
        let active = app.state.active;
        for _ in 0..2 {
            let said = app.what_cant_move(active).unwrap_or_default();
            assert!(said.contains("hasn't read all its input"), "{said:?}");
        }
    });
}
